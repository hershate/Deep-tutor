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
        ipc(&app, "level_up", json!({ "line": "chinese" })).unwrap_err()["code"],
        "insufficient_essence"
    );
    {
        let store = learning.store().unwrap();
        grant(&store.conn, "essence", 100, "test", "t1").unwrap();
    }
    let snapshot = ipc(&app, "level_up", json!({ "line": "chinese" })).unwrap();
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
    ipc(&app, "level_up", json!({ "line": "chinese" })).unwrap();
    // 同一 (source_type, ref_id) 的重复入账不生效：直接重放 grant 不加钱
    {
        let store = learning.store().unwrap();
        grant(&store.conn, "essence", 100, "test", "t1").unwrap();
        grant(&store.conn, "essence", 100, "test", "t2").unwrap();
    }
    let snapshot = ipc(&app, "level_up", json!({ "line": "chinese" })).unwrap();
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
    assert_eq!(
        ipc(&app, "level_up", json!({ "line": "chinese" })).unwrap_err()["code"],
        "level_cap"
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
    assert_eq!(focus_reward_vitality(0, 0, 20), 0);
    assert_eq!(focus_reward_vitality(1799, 0, 20), 0);
    assert_eq!(focus_reward_vitality(1800, 0, 20), 1);
    assert_eq!(focus_reward_vitality(5400, 0, 20), 3);
    assert_eq!(focus_reward_vitality(7200, 18, 20), 2);
    assert_eq!(focus_reward_vitality(7200, 20, 20), 0);
    assert_eq!(focus_reward_vitality(7200, 25, 20), 0);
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
        // 近期入账触发宽限：近 24h 内有任何学习行为时，全队衰减减半（全局口径）
        grant(&store.conn, "essence", 1, "test", "recent").unwrap();
    }
    let halved = overview(&GameState::new(&learning)).unwrap();
    // 减半衰减：80 - floor(25×2×0.5) = 55（两只一致，宽限是玩家级而非宠物级）
    assert_eq!(halved.pets[0].hunger, 55);
    assert_eq!(halved.pets[1].hunger, 55);
    {
        // 清掉入账再拨回过去：无近期行为时走全额衰减分支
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
    // 全额衰减：55 - floor(25×2) = 5
    assert_eq!(full.pets[0].hunger, 5);
    assert_eq!(full.pets[1].hunger, 5);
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
    let again = ipc(
        &app,
        "care_for_pet",
        json!({ "line": "chinese", "action": "feed" }),
    )
    .unwrap();
    assert_eq!(again["pets"][0]["hunger"], 100);
    assert_eq!(again["currencies"]["vitality"], 0);
    assert_eq!(
        ipc(
            &app,
            "care_for_pet",
            json!({ "line": "chinese", "action": "feed" })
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
