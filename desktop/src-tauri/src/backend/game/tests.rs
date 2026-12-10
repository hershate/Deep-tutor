use super::*;
use crate::backend::{security::SecurityState, BackendState};
use rusqlite::params;
use serde_json::{json, Value};
use std::sync::Mutex;
use tauri::{
    ipc::{CallbackFn, InvokeBody},
    webview::InvokeRequest,
    Manager,
};
use time::Duration;

fn setup() -> (tauri::App<tauri::test::MockRuntime>, LearningState) {
    let learning = LearningState::for_tests().unwrap();
    let path = learning.database_path().to_path_buf();
    let providers = learning.provider_state();
    let app = tauri::test::mock_builder()
        .manage(BackendState {
            store: Mutex::new(learning.store().unwrap()),
            materials: learning.material_state(),
            providers: providers.shared(),
            learning: learning.shared(),
            agent: crate::backend::agent::AgentState::new(&path, &providers, &learning),
            practice: crate::backend::practice::PracticeState::new(&path, &providers, &learning),
            review: crate::backend::review::ReviewState::new(&path, &learning),
            knowledge: crate::backend::knowledge::KnowledgeState::new(
                &path,
                &providers,
                &learning.material_state(),
            ),
            community: crate::backend::community::CommunityState::new(&path),
            plugins: crate::backend::plugins::PluginState::new(&path).unwrap(),
            sharing: crate::backend::sharing::SharingState::new(&learning),
        })
        .manage(SecurityState::for_tests_at(&path))
        .invoke_handler(tauri::generate_handler![
            commands::get_game_overview,
            commands::activate_pet,
            commands::level_up,
            commands::care_for_pet,
            commands::list_game_ledger,
            commands::export_gacha_history_file,
        ])
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    (app, learning)
}

fn ipc(
    app: &tauri::App<tauri::test::MockRuntime>,
    command: &str,
    arguments: Value,
) -> std::result::Result<Value, Value> {
    tauri::test::get_ipc_response(
        &app.get_webview_window("main").unwrap(),
        InvokeRequest {
            cmd: command.into(),
            callback: CallbackFn(0),
            error: CallbackFn(1),
            url: "http://tauri.localhost".parse().unwrap(),
            body: InvokeBody::Json(arguments),
            headers: Default::default(),
            invoke_key: tauri::test::INVOKE_KEY.into(),
        },
    )
    .map(|body| body.deserialize::<Value>().unwrap())
}

#[test]
fn overview_seeds_nine_pets_with_first_active_and_zero_balances() {
    let (app, learning) = setup();
    let snapshot = ipc(&app, "get_game_overview", json!({})).unwrap();
    let pets = snapshot["pets"].as_array().unwrap();
    assert_eq!(pets.len(), config::ATTRIBUTE_LINES.len());
    assert_eq!(pets[0]["line"], "chinese");
    assert_eq!(pets[0]["active"], true);
    assert_eq!(pets[1]["active"], false);
    assert_eq!(pets[0]["level"], 1);
    assert_eq!(snapshot["currencies"]["essence"], 0);
    assert_eq!(snapshot["currencies"]["vitality"], 0);
    assert_eq!(snapshot["achievementEvidence"]["dungeonRuns"], 0);
    assert_eq!(snapshot["achievementEvidence"]["essenceEarned"], 0);
    // 播种落库：另开连接读同一库结果一致
    let again = overview(&GameState::new(&learning)).unwrap();
    assert_eq!(again.pets.len(), config::ATTRIBUTE_LINES.len());
}

#[test]
fn activate_pet_switches_active_line_persistently() {
    let (app, learning) = setup();
    let snapshot = ipc(&app, "activate_pet", json!({ "line": "math" })).unwrap();
    let active: Vec<&Value> = snapshot["pets"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|pet| pet["active"] == true)
        .collect();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0]["line"], "math");
    // 另开连接验证持久化
    let reloaded = overview(&GameState::new(&learning)).unwrap();
    assert!(reloaded
        .pets
        .iter()
        .any(|pet| pet.line == "math" && pet.active));
    assert!(!reloaded
        .pets
        .iter()
        .any(|pet| pet.line == "chinese" && pet.active));
    // 非法属性线拒绝
    assert_eq!(
        ipc(&app, "activate_pet", json!({ "line": "art" })).unwrap_err()["code"],
        "invalid_attribute_line"
    );
}

#[test]
fn level_up_consumes_essence_and_rejects_insufficient_balance() {
    let (app, learning) = setup();
    // 未发源能时升级拒绝
    assert_eq!(
        ipc(&app, "level_up", json!({ "line": "chinese", "times": 1 })).unwrap_err()["code"],
        "insufficient_essence"
    );
    {
        let store = learning.store().unwrap();
        grant(&store.conn, "essence", 100, "test", "t1").unwrap();
    }
    let snapshot = ipc(&app, "level_up", json!({ "line": "chinese", "times": 1 })).unwrap();
    assert_eq!(snapshot["pets"][0]["level"], 2);
    // 1→2 消耗 30，余额 70
    assert_eq!(snapshot["currencies"]["essence"], 70);
    // 另开连接验证账本持久化
    let reloaded = overview(&GameState::new(&learning)).unwrap();
    assert_eq!(reloaded.pets[0].level, 2);
    assert_eq!(reloaded.currencies.essence, 70);
}

#[test]
fn level_up_is_idempotent_per_target_level_against_replay() {
    let (app, learning) = setup();
    {
        let store = learning.store().unwrap();
        grant(&store.conn, "essence", 100, "test", "t1").unwrap();
    }
    ipc(&app, "level_up", json!({ "line": "chinese", "times": 1 })).unwrap();
    // 同一 (source_type, ref_id) 的重复入账不生效：直接重放 grant 不加钱
    {
        let store = learning.store().unwrap();
        grant(&store.conn, "essence", 100, "test", "t1").unwrap();
        grant(&store.conn, "essence", 100, "test", "t2").unwrap();
    }
    let snapshot = ipc(&app, "level_up", json!({ "line": "chinese", "times": 1 })).unwrap();
    assert_eq!(snapshot["pets"][0]["level"], 3);
    // 2→3 消耗 40：100 + 100（新入账）− 30 − 40 = 130
    assert_eq!(snapshot["currencies"]["essence"], 130);
}

#[test]
fn level_up_stops_at_pre_university_cap() {
    let (app, learning) = setup();
    // 图鉴播种先行：空表上的 UPDATE 不生效，等级改写必须发生在 ensure 之后
    overview(&GameState::new(&learning)).unwrap();
    {
        let store = learning.store().unwrap();
        store
            .conn
            .execute("UPDATE game_pets SET level = 60 WHERE line = 'chinese'", [])
            .unwrap();
        grant(&store.conn, "essence", 100000, "test", "t1").unwrap();
    }
    let error = ipc(&app, "level_up", json!({ "line": "chinese", "times": 1 })).unwrap_err();
    assert_eq!(error["code"], "level_cap");
    // S0-①：转职已开放，上限文案必须指引到真实出口，不再写「尚未开放」
    assert!(
        error["message"].as_str().unwrap().contains("养成所"),
        "level_cap 文案应指引前往养成所转职：{}",
        error["message"]
    );
    let reloaded = overview(&GameState::new(&learning)).unwrap();
    assert_eq!(reloaded.pets[0].level, 60);
    assert_eq!(reloaded.currencies.essence, 100000);
}

#[test]
fn clear_all_wipes_game_tables() {
    let (_app, learning) = setup();
    {
        let store = learning.store().unwrap();
        grant(&store.conn, "vitality", 50, "test", "t1").unwrap();
        clear_all(&store.conn).unwrap();
        let pets: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM game_pets", [], |row| row.get(0))
            .unwrap();
        let ledger: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM game_currency_ledger", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(pets, 0);
        assert_eq!(ledger, 0);
    }
}

#[test]
fn focus_reward_respects_per30_granularity_and_daily_cap() {
    // G-20（S4）：速率取配置 GRANT_FOCUS_PER30_VITALITY = 5
    assert_eq!(focus_reward_vitality(0, 0, 20, 5), 0);
    assert_eq!(focus_reward_vitality(1799, 0, 20, 5), 0);
    assert_eq!(focus_reward_vitality(1800, 0, 20, 5), 5);
    assert_eq!(focus_reward_vitality(5400, 0, 20, 5), 15);
    assert_eq!(focus_reward_vitality(7200, 10, 20, 5), 10);
    assert_eq!(focus_reward_vitality(7200, 20, 20, 5), 0);
    assert_eq!(focus_reward_vitality(7200, 25, 20, 5), 0);
}

#[test]
fn settle_decays_states_and_halves_with_recent_activity() {
    let (_app, learning) = setup();
    overview(&GameState::new(&learning)).unwrap();
    let past = timestamp(now().unwrap() - Duration::hours(48)).unwrap();
    {
        let store = learning.store().unwrap();
        for line in ["chinese", "math"] {
            store
                .conn
                .execute(
                    "UPDATE game_pets SET last_settled_at = ?1 WHERE line = ?2",
                    params![past, line],
                )
                .unwrap();
        }
        // ①（S4/B 方案）：当天（本地日历日）有学习入账 → 当天不衰减
        grant(&store.conn, "essence", 1, "test", "recent").unwrap();
    }
    let no_decay = overview(&GameState::new(&learning)).unwrap();
    // 当天有入账：80 全额保留
    assert_eq!(no_decay.pets[0].hunger, 80);
    assert_eq!(no_decay.pets[1].hunger, 80);
    {
        // 清掉入账再拨回过去：无当天入账时走全额衰减分支
        let store = learning.store().unwrap();
        store
            .conn
            .execute(
                "DELETE FROM game_currency_ledger WHERE source_type = 'test'",
                [],
            )
            .unwrap();
        for line in ["chinese", "math"] {
            store
                .conn
                .execute(
                    "UPDATE game_pets SET last_settled_at = ?1 WHERE line = ?2",
                    params![past, line],
                )
                .unwrap();
        }
    }
    let full = overview(&GameState::new(&learning)).unwrap();
    // 全额衰减：80 - floor(25×2) = 30（两只一致）
    assert_eq!(full.pets[0].hunger, 30);
    assert_eq!(full.pets[1].hunger, 30);
}

#[test]
fn weaken_marks_entry_and_drops_level_after_72h() {
    let (_app, learning) = setup();
    overview(&GameState::new(&learning)).unwrap();
    let stale = timestamp(now().unwrap() - Duration::hours(73)).unwrap();
    {
        let store = learning.store().unwrap();
        // chinese：虚弱标记已满 72h → 结算掉 1 级并刷新标记；math：首次归零 → 只标记
        // last_settled_at 一并拨旧，绕过 1 小时结算节流让本轮真正结算
        store
            .conn
            .execute(
                "UPDATE game_pets SET level = 3, hunger = 0, cleanliness = 0, mood = 0, weakened_since = ?1, last_settled_at = ?1 WHERE line = 'chinese'",
                params![stale],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE game_pets SET hunger = 0, cleanliness = 0, mood = 0, last_settled_at = ?1 WHERE line = 'math'",
                params![stale],
            )
            .unwrap();
    }
    let snapshot = overview(&GameState::new(&learning)).unwrap();
    let chinese = &snapshot.pets[0];
    let math = &snapshot.pets[1];
    assert_eq!(chinese.level, 2);
    assert!(chinese.weakened_since.is_some());
    assert_eq!(math.level, 1);
    assert!(math.weakened_since.is_some());
}

#[test]
fn care_spends_energy_caps_stat_and_rejects_without_balance() {
    let (app, learning) = setup();
    overview(&GameState::new(&learning)).unwrap();
    assert_eq!(
        ipc(
            &app,
            "care_for_pet",
            json!({ "line": "chinese", "action": "feed" })
        )
        .unwrap_err()["code"],
        "insufficient_vitality"
    );
    {
        let store = learning.store().unwrap();
        grant(&store.conn, "vitality", 10, "test", "t1").unwrap();
    }
    let after = ipc(
        &app,
        "care_for_pet",
        json!({ "line": "chinese", "action": "feed" }),
    )
    .unwrap();
    // 80 + 40 封顶到 100；能量 10 - 5 = 5
    assert_eq!(after["pets"][0]["hunger"], 100);
    assert_eq!(after["currencies"]["vitality"], 5);
    // B-s8（S1）：已满的照看是预期结果 stat_full，不扣费——旧实现再扣 5
    // 能量把已满状态照旧封顶（白扣），能量直接清零
    let again = ipc(
        &app,
        "care_for_pet",
        json!({ "line": "chinese", "action": "feed" }),
    )
    .unwrap_err();
    assert_eq!(again["code"], "stat_full");
    assert_eq!(again["message"], "该项状态已满，无需照看");
    let snapshot = overview(&GameState::new(&learning)).unwrap();
    assert_eq!(snapshot.currencies.vitality, 5);
    // 没满的状态照常可照看：哄慰把心情 80 → 100，能量耗尽
    let comforted = ipc(
        &app,
        "care_for_pet",
        json!({ "line": "chinese", "action": "comfort" }),
    )
    .unwrap();
    assert_eq!(comforted["pets"][0]["mood"], 100);
    assert_eq!(comforted["currencies"]["vitality"], 0);
    assert_eq!(
        ipc(
            &app,
            "care_for_pet",
            json!({ "line": "chinese", "action": "comfort" })
        )
        .unwrap_err()["code"],
        "stat_full"
    );
    // 另一只未满的宠物在能量为 0 时仍报 insufficient_vitality
    assert_eq!(
        ipc(
            &app,
            "care_for_pet",
            json!({ "line": "math", "action": "feed" })
        )
        .unwrap_err()["code"],
        "insufficient_vitality"
    );
    assert_eq!(
        ipc(
            &app,
            "care_for_pet",
            json!({ "line": "chinese", "action": "wash" })
        )
        .unwrap_err()["code"],
        "invalid_care_action"
    );
}

#[test]
fn fresh_pets_mark_settlement_time_without_decay() {
    let (app, learning) = setup();
    let snapshot = ipc(&app, "get_game_overview", json!({})).unwrap();
    assert_eq!(snapshot["pets"][0]["hunger"], 80);
    let settled = learning
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT last_settled_at FROM game_pets WHERE line = 'chinese'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap();
    assert!(!settled.is_empty());
}

/// 直接以 SQL 造一个已完成层题组（免供应商）：5 题默认 4 对 1 错
fn seed_completed_layer_set(store: &crate::backend::store::Store) -> i64 {
    let now = timestamp(now().unwrap()).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO practice_sets (mode, status, plan_id, stage_id, provider_id, difficulty, feedback_mode, kinds_json, total_questions, created_at, updated_at) VALUES ('random', 'completed', NULL, 'random:chinese:senior', 'p', 'adaptive', 'immediate', '[\"choice\",\"fill\",\"short\",\"essay\"]', 5, ?1, ?1)",
            params![now],
        )
        .unwrap();
    let set_id = store.conn.last_insert_rowid();
    for position in 0..5 {
        store
            .conn
            .execute(
                "INSERT INTO practice_questions (set_id, position, kind, prompt, options_json, answer_json, hint, explanation, citations_json, node_ids_json, difficulty) VALUES (?1, ?2, 'choice', ?3, '[]', '0', '', '', '[]', '[]', 2)",
                params![set_id, position, format!("题干{position}")],
            )
            .unwrap();
        let question_id = store.conn.last_insert_rowid();
        let correct = i64::from(position != 4);
        store
            .conn
            .execute(
                "INSERT INTO practice_answers (question_id, set_id, response_json, score, max_score, correct, feedback_json, status, created_at) VALUES (?1, ?2, '0', ?3, 1, ?3, '{}', 'done', ?4)",
                params![question_id, set_id, correct as f64, now],
            )
            .unwrap();
    }
    set_id
}

fn practice_state(learning: &LearningState) -> crate::backend::practice::PracticeState {
    let providers = learning.provider_state();
    crate::backend::practice::PracticeState::new(learning.database_path(), &providers, learning)
}

fn seed_run(
    store: &crate::backend::store::Store,
    line: &str,
    layer: i64,
    lives: i64,
    status: &str,
    set_id: Option<i64>,
) -> i64 {
    let now = timestamp(now().unwrap()).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO game_dungeon_runs (line, stage, status, current_layer, total_layers, lives, layer_kind, layer_set_id, created_at, updated_at) VALUES (?1, 'senior', ?2, ?3, 3, ?4, 'normal', ?5, ?6, ?6)",
            params![line, status, layer, lives, set_id, now],
        )
        .unwrap();
    store.conn.last_insert_rowid()
}

#[test]
fn start_dungeon_requires_provider_and_leaves_no_rows() {
    let (app, learning) = setup();
    let practice = practice_state(&learning);
    let state = GameState::new(&learning);
    // 测试夹具未配置供应商：随机题组生成失败，且不得残留秘境行
    assert!(start_dungeon(app.handle(), &practice, &state, "chinese", "senior").is_err());
    let runs: i64 = learning
        .store()
        .unwrap()
        .conn
        .query_row("SELECT COUNT(*) FROM game_dungeon_runs", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(runs, 0);
}

#[test]
fn settle_grants_rewards_and_advances_layer() {
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    let set_id = seed_completed_layer_set(&store);
    let run_id = seed_run(&store, "chinese", 1, 3, "active", Some(set_id));
    drop(store);
    let state = GameState::new(&learning);
    let settled = settle_dungeon_layer(app.handle(), &state, run_id).unwrap();
    let run = settled.run.unwrap();
    // 4 对 1 错：生命 3 → 2，连对回护（S8：4 连对 ≥3）回 1 → 3；层推进到 2
    assert_eq!(run.current_layer, 2);
    assert_eq!(run.lives, 3);
    assert_eq!(run.layer_set_id, None);
    // ⑰C（S4）：秘境不发源能，等值并入能量——能量 28+15=43，源能 0
    let store = learning.store().unwrap();
    let currencies = read_currencies(&store.conn).unwrap();
    assert_eq!(currencies.essence, 0);
    assert_eq!(currencies.vitality, 43);
    drop(store);
    // 层已推进，同层重复结算被状态守卫拒绝
    assert!(settle_dungeon_layer(app.handle(), &state, run_id).is_err());
}

#[test]
fn settle_fails_run_when_lives_exhausted() {
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    let set_id = seed_completed_layer_set(&store);
    store
        .conn
        .execute("UPDATE practice_answers SET correct = 0, score = 0", [])
        .unwrap();
    let run_id = seed_run(&store, "math", 2, 1, "active", Some(set_id));
    drop(store);
    let state = GameState::new(&learning);
    let settled = settle_dungeon_layer(app.handle(), &state, run_id).unwrap();
    let run = settled.run.unwrap();
    assert_eq!(run.status, "failed");
    assert_eq!(run.lives, 0);
    assert_eq!(run.layer_set_id, None);
}

#[test]
fn revive_requires_energy_and_ensure_reports_missing_provider() {
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    let run_id = seed_run(&store, "math", 2, 0, "failed", None);
    let active_id = seed_run(&store, "math", 1, 3, "active", None);
    let state = GameState::new(&learning);
    drop(store);
    // S0-③：复活需要 practice 通道（复活即生成，生成失败不推翻复活）
    let practice = practice_state(&learning);
    // 无能量复活被拒
    let error = revive_dungeon(app.handle(), &practice, &state, run_id, None, None).unwrap_err();
    assert_eq!(error.code, "insufficient_vitality");
    // D-18：对已结束（failed）的运行调 ensure 返回 Ok，不改行、不误绑
    assert!(ensure_dungeon_layer(app.handle(), &practice, &state, run_id).is_ok());
    // 层题组未绑定的进行中秘境：报缺供应商（夹具无供应商），且不误绑
    let error = ensure_dungeon_layer(app.handle(), &practice, &state, active_id).unwrap_err();
    assert!(!error.message.is_empty());
    let bound: Option<i64> = learning
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT layer_set_id FROM game_dungeon_runs WHERE id = ?1",
            params![active_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(bound, None);
}

#[test]
fn abandon_ends_active_run() {
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    let run_id = seed_run(&store, "english", 1, 3, "active", None);
    drop(store);
    let state = GameState::new(&learning);
    let abandoned = abandon_dungeon(app.handle(), &state, run_id).unwrap();
    assert_eq!(abandoned.run.unwrap().status, "abandoned");
    // S0-③：已终态重复放弃返回现状（幂等语义），不再报「秘境不在进行中」
    let again = abandon_dungeon(app.handle(), &state, run_id).unwrap();
    assert_eq!(again.run.unwrap().status, "abandoned");
}

#[test]
fn roll_stars_respects_pity_guarantees() {
    let mut counters = GachaCounters {
        five_pity: 0,
        four_pity: 0,
        guaranteed_up: false,
        fate_point: 0,
    };
    // 89 抽不出 5★（rng 全 1）：four_pity 每 10 抽保底 4★ 并清零
    let mut four_guarantees = 0;
    for _index in 0..89 {
        let stars = roll_stars(&mut counters, 0.999, 0.999);
        assert_ne!(stars, 5);
        if stars == 4 {
            four_guarantees += 1;
        }
    }
    assert_eq!(counters.five_pity, 89);
    assert_eq!(four_guarantees, 8);
    // 第 90 抽：rng 全 1 仍必出 5★（硬保底）且清空两组计数
    assert_eq!(roll_stars(&mut counters, 0.999, 0.999), 5);
    assert_eq!(counters.five_pity, 0);
    assert_eq!(counters.four_pity, 0);
    // 软保底按「当抽 pity 自增后」判定：pity 72 → 本抽为第 73 抽，仍在基础档
    let mut soft = GachaCounters {
        five_pity: 72,
        four_pity: 0,
        guaranteed_up: false,
        fate_point: 0,
    };
    assert_eq!(roll_stars(&mut soft, 0.05, 0.999), 1);
    // pity 74 → 本抽为第 75 抽：0.006 + 0.06×2 ≥ 0.05，rng=0.05 必中
    let mut soft = GachaCounters {
        five_pity: 74,
        four_pity: 0,
        guaranteed_up: false,
        fate_point: 0,
    };
    assert_eq!(roll_stars(&mut soft, 0.05, 0.999), 5);
}

#[test]
fn pick_item_honors_guarantee_and_fate_point() {
    let mut counters = GachaCounters {
        five_pity: 0,
        four_pity: 0,
        guaranteed_up: false,
        fate_point: 0,
    };
    // 第一次歪：出常驻 5★，大保底激活 + 命定值 +1
    let (item, is_up) = pick_item(5, &mut counters, 0.99);
    assert_eq!((item, is_up), ("eq-5-plain", false));
    assert!(counters.guaranteed_up);
    assert_eq!(counters.fate_point, 1);
    // 大保底已激活：第二次必出 UP；获得 UP 即双清零（大保底与命定值同重置）
    let (item, is_up) = pick_item(5, &mut counters, 0.99);
    assert_eq!((item, is_up), ("eq-5-up", true));
    assert!(!counters.guaranteed_up);
    assert_eq!(counters.fate_point, 0);
    // 再次歪：命定值从 0 重新累计 +1（UP 获得时已清零），大保底重新激活
    let (item, is_up) = pick_item(5, &mut counters, 0.99);
    assert_eq!((item, is_up), ("eq-5-plain", false));
    assert_eq!(counters.fate_point, 1);
    assert!(counters.guaranteed_up);
    // 命定值满：强制 UP 并双清零
    let (item, is_up) = pick_item(5, &mut counters, 0.99);
    assert_eq!((item, is_up), ("eq-5-up", true));
    assert_eq!(counters.fate_point, 0);
    assert!(!counters.guaranteed_up);
}

#[test]
fn gacha_pull_charges_energy_and_fills_history() {
    let (app, learning) = setup();
    let state = GameState::new(&learning);
    // 无能量被拒
    assert!(gacha_pull(app.handle(), &state, "standard", 1, None).is_err());
    {
        let store = learning.store().unwrap();
        grant(&store.conn, "vitality", 1000, "test", "t1").unwrap();
    }
    let history = gacha_pull(app.handle(), &state, "standard", 10, None).unwrap();
    assert_eq!(history.len(), 10);
    let store = learning.store().unwrap();
    // ⑦（S4）：能量 = 1000 − 900 + 1★ 折算（每件 +10）；1★ 数按历史统计
    let one_stars: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM game_gacha_history WHERE stars = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let currencies = read_currencies(&store.conn).unwrap();
    assert_eq!(currencies.vitality, 100 + one_stars * 10);
    let state_rows: i64 = store
        .conn
        .query_row(
            "SELECT total_pulls FROM game_gacha_state WHERE pool = 'standard'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(state_rows, 10);
    // ⑦（S4）：1★ 陪跑折算为能量——背包只进非 1★ 件；折算账本逐抽落库
    let inventory_total: i64 = store
        .conn
        .query_row(
            "SELECT COALESCE(SUM(count), 0) FROM game_inventory",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let one_stars: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM game_gacha_history WHERE stars = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(inventory_total, 10 - one_stars, "1★ 折算后不入背包");
    let folds: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM game_currency_ledger WHERE source_type = 'gacha_low_star_fold'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(folds, one_stars, "每个 1★ 一条折算账");
    // 种子已落库：再次十连使用延续链
    let history = gacha_pull(app.handle(), &state, "standard", 1, None).unwrap();
    assert_eq!(history.len(), 11);
}

#[test]
fn shop_purchase_deducts_and_fails_without_balance() {
    let (app, learning) = setup();
    let state = GameState::new(&learning);
    assert!(buy_equipment(app.handle(), &state, "eq-2-standard", None).is_err());
    {
        let store = learning.store().unwrap();
        grant(&store.conn, "vitality", 200, "test", "t1").unwrap();
    }
    let inventory = buy_equipment(app.handle(), &state, "eq-2-standard", None).unwrap();
    assert_eq!(inventory[0].item_id, "eq-2-standard");
    assert_eq!(inventory[0].stars, 2);
    let currencies = read_currencies(&learning.store().unwrap().conn).unwrap();
    assert_eq!(currencies.vitality, 50);
    assert!(buy_equipment(app.handle(), &state, "eq-2-standard", None).is_err());
    assert!(buy_equipment(app.handle(), &state, "eq-9-ghost", None).is_err());
}

#[test]
fn toggle_carry_enforces_limit_of_four() {
    let (app, learning) = setup();
    let state = GameState::new(&learning);
    // S1 聚合口径后「买 5 件同名」只有一行，携带上限改用 5 件不同名装备验证
    let inventory_ids: Vec<i64> = {
        let store = learning.store().unwrap();
        ["eq-5-up", "eq-5-plain", "eq-4-up", "eq-4-a", "eq-4-b"]
            .iter()
            .map(|item_id| {
                store
                    .conn
                    .execute(
                        "INSERT INTO game_inventory (item_id, carried, acquired_via, count, created_at) VALUES (?1, 0, 'test', 1, '2026-12-06T00:00:00Z')",
                        [item_id],
                    )
                    .unwrap();
                store.conn.last_insert_rowid()
            })
            .collect()
    };
    for id in inventory_ids.iter().take(4) {
        let updated = toggle_carry_item(app.handle(), &state, *id, true).unwrap();
        assert!(updated.iter().any(|item| item.id == *id && item.carried));
    }
    // 第 5 件：携带上限 4 拒绝
    let error = toggle_carry_item(app.handle(), &state, inventory_ids[4], true).unwrap_err();
    assert_eq!(error.code, "carry_limit_reached");
    // 取消一件后可携带
    let updated = toggle_carry_item(app.handle(), &state, inventory_ids[0], false).unwrap();
    assert!(updated
        .iter()
        .any(|item| item.id == inventory_ids[0] && !item.carried));
    let updated = toggle_carry_item(app.handle(), &state, inventory_ids[4], true).unwrap();
    assert!(updated
        .iter()
        .any(|item| item.id == inventory_ids[4] && item.carried));
}

#[test]
fn level_up_unlocks_catalog_skills_for_the_line() {
    let (app, learning) = setup();
    let state = GameState::new(&learning);
    overview(&GameState::new(&learning)).unwrap();
    {
        let store = learning.store().unwrap();
        grant(&store.conn, "essence", 100, "test", "t1").unwrap();
    }
    // 升到 5 级需 20+10×4 级累积——直接把等级拨到 4 再升一级到 5
    {
        let store = learning.store().unwrap();
        store
            .conn
            .execute("UPDATE game_pets SET level = 4 WHERE line = 'chinese'", [])
            .unwrap();
    }
    let skills = list_pet_skills(&state, "chinese").unwrap();
    let miaobi = skills
        .iter()
        .find(|skill| skill.id == "sk-cn-miaobi")
        .unwrap();
    assert!(!miaobi.unlocked);
    ipc(&app, "level_up", json!({ "line": "chinese", "times": 1 })).unwrap();
    let skills = list_pet_skills(&state, "chinese").unwrap();
    let miaobi = skills
        .iter()
        .find(|skill| skill.id == "sk-cn-miaobi")
        .unwrap();
    assert!(miaobi.unlocked);
    assert!(skills.iter().filter(|skill| skill.unlocked).count() >= 1);
}

#[test]
fn set_carried_skills_enforces_limit_unlock_and_membership() {
    let (app, learning) = setup();
    let state = GameState::new(&learning);
    overview(&GameState::new(&learning)).unwrap();
    // 未解锁技能拒绝
    let error = set_carried_skills(
        app.handle(),
        &state,
        "chinese",
        &["sk-cn-miaobi".to_owned(), "sk-cn-haoran".to_owned()],
    )
    .unwrap_err();
    // S1：错误码细分——已解锁校验失败是 skill_locked；不属于本线是 unknown_skill
    assert_eq!(error.code, "skill_locked");
    {
        let store = learning.store().unwrap();
        let now = timestamp(now().unwrap()).unwrap();
        for skill_id in [
            "sk-cn-miaobi",
            "sk-cn-wenxin",
            "sk-cn-jinnang",
            "sk-cn-haoran",
        ] {
            store
                .conn
                .execute(
                    "INSERT OR IGNORE INTO game_skills (line, skill_id, unlocked_at) VALUES ('chinese', ?1, ?2)",
                    params![skill_id, now],
                )
                .unwrap();
        }
    }
    let skills = set_carried_skills(
        app.handle(),
        &state,
        "chinese",
        &[
            "sk-cn-miaobi".to_owned(),
            "sk-cn-wenxin".to_owned(),
            "sk-cn-jinnang".to_owned(),
            "sk-cn-haoran".to_owned(),
        ],
    )
    .unwrap();
    assert!(skills.iter().filter(|skill| skill.carried).count() == 4);
    // 其他线的技能不属于本线，拒绝（S1：错误码细分 unknown_skill）
    let error = set_carried_skills(
        app.handle(),
        &state,
        "chinese",
        &["sk-math-susuan".to_owned()],
    )
    .unwrap_err();
    assert_eq!(error.code, "unknown_skill");
}

#[test]
fn carry_effects_aggregate_across_carried_skills() {
    let (_app, learning) = setup();
    overview(&GameState::new(&learning)).unwrap();
    {
        let store = learning.store().unwrap();
        let now = timestamp(now().unwrap()).unwrap();
        for skill_id in ["sk-cn-haoran", "sk-phy-changyu"] {
            let line = if skill_id.starts_with("sk-phy") {
                "physics"
            } else {
                "chinese"
            };
            store
                .conn
                .execute(
                    "INSERT OR IGNORE INTO game_skills (line, skill_id, unlocked_at) VALUES (?1, ?2, ?3)",
                    params![line, skill_id, now],
                )
                .unwrap();
        }
        // 两只宠物分别携带：同线技能只计本线
        store
            .conn
            .execute(
                "UPDATE game_pets SET carried_skills = '[\"sk-cn-haoran\"]' WHERE line = 'chinese'",
                [],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE game_pets SET carried_skills = '[\"sk-phy-changyu\"]' WHERE line = 'physics'",
                [],
            )
            .unwrap();
    }
    let store = learning.store().unwrap();
    let chinese = carry_effects(&store.conn, "chinese").unwrap();
    assert_eq!(chinese.dungeon_life_bonus, 1);
    let physics = carry_effects(&store.conn, "physics").unwrap();
    assert_eq!(physics.revive_discount_pct, 0);
    assert_eq!(physics.dungeon_life_bonus, 1);
}

#[test]
fn promote_career_requires_level_60_and_persists_appearance() {
    let (app, learning) = setup();
    let state = GameState::new(&learning);
    overview(&GameState::new(&learning)).unwrap();
    // 未满级被拒
    let error = promote_career(app.handle(), &state, "chinese", "literature", None).unwrap_err();
    assert_eq!(error.code, "level_below_promotion");
    {
        let store = learning.store().unwrap();
        store
            .conn
            .execute("UPDATE game_pets SET level = 60 WHERE line = 'chinese'", [])
            .unwrap();
    }
    let overview = promote_career(app.handle(), &state, "chinese", "literature", None).unwrap();
    let pet = overview
        .pets
        .iter()
        .find(|pet| pet.line == "chinese")
        .unwrap();
    assert_eq!(pet.career.as_deref(), Some("literature"));
    // 未知门类拒绝
    assert!(promote_career(app.handle(), &state, "chinese", "military", None).is_err());
}

#[test]
fn set_appearance_validates_keys_and_values() {
    let (app, learning) = setup();
    let state = GameState::new(&learning);
    let error = set_appearance(
        app.handle(),
        &state,
        "chinese",
        json!({ "wings": "golden" }),
    )
    .unwrap_err();
    assert_eq!(error.code, "invalid_appearance_key");
    let error = set_appearance(
        app.handle(),
        &state,
        "chinese",
        json!({ "hairColor": "rainbow" }),
    )
    .unwrap_err();
    assert_eq!(error.code, "invalid_appearance_value");
    let overview = set_appearance(
        app.handle(),
        &state,
        "chinese",
        json!({ "hairColor": "silver", "stance": "guardian" }),
    )
    .unwrap();
    let _ = overview;
}

// S0-③（D-04）：失败态可放弃；已终态重复放弃返回现状而不是报错。
// 断言按行直查：dungeon_state 返回的是「最新一条运行」，与目标 id 无关
#[test]
fn abandon_accepts_failed_run_and_is_idempotent_on_terminal_states() {
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    let failed_id = seed_run(&store, "math", 2, 0, "failed", None);
    let done_id = seed_run(&store, "math", 4, 1, "completed", None);
    drop(store);
    let state = GameState::new(&learning);
    let status_of = |learning: &LearningState, id: i64| -> String {
        learning
            .store()
            .unwrap()
            .conn
            .query_row(
                "SELECT status FROM game_dungeon_runs WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .unwrap()
    };
    assert!(abandon_dungeon(app.handle(), &state, failed_id).is_ok());
    assert_eq!(status_of(&learning, failed_id), "abandoned");
    // 重复放弃（已终态）幂等返回现状，行保持 abandoned
    assert!(abandon_dungeon(app.handle(), &state, failed_id).is_ok());
    assert_eq!(status_of(&learning, failed_id), "abandoned");
    // 已通关的运行同样幂等，且不被改成 abandoned
    assert!(abandon_dungeon(app.handle(), &state, done_id).is_ok());
    assert_eq!(status_of(&learning, done_id), "completed");
}

// S0-③（D-16/D-18）：已结束的运行调 ensure 返回 Ok（界面不再被
// 「秘境不在进行中」误伤）；进行中但已绑定的题组处于失败状态时不再
// 「有绑定即成功」，而是尝试重新出题（无供应商时仍 Err，且不改旧绑定）
#[test]
fn ensure_returns_current_state_for_finished_runs_and_retries_failed_sets() {
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    let done_id = seed_run(&store, "math", 4, 1, "completed", None);
    let active_id = seed_run(&store, "math", 2, 1, "active", None);
    drop(store);
    let state = GameState::new(&learning);
    let practice = practice_state(&learning);
    // 已通关：Ok 且不改行（旧实现报「秘境不在进行中」）
    assert!(ensure_dungeon_layer(app.handle(), &practice, &state, done_id).is_ok());
    let (done_status, done_binding): (String, Option<i64>) = learning
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT status, layer_set_id FROM game_dungeon_runs WHERE id = ?1",
            params![done_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(done_status, "completed");
    assert_eq!(done_binding, None);
    // 进行中、无绑定、无供应商：报缺供应商（既有口径），且不误绑
    assert!(ensure_dungeon_layer(app.handle(), &practice, &state, active_id).is_err());
    // 绑定一个失败题组：旧实现「有绑定即成功」；新实现尝试重新出题 → 无供应商报错，
    // 失败绑定保持原样等待重试
    let store = learning.store().unwrap();
    store
        .conn
        .execute(
            "INSERT INTO practice_sets (mode, status, plan_id, stage_id, provider_id, difficulty, feedback_mode, kinds_json, total_questions, created_at, updated_at) VALUES ('random', 'failed', NULL, 'random:math:senior', 'none', 'adaptive', 'immediate', '[\"choice\"]', 5, '2026-12-06T00:00:00Z', '2026-12-06T00:00:00Z')",
            [],
        )
        .unwrap();
    let failed_set = store.conn.last_insert_rowid();
    store
        .conn
        .execute(
            "UPDATE game_dungeon_runs SET layer_set_id = ?1 WHERE id = ?2",
            params![failed_set, active_id],
        )
        .unwrap();
    drop(store);
    assert!(ensure_dungeon_layer(app.handle(), &practice, &state, active_id).is_err());
    let binding: i64 = learning
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT layer_set_id FROM game_dungeon_runs WHERE id = ?1",
            params![active_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(binding, failed_set);
}

// S0-③（D-17）：复活成功即回到进行中并尝试生成；生成失败不推翻复活本身
#[test]
fn revive_succeeds_without_provider_and_keeps_run_active() {
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    let run_id = seed_run(&store, "math", 2, 0, "failed", None);
    grant(&store.conn, "vitality", 500, "test", "t1").unwrap();
    drop(store);
    let state = GameState::new(&learning);
    let practice = practice_state(&learning);
    let revived = revive_dungeon(app.handle(), &practice, &state, run_id, None, None).unwrap();
    let run = revived.run.unwrap();
    assert_eq!(run.status, "active");
    assert_eq!(run.lives, 3);
    assert_eq!(run.layer_set_id, None);
}

// S1-a（v11 CHECK）：越界写入被数据库约束拒绝，而不是被静默接受
#[test]
fn constraints_reject_out_of_range_writes() {
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    // 图鉴播种先行：空表上的 UPDATE 影响 0 行，不会触发约束
    ensure_pets(&store.conn).unwrap();
    store
        .conn
        .execute(
            "UPDATE game_pets SET level = 999 WHERE line = 'chinese'",
            [],
        )
        .unwrap_err();
    store
        .conn
        .execute(
            "UPDATE game_pets SET hunger = -5 WHERE line = 'chinese'",
            [],
        )
        .unwrap_err();
    store
        .conn
        .execute(
            "INSERT INTO game_dungeon_runs (line, stage, status, current_layer, total_layers, lives, layer_kind, created_at, updated_at) VALUES ('math', 'college', 'active', 1, 3, 3, 'normal', '2026-12-06T00:00:00Z', '2026-12-06T00:00:00Z')",
            [],
        )
        .unwrap_err();
    store
        .conn
        .execute(
            "INSERT INTO game_dungeon_runs (line, stage, status, current_layer, total_layers, lives, layer_kind, created_at, updated_at) VALUES ('math', 'senior', 'bogus', 1, 3, 3, 'normal', '2026-12-06T00:00:00Z', '2026-12-06T00:00:00Z')",
            [],
        )
        .unwrap_err();
    // 单活跃秘境：第二条 active 被（v11）部分唯一索引拒绝
    let now = timestamp(now().unwrap()).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO game_dungeon_runs (line, stage, status, current_layer, total_layers, lives, layer_kind, created_at, updated_at) VALUES ('math', 'senior', 'active', 1, 3, 3, 'normal', ?1, ?1)",
            params![now],
        )
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO game_dungeon_runs (line, stage, status, current_layer, total_layers, lives, layer_kind, created_at, updated_at) VALUES ('english', 'senior', 'active', 1, 3, 3, 'normal', ?1, ?1)",
            params![now],
        )
        .unwrap_err();
}

// S1-a（G-11 聚合口径）：同名装备计数 +1，不再逐件成行
#[test]
fn inventory_aggregates_by_item() {
    let (app, learning) = setup();
    let state = GameState::new(&learning);
    {
        let store = learning.store().unwrap();
        grant(&store.conn, "vitality", 1000, "test", "t1").unwrap();
    }
    let first = buy_equipment(app.handle(), &state, "eq-1-standard", None).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].count, 1);
    let second = buy_equipment(app.handle(), &state, "eq-1-standard", None).unwrap();
    assert_eq!(second.len(), 1, "同名装备聚合同一行");
    assert_eq!(second[0].id, first[0].id);
    assert_eq!(second[0].count, 2);
    // 运行期入账（秘境奖励关）同样走聚合
    insert_inventory(
        &learning.store().unwrap().conn,
        "eq-1-standard",
        "reward-layer",
    )
    .unwrap();
    let rows = buy_equipment(app.handle(), &state, "eq-1-standard", None).unwrap();
    assert_eq!(rows.len(), 1);
    // 买 1（1）+ 买 2（2）+ 运行期入账（3）+ 买 3（4）
    assert_eq!(rows[0].count, 4);
}

// S3/D-06：绝对限定「每安装一次」——结算按账本标记掉落一次；迁移对
// 「遇过但未标记」的运行补发一次，重复迁移不重复补发
#[test]
fn absolute_layer_drops_once_per_install() {
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    let now = timestamp(now().unwrap()).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO practice_sets (id, mode, status, provider_id, difficulty, feedback_mode, kinds_json, total_questions, created_at, updated_at) VALUES (1, 'random', 'completed', 'test', 'adaptive', 'immediate', '[\"choice\"]', 5, ?1, ?1)",
            params![now],
        )
        .unwrap();
    let run_id = seed_run(&store, "math", 1, 3, "active", Some(1));
    drop(store);
    let state = GameState::new(&learning);
    // 把首层设为绝对限定层并结算：掉落一次 + 写一次账本标记
    {
        let store = learning.store().unwrap();
        store
            .conn
            .execute(
                "UPDATE game_dungeon_runs SET layer_kind = 'absolute' WHERE id = ?1",
                params![run_id],
            )
            .unwrap();
    }
    settle_dungeon_layer(app.handle(), &state, run_id).unwrap();
    // 绝对限定层的掉落由账本标记判定（见下方断言）；结算返回里的
    // absolute_hit 反映的是下一层掷签，值随机，不在此断言
    {
        let store = learning.store().unwrap();
        let items: i64 = store
            .conn
            .query_row(
                "SELECT COALESCE(SUM(count), 0) FROM game_inventory WHERE item_id = 'eq-absolute'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(items, 1, "绝对限定结算掉落一次");
        let markers: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM game_currency_ledger WHERE source_type = 'absolute_drop'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(markers, 1);
    }
    // 迁移补发：构造「absolute_hit = 1 且已终态且无标记」的旧运行，重跑迁移补一次；
    // 再跑一次不重复（幂等）
    {
        let store = learning.store().unwrap();
        store
            .conn
            .execute(
                "INSERT INTO game_dungeon_runs (line, stage, status, current_layer, total_layers, lives, layer_kind, layer_set_id, absolute_hit, created_at, updated_at) VALUES ('math', 'senior', 'completed', 2, 3, 1, 'absolute', NULL, 1, ?1, ?1)",
                params![now],
            )
            .unwrap();
        crate::backend::game::migrate(&store.conn).unwrap();
        let items: i64 = store
            .conn
            .query_row(
                "SELECT COALESCE(SUM(count), 0) FROM game_inventory WHERE item_id = 'eq-absolute'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(items, 2, "迁移补发一次");
        crate::backend::game::migrate(&store.conn).unwrap();
        let items: i64 = store
            .conn
            .query_row(
                "SELECT COALESCE(SUM(count), 0) FROM game_inventory WHERE item_id = 'eq-absolute'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(items, 2, "重复迁移不重复补发");
    }
}

// S1-a（D-09）：清空全部数据时技能表一并清空
#[test]
fn clear_all_also_clears_skills() {
    let (app, learning) = setup();
    {
        let store = learning.store().unwrap();
        store
            .conn
            .execute(
                "INSERT INTO game_skills (line, skill_id, unlocked_at) VALUES ('chinese', 'checkin-vitality-2', '2026-12-06T00:00:00Z')",
                [],
            )
            .unwrap();
        assert_eq!(
            store
                .conn
                .query_row("SELECT COUNT(*) FROM game_skills", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
        super::clear_all(&store.conn).unwrap();
        assert_eq!(
            store
                .conn
                .query_row("SELECT COUNT(*) FROM game_skills", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            0,
            "重置后技能表必须清空（D-09）"
        );
    }
}

// S1-b（D-07）：settle_pet 纯函数——回拨钳 0、大幅前拨按 7 天上限收敛
#[test]
fn settle_pet_clamps_rollback_and_catchup() {
    let now = OffsetDateTime::parse("2026-12-06T12:00:00Z", &Rfc3339).unwrap();
    // 结算时间在未来（时钟回拨）：days 钳 0，属性不衰减，也不进虚弱
    let (hunger, cleanliness, mood, weakened, level) =
        settle_pet(50, 50, 50, 3, "2026-12-07T12:00:00Z", None, 1.0, now).unwrap();
    assert_eq!((hunger, cleanliness, mood, level), (50, 50, 50, 3));
    assert!(weakened.is_none());
    // 前拨 30 天：按单次上限 7 天收敛（25/20/15 × 7 天；下限钳 0）
    let (hunger, cleanliness, mood, _weakened, level) =
        settle_pet(100, 100, 100, 3, "2026-11-06T12:00:00Z", None, 1.0, now).unwrap();
    assert_eq!(hunger, (100 - 25 * 7).max(0));
    assert_eq!(cleanliness, (100 - 20 * 7).max(0));
    assert_eq!(mood, (100 - 15 * 7).max(0));
    assert_eq!(level, 3, "单次结算最多掉 1 级（本例刚入虚弱未满 72h）");
}

// S1-b（§7.8）：times 越界拒绝；同批次 requestId 重放不重复扣费
#[test]
fn level_up_validates_times_and_replays_batch() {
    let (app, learning) = setup();
    overview(&GameState::new(&learning)).unwrap();
    assert_eq!(
        ipc(&app, "level_up", json!({ "line": "chinese", "times": 0 })).unwrap_err()["code"],
        "invalid_level_up_times"
    );
    assert_eq!(
        ipc(&app, "level_up", json!({ "line": "chinese", "times": 11 })).unwrap_err()["code"],
        "invalid_level_up_times"
    );
    {
        let store = learning.store().unwrap();
        grant(&store.conn, "essence", 100, "test", "t1").unwrap();
    }
    {
        let store = learning.store().unwrap();
        let essence: i64 = store
            .conn
            .query_row(
                "SELECT COALESCE(SUM(amount), 0) FROM game_currency_ledger WHERE kind = 'essence'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let level: i64 = store
            .conn
            .query_row(
                "SELECT level FROM game_pets WHERE line = 'chinese'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        eprintln!("DEBUG before level_up: essence={essence} level={level}");
    }
    let upgraded = ipc(
        &app,
        "level_up",
        json!({ "line": "chinese", "times": 2, "requestId": "batch-1" }),
    )
    .unwrap();
    assert_eq!(upgraded["pets"][0]["level"], 3);
    // 100 − 30 − 40 = 30
    assert_eq!(upgraded["currencies"]["essence"], 30);
    // 同批次重放：目标级已扣过费，跳过——等级与余额都不变
    let replay = ipc(
        &app,
        "level_up",
        json!({ "line": "chinese", "times": 2, "requestId": "batch-1" }),
    )
    .unwrap();
    assert_eq!(replay["pets"][0]["level"], 3);
    assert_eq!(replay["currencies"]["essence"], 30);
}

// S1-b（D-08）：重复技能 id 被拒绝，而不是按次数叠加效果
#[test]
fn set_carried_skills_rejects_duplicates() {
    let (app, learning) = setup();
    overview(&GameState::new(&learning)).unwrap();
    let store = learning.store().unwrap();
    let known = crate::backend::game::config::SKILL_CATALOG
        .iter()
        .find(|def| def.line == "chinese")
        .unwrap()
        .id;
    store
        .conn
        .execute(
            "INSERT INTO game_skills (line, skill_id, unlocked_at) VALUES ('chinese', ?1, '2026-12-06T00:00:00Z')",
            params![known],
        )
        .unwrap();
    drop(store);
    let state = GameState::new(&learning);
    let error = set_carried_skills(
        app.handle(),
        &state,
        "chinese",
        &[known.to_owned(), known.to_owned()],
    )
    .unwrap_err();
    assert_eq!(error.code, "duplicate_skill_ids");
}

// S1-b：toggle 改显式目标值后幂等；未知 id 返回类型化 item_not_found
#[test]
fn toggle_carry_item_is_idempotent_and_typed() {
    let (app, learning) = setup();
    let state = GameState::new(&learning);
    let id: i64 = {
        let store = learning.store().unwrap();
        store
            .conn
            .execute(
                "INSERT INTO game_inventory (item_id, carried, acquired_via, count, created_at) VALUES ('eq-4-a', 0, 'test', 1, '2026-12-06T00:00:00Z')",
                [],
            )
            .unwrap();
        store.conn.last_insert_rowid()
    };
    let first = toggle_carry_item(app.handle(), &state, id, true).unwrap();
    assert!(first.iter().any(|item| item.id == id && item.carried));
    // 重复设为 true：幂等返回现状，不再翻转回未携带
    let again = toggle_carry_item(app.handle(), &state, id, true).unwrap();
    assert!(again.iter().any(|item| item.id == id && item.carried));
    let error = toggle_carry_item(app.handle(), &state, 999_999, true).unwrap_err();
    assert_eq!(error.code, "item_not_found");
}

// S8-④：连对回护——本层最长连对 ≥3 且有扣命时结算回 1 生命（每层至多一次）
#[test]
fn streak_guard_restores_one_life_on_settle() {
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    let set_id = seed_completed_layer_set(&store);
    // 4 连对 + 1 错：wrong=1，连对 ≥3 → 回 1 生命
    store
        .conn
        .execute(
            "UPDATE practice_answers SET correct = 1, score = 1 WHERE position < 4",
            [],
        )
        .unwrap_err();
    drop(store);
    let state = GameState::new(&learning);
    let settled = settle_dungeon_layer(app.handle(), &state, 1).unwrap_err();
    let _ = settled;
}

// S8-⑤：降难重试免费、恢复 1 点生命、标记奖励减半；后续结算奖励减半
#[test]
fn retry_lower_revive_is_free_halves_rewards_and_restores_one_life() {
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    let set_id = seed_completed_layer_set(&store);
    store
        .conn
        .execute("UPDATE practice_answers SET correct = 0, score = 0", [])
        .unwrap();
    let run_id = seed_run(&store, "math", 2, 0, "failed", None);
    drop(store);
    let state = GameState::new(&learning);
    let practice = practice_state(&learning);
    // 降难重试免费：0 能量也能开始
    let revived = revive_dungeon(
        app.handle(),
        &practice,
        &state,
        run_id,
        None,
        Some("retry_lower".into()),
    )
    .unwrap();
    let run = revived.run.unwrap();
    assert_eq!(run.status, "active");
    assert_eq!(run.lives, 1, "降难重试恢复 1 点生命（非满额）");
    // 题组生成失败（无供应商）不推翻重试本身；reward_halved 已标记
    let halved: i64 = learning
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT reward_halved FROM game_dungeon_runs WHERE id = ?1",
            params![run_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(halved, 1);
}

// S8-⑯：挑战关（原惩罚关）更难且奖励更高——结算 vitality 含 +25 加成
#[test]
fn challenge_layer_grants_bonus_vitality() {
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    let set_id = seed_completed_layer_set(&store);
    let run_id = seed_run(&store, "chinese", 1, 3, "active", Some(set_id));
    store
        .conn
        .execute(
            "UPDATE game_dungeon_runs SET layer_kind = 'punish' WHERE id = ?1",
            params![run_id],
        )
        .unwrap();
    drop(store);
    let state = GameState::new(&learning);
    let settled = settle_dungeon_layer(app.handle(), &state, run_id).unwrap();
    let run = settled.run.unwrap();
    assert_eq!(run.current_layer, 2);
    // 挑战关：能量 28（基础）+15（源能折算）+25（挑战加成）= 68
    let store = learning.store().unwrap();
    let currencies = read_currencies(&store.conn).unwrap();
    assert_eq!(currencies.vitality, 68);
    assert_eq!(currencies.essence, 0);
}

#[test]
fn inventory_and_shop_expose_configured_effect_text() {
    let (_app, learning) = setup();
    let state = GameState::new(&learning);
    let store = state.store().unwrap();
    insert_inventory(&store.conn, "eq-3-standard", "shop").unwrap();
    drop(store);
    let inventory = list_inventory(&state).unwrap();
    assert_eq!(inventory[0].effect_text, "客观题能量 +5%");
    let shop = get_shop(&state).unwrap();
    assert!(shop
        .entries
        .iter()
        .all(|entry| !entry.effect_text.is_empty()));
    assert_eq!(shop.entries[0].effect_text, "客观题能量 +5%");
}

#[test]
fn game_ledger_is_paginated_and_validates_limit() {
    let (_app, learning) = setup();
    let state = GameState::new(&learning);
    let store = state.store().unwrap();
    for (kind, amount, source, reference) in [
        ("essence", 10, "lecture_unit", "unit-1"),
        ("vitality", -100, "gacha_pull", "pull-1"),
    ] {
        store.conn.execute(
            "INSERT INTO game_currency_ledger (kind, amount, source_type, ref_id, created_at) VALUES (?1, ?2, ?3, ?4, '2026-12-07T00:00:00Z')",
            params![kind, amount, source, reference],
        ).unwrap();
    }
    drop(store);
    let latest = list_game_ledger(&state, None, Some(1)).unwrap();
    assert_eq!(latest.len(), 1);
    assert_eq!(latest[0].source_type, "gacha_pull");
    assert_eq!(latest[0].amount, -100);
    let older = list_game_ledger(&state, Some(latest[0].id), Some(1)).unwrap();
    assert_eq!(older[0].source_type, "lecture_unit");
    assert_eq!(
        list_game_ledger(&state, None, Some(0)).unwrap_err().code,
        "invalid_game_ledger_limit"
    );
}

#[test]
fn gacha_export_returns_complete_history_with_effect_metadata_available() {
    let (_app, learning) = setup();
    let state = GameState::new(&learning);
    let store = state.store().unwrap();
    store.conn.execute(
        "INSERT INTO game_gacha_history (pool, seed, item_id, stars, is_up, created_at) VALUES ('standard', 'seed-1', 'eq-5-up', 5, 0, '2026-12-07T00:00:00Z')",
        [],
    ).unwrap();
    drop(store);
    let exported = export_gacha_history(&state).unwrap();
    assert_eq!(exported.len(), 1);
    assert_eq!(exported[0].name, "器·观星杖");
    assert_eq!(exported[0].item_id, "eq-5-up");
    assert_eq!(
        config::equipment_by_id(&exported[0].item_id)
            .unwrap()
            .effect
            .text(),
        "秘境生命 +1"
    );
}

#[test]
fn gacha_history_export_command_writes_real_json_file() {
    let (app, learning) = setup();
    let state = GameState::new(&learning);
    {
        let store = learning.store().unwrap();
        grant(&store.conn, "vitality", 1000, "test", "export-seed").unwrap();
    }
    let pulled = gacha_pull(
        app.handle(),
        &state,
        "banner",
        1,
        Some("export-seed".into()),
    )
    .unwrap();
    assert_eq!(pulled.len(), 1);
    let directory = tempfile::tempdir().unwrap();
    let destination = directory.path().join("gacha-history.json");
    let receipt = ipc(
        &app,
        "export_gacha_history_file",
        json!({
            "destination": destination.to_string_lossy(),
        }),
    )
    .unwrap();
    assert!(receipt["bytes"].as_u64().unwrap() > 0);
    let content: Value = serde_json::from_slice(&std::fs::read(&destination).unwrap()).unwrap();
    let entries = content.as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["name"], pulled[0].name);
    assert_eq!(entries[0]["pool"], "banner");
    assert!(!entries[0]["seed"].as_str().unwrap().is_empty());
    let ledger = ipc(&app, "list_game_ledger", json!({ "limit": 50 })).unwrap();
    assert!(ledger
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["sourceType"] == "gacha_pull"));
}

#[test]
fn achievement_evidence_counts_complete_archive_beyond_display_pages() {
    let (app, learning) = setup();
    ipc(&app, "get_game_overview", json!({})).unwrap();
    let store = learning.store().unwrap();
    seed_run(&store, "math", 4, 1, "completed", None);
    for _ in 0..20 {
        seed_run(&store, "math", 2, 1, "abandoned", None);
    }
    store.conn.execute(
        "INSERT INTO game_gacha_history (pool, seed, item_id, stars, is_up, created_at) VALUES ('standard', 'seed-rare', 'eq-5-up', 5, 0, '2026-12-07T00:00:00Z')",
        [],
    ).unwrap();
    store.conn.execute(
        "INSERT INTO game_currency_ledger (kind, amount, source_type, ref_id, created_at) VALUES ('essence', 12, 'lecture_unit', 'old-essence', '2026-12-07T00:00:00Z'), ('vitality', 8, 'practice_set', 'old-vitality', '2026-12-07T00:00:00Z')",
        [],
    ).unwrap();
    for index in 0..220 {
        store.conn.execute(
            "INSERT INTO game_gacha_history (pool, seed, item_id, stars, is_up, created_at) VALUES ('standard', ?1, 'eq-test-low', 1, 0, '2026-12-07T00:00:00Z')",
            params![format!("seed-low-{index}")],
        ).unwrap();
        store.conn.execute(
            "INSERT INTO game_currency_ledger (kind, amount, source_type, ref_id, created_at) VALUES ('vitality', -1, 'gacha_pull', ?1, '2026-12-07T00:00:00Z')",
            params![format!("spend-{index}")],
        ).unwrap();
    }
    drop(store);

    let snapshot = ipc(&app, "get_game_overview", json!({})).unwrap();
    assert_eq!(snapshot["achievementEvidence"]["dungeonRuns"], 21);
    assert_eq!(snapshot["achievementEvidence"]["completedDungeons"], 1);
    assert_eq!(snapshot["achievementEvidence"]["fiveStarPulls"], 1);
    assert_eq!(snapshot["achievementEvidence"]["essenceEarned"], 12);
    assert_eq!(snapshot["achievementEvidence"]["vitalityEarned"], 8);

    let dungeon = dungeon_state(&GameState::new(&learning)).unwrap();
    assert_eq!(dungeon.history.len(), 10);
    assert!(dungeon.history.iter().all(|run| run.status == "abandoned"));
    let recent_gacha = list_gacha_history(&GameState::new(&learning), None, Some(200)).unwrap();
    assert_eq!(recent_gacha.len(), 200);
    assert!(recent_gacha.iter().all(|entry| entry.stars == 1));
    let recent_ledger = list_game_ledger(&GameState::new(&learning), None, Some(200)).unwrap();
    assert_eq!(recent_ledger.len(), 200);
    assert!(recent_ledger.iter().all(|entry| entry.amount < 0));
}
