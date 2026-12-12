use super::*;
use crate::backend::BackendState;
use serde_json::{json, Value};
use std::sync::Mutex;
use tauri::{
    ipc::{CallbackFn, InvokeBody},
    webview::InvokeRequest,
    Manager,
};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

fn setup() -> (tauri::App<tauri::test::MockRuntime>, LearningState) {
    let learning = LearningState::for_tests().unwrap();
    let path = learning.database_path();
    let providers = learning.provider_state();
    let app = tauri::test::mock_builder()
        .manage(BackendState {
            store: Mutex::new(learning.store().unwrap()),
            materials: learning.material_state(),
            providers: providers.shared(),
            learning: learning.shared(),
            agent: crate::backend::agent::AgentState::new(path, &providers, &learning),
            practice: crate::backend::practice::PracticeState::new(path, &providers, &learning),
            review: crate::backend::review::ReviewState::new(path, &learning),
            knowledge: crate::backend::knowledge::KnowledgeState::new(
                path,
                &providers,
                &learning.material_state(),
            ),
            community: crate::backend::community::CommunityState::new(path),
            plugins: crate::backend::plugins::PluginState::new(path).unwrap(),
            sharing: crate::backend::sharing::SharingState::new(&learning),
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_maintenance_report,
            commands::cleanup_orphan_files,
            commands::vacuum_database,
            crate::backend::commands::events_since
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

fn write(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

#[test]
fn failed_report_broadcasts_maintenance_failed_and_the_panel_ignores_it() {
    // P-007：体检失败会广播 maintenance.failed，前端若消费它再去拉报告，
    // 就形成自激循环（拉报告 → 报告读取失败 → 再写再广播 maintenance.failed
    // → 再拉报告）：错误提示风暴 + events 表无界增长 + 目录遍历持续空转。
    // 修复在消费端切断，后端广播语义不变（审计事件仍须落库）——两处都要
    // 有检出通道，否则任一侧回退都无人发现
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    // 制造真实失败：外键异常让体检报告直接报错
    store.conn.execute("PRAGMA foreign_keys = OFF", []).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO learning_plan_materials (plan_id, material_id) VALUES (999, 999)",
            [],
        )
        .unwrap();
    store.conn.execute("PRAGMA foreign_keys = ON", []).unwrap();
    assert_eq!(
        ipc(&app, "get_maintenance_report", json!({})).unwrap_err()["code"],
        "foreign_key_violation"
    );
    // 后端语义不变：失败仍写入并广播 maintenance.failed
    let failures: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM events WHERE kind = 'maintenance.failed'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(failures, 1, "体检失败必须留下 maintenance.failed 审计事件");
    // 前端消费端必须忽略该事件，且忽略分支早于拉取报告
    let panel = include_str!("../../../../src/components/MaintenancePanel.tsx");
    let guard = panel
        .find("event.kind === 'maintenance.failed'")
        .expect("面板必须显式忽略 maintenance.failed 事件");
    let pull = panel
        .find("void pullReport()")
        .expect("面板仍在事件回调里拉取报告");
    assert!(guard < pull, "忽略分支必须早于拉取报告，否则自激循环仍在");
}

#[test]
fn cleanup_preserves_valid_data_and_vacuum_reports_actual_results() {
    // 31#3：宽限覆盖置零——刚写入的 backup-work/anki 导出立即视为过期孤儿
    *GRACE_OVERRIDE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = Some(std::time::Duration::ZERO);
    let (app, learning) = setup();
    let root = learning.database_path().parent().unwrap();
    let material = crate::backend::materials::import_text(
        app.handle(),
        &learning.material_state(),
        "保留.txt".into(),
        "有效原件".into(),
    )
    .unwrap()
    .material;
    let original = root
        .join("materials/originals")
        .join(format!("{}.txt", material.sha256));
    assert!(original.is_file());
    crate::backend::plugins::install(app.handle(), &crate::backend::plugins::PluginState::new(learning.database_path()).unwrap(), json!({"id": "valid.events", "name": "有效插件", "version": "1.0.0", "description": "真实清单", "kind": "events", "subscriptions": []}).to_string()).unwrap();
    let timestamp = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
    let store = learning.store().unwrap();
    store.conn.execute("INSERT INTO agent_sessions (title, plan_id, provider_id, created_at, updated_at) VALUES ('会话', 'plan-1', 'p1', ?1, ?1)", params![timestamp]).unwrap();
    store.conn.execute("INSERT INTO agent_artifacts (session_id, path, plan_id, stage_id, unit_index, content_json, sha256, status, created_at, expires_at) VALUES (1, 'real.json', 'plan-1', 'stage-1', 0, '{}', 'real', 'committed', ?1, '2099-01-01T00:00:00Z')", params![timestamp]).unwrap();
    write(root, "agent-workspaces/1/scratch/real.json", "{}");
    write(root, "materials/originals/orphan.txt", "orphan");
    write(root, "agent-workspaces/999/scratch/orphan.json", "{}");
    write(root, "plugins/stale.events/manifest.json", &json!({"id": "stale.events", "name": "过期插件", "version": "1.0.0", "description": "失效记录", "kind": "events", "subscriptions": []}).to_string());
    // 14#19：安装中断残留——无清单空目录
    std::fs::create_dir_all(root.join("plugins/broken.events")).unwrap();
    write(root, "backup-work/123-4/state.db", "snapshot");
    write(root, "exports/anki-123-4.db", "stale");
    store.conn.execute("INSERT INTO materials (title, kind, size, sha256, status, progress, parse_mode, text_length, source_meta, created_at, updated_at) VALUES ('缺失', 'txt', 1, ?1, 'metadata_only', 0, '', 0, '', ?2, ?2)", params!["a".repeat(64), timestamp]).unwrap();
    let report = ipc(&app, "get_maintenance_report", json!({})).unwrap();
    assert_eq!(report["database"]["integrity"], "ok");
    assert_eq!(report["database"]["journalMode"], "wal");
    // P-113：SCHEMA_VERSION 递增至 5（resources 快照补 status 字段的迁移补登记）
    // v6：游戏化激励层（game_pets + game_currency_ledger，Phase 1）
    // v7：practice_sets.plan_id 放宽为可空（随机/秘境出题，Phase 3）
    // v8：秘境闯关（game_dungeon_runs，Phase 3 切片 C）
    // v9：祈愿与装备（库存/祈愿状态/祈愿历史，Phase 4）
    // v10：技能与转职（game_skills；game_pets 增列，Phase 5/6）
    // v11：边界加固（CHECK 约束重建、单活跃秘境索引、库存聚合，S1）
    // v12：主观题草稿（practice_answer_drafts，B-s10/S2）
    // v13：难度带状态（practice_difficulty_state，S5/G-07）
    // v14：降难重试标记（reward_halved，S8）+ level CHECK 放宽到 100（S6/⑭）
    // v15：逐题生成指标（practice_generation_metrics，M6）
    // v16：提前生成任务（proactive_jobs，M6）
    assert_eq!(report["database"]["schemaVersion"], 20);
    assert_eq!(report["orphans"]["originals"].as_array().unwrap().len(), 1);
    assert_eq!(report["orphans"]["scratch"].as_array().unwrap().len(), 1);
    assert_eq!(report["orphans"]["plugins"].as_array().unwrap().len(), 2);
    assert_eq!(report["orphans"]["tempdirs"].as_array().unwrap().len(), 2);
    assert_eq!(
        report["orphans"]["missingOriginals"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let cleanup = ipc(&app, "cleanup_orphan_files", json!({})).unwrap();
    // originals 1 + scratch 1 + plugins 2（stale 与 broken）
    assert_eq!(cleanup["deletedFiles"], 4);
    assert_eq!(cleanup["deletedTempItems"], 2);
    assert_eq!(cleanup["failures"], json!([]));
    assert!(cleanup["freedBytes"].as_u64().unwrap() > 0);
    assert!(original.is_file());
    assert!(root.join("agent-workspaces/1/scratch/real.json").is_file());
    assert!(root.join("plugins/valid.events/manifest.json").is_file());
    assert!(!root.join("materials/originals/orphan.txt").exists());
    assert!(!root
        .join("agent-workspaces/999/scratch/orphan.json")
        .exists());
    assert!(!root.join("plugins/stale.events/manifest.json").exists());
    assert!(!root.join("plugins/broken.events").exists());
    assert!(!root.join("backup-work/123-4").exists());
    assert!(!root.join("exports/anki-123-4.db").exists());
    let after = ipc(&app, "get_maintenance_report", json!({})).unwrap();
    assert!(after["orphans"]["originals"].as_array().unwrap().is_empty());
    assert!(after["orphans"]["scratch"].as_array().unwrap().is_empty());
    assert!(after["orphans"]["plugins"].as_array().unwrap().is_empty());
    assert!(after["orphans"]["tempdirs"].as_array().unwrap().is_empty());
    assert_eq!(
        after["orphans"]["missingOriginals"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let vacuum = ipc(&app, "vacuum_database", json!({})).unwrap();
    assert!(vacuum["beforeBytes"].as_u64().unwrap() > 0);
    assert!(vacuum["afterBytes"].as_u64().unwrap() > 0);
    assert_eq!(vacuum["walLog"], 0);
    assert_eq!(vacuum["walCheckpointed"], 0);
    assert_eq!(vacuum["walBusy"], 0);
    assert_eq!(vacuum["journalMode"], "wal");
    let events = ipc(&app, "events_since", json!({"lastId": 0})).unwrap();
    let kinds = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["kind"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(
        kinds.contains(&"maintenance.scan_completed")
            && kinds.contains(&"maintenance.cleanup_completed")
            && kinds.contains(&"maintenance.vacuum_completed")
    );
    *GRACE_OVERRIDE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = None;
}

// 31#3：宽限方向回归——进行中的 backup-work/anki 导出/清单 tmp 刚写入时
// 处于宽限期内，不报告也不清理（原先方向写反，刚写入即被当孤儿删除）
#[test]
fn grace_window_protects_in_flight_files() {
    let (app, learning) = setup();
    let root = learning.database_path().parent().unwrap();
    write(root, "plugins/.manifest-7.tmp", "partial");
    write(root, "backup-work/123-4/state.db", "snapshot");
    write(root, "exports/anki-123-4.db", "in-flight");
    let report = ipc(&app, "get_maintenance_report", json!({})).unwrap();
    assert!(report["orphans"]["tempdirs"].as_array().unwrap().is_empty());
    assert!(report["orphans"]["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| !item["path"].as_str().unwrap().contains(".manifest-")));
    let cleanup = ipc(&app, "cleanup_orphan_files", json!({})).unwrap();
    assert_eq!(cleanup["deletedTempItems"], 0);
    assert!(root.join("plugins/.manifest-7.tmp").is_file());
    assert!(root.join("backup-work/123-4/state.db").is_file());
    assert!(root.join("exports/anki-123-4.db").is_file());
}

// 65#1：过期 agent 产物在扫描中按孤儿呈现，清理命令物理回收行与文件；
// 未过期产物的行与文件不受影响
#[test]
fn expired_agent_artifacts_are_purged_on_cleanup() {
    *GRACE_OVERRIDE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = Some(std::time::Duration::ZERO);
    let (app, learning) = setup();
    let root = learning.database_path().parent().unwrap();
    let timestamp = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
    let store = learning.store().unwrap();
    store.conn.execute("INSERT INTO agent_sessions (title, plan_id, provider_id, created_at, updated_at) VALUES ('会话', 'plan-1', 'p1', ?1, ?1)", params![timestamp]).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO agent_artifacts (session_id, path, plan_id, stage_id, unit_index, content_json, sha256, status, created_at, expires_at) VALUES (1, 'expired.json', 'plan-1', 'stage-1', 0, '{}', 'old', 'committed', ?1, '2000-01-01T00:00:00Z')",
            params![timestamp],
        )
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO agent_artifacts (session_id, path, plan_id, stage_id, unit_index, content_json, sha256, status, created_at, expires_at) VALUES (1, 'alive.json', 'plan-1', 'stage-1', 0, '{}', 'new', 'committed', ?1, '2099-01-01T00:00:00Z')",
            params![timestamp],
        )
        .unwrap();
    write(root, "agent-workspaces/1/scratch/expired.json", "expired");
    write(root, "agent-workspaces/1/scratch/alive.json", "alive");
    let report = ipc(&app, "get_maintenance_report", json!({})).unwrap();
    let scratch = report["orphans"]["scratch"].as_array().unwrap();
    assert_eq!(scratch.len(), 1);
    assert!(scratch[0]["path"]
        .as_str()
        .unwrap()
        .contains("expired.json"));
    let cleanup = ipc(&app, "cleanup_orphan_files", json!({})).unwrap();
    assert_eq!(cleanup["deletedFiles"], 1);
    assert_eq!(cleanup["failures"], json!([]));
    let remaining: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM agent_artifacts WHERE path = 'expired.json'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(remaining, 0, "过期行必须连同文件一起物理删除");
    assert!(!root
        .join("agent-workspaces/1/scratch/expired.json")
        .exists());
    assert!(root.join("agent-workspaces/1/scratch/alive.json").is_file());
    let alive: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM agent_artifacts WHERE path = 'alive.json'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(alive, 1);
    let after = ipc(&app, "get_maintenance_report", json!({})).unwrap();
    assert!(after["orphans"]["scratch"].as_array().unwrap().is_empty());
    *GRACE_OVERRIDE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = None;
}

// 65#3：sync 目录存量超出保留数的 json 与宽限期外的下载临时件按孤儿
// 扫描清理；非 sync- 前缀或段非数字的文件不动
#[test]
fn sync_directory_leftovers_are_scanned_and_cleaned() {
    let (app, learning) = setup();
    let root = learning.database_path().parent().unwrap();
    for index in 0..12 {
        write(root, &format!("sync/sync-100-{index}.json"), "{}");
    }
    write(root, "sync/sync-100-3.download-7", "partial");
    write(root, "sync/sync-100-4.previous-2", "backup");
    write(root, "sync/notes.txt", "foreign");
    write(root, "sync/sync-weird.json", "foreign");
    // 默认宽限：临时件刚写入受保护，仅超量 json（保留 10 份）报告
    let report = ipc(&app, "get_maintenance_report", json!({})).unwrap();
    assert_eq!(report["orphans"]["sync"].as_array().unwrap().len(), 2);
    let cleanup = ipc(&app, "cleanup_orphan_files", json!({})).unwrap();
    assert_eq!(cleanup["deletedFiles"], 2);
    assert!(root.join("sync/sync-100-3.download-7").is_file());
    // 宽限归零：崩溃遗留的临时件进入清理
    *GRACE_OVERRIDE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = Some(std::time::Duration::ZERO);
    let report = ipc(&app, "get_maintenance_report", json!({})).unwrap();
    assert_eq!(report["orphans"]["sync"].as_array().unwrap().len(), 2);
    let cleanup = ipc(&app, "cleanup_orphan_files", json!({})).unwrap();
    assert_eq!(cleanup["deletedFiles"], 2);
    assert!(!root.join("sync/sync-100-3.download-7").exists());
    assert!(!root.join("sync/sync-100-4.previous-2").exists());
    assert!(root.join("sync/notes.txt").is_file(), "非本应用产物不动");
    assert!(
        root.join("sync/sync-weird.json").is_file(),
        "段非数字不视为本应用产物"
    );
    let jsons = std::fs::read_dir(root.join("sync"))
        .unwrap()
        .filter_map(std::result::Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".json"))
        .count();
    assert_eq!(jsons, 11, "保留最近 10 份 + 1 份外来 json");
    *GRACE_OVERRIDE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = None;
}

// 65#4/65#7：materials.reset-{n} 残留目录与迁移 staging 库纳入 tempdirs
// 扫描；宽限期内（reset 可能正在进行）不报告
#[test]
fn reset_residue_and_migration_tmp_are_reported() {
    let (app, learning) = setup();
    let root = learning.database_path().parent().unwrap();
    write(root, "materials.reset-42/keep.txt", "residue");
    let staged_name = format!(
        "{}.migration-tmp",
        learning
            .database_path()
            .file_name()
            .unwrap()
            .to_string_lossy()
    );
    write(root, &staged_name, "staged db");
    std::fs::create_dir_all(root.join("materials.reset-abc")).unwrap();
    let report = ipc(&app, "get_maintenance_report", json!({})).unwrap();
    assert!(
        report["orphans"]["tempdirs"].as_array().unwrap().is_empty(),
        "宽限期内可能正在进行 reset/迁移，不报告"
    );
    *GRACE_OVERRIDE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = Some(std::time::Duration::ZERO);
    let report = ipc(&app, "get_maintenance_report", json!({})).unwrap();
    let tempdirs = report["orphans"]["tempdirs"].as_array().unwrap();
    assert_eq!(tempdirs.len(), 2);
    let paths = tempdirs
        .iter()
        .map(|item| item["path"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(paths.contains(&"materials.reset-42"));
    assert!(paths.contains(&staged_name.as_str()));
    let cleanup = ipc(&app, "cleanup_orphan_files", json!({})).unwrap();
    assert_eq!(cleanup["deletedTempItems"], 2);
    assert!(!root.join("materials.reset-42").exists());
    assert!(!root.join(&staged_name).exists());
    assert!(
        root.join("materials.reset-abc").exists(),
        "非数字后缀不视为 reset 中间态"
    );
    *GRACE_OVERRIDE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = None;
}

#[test]
fn foreign_key_violations_and_future_schema_are_rejected_without_deleting_files() {
    let (app, learning) = setup();
    let root = learning.database_path().parent().unwrap();
    write(root, "materials/originals/orphan.txt", "must remain");
    let store = learning.store().unwrap();
    store.conn.execute("PRAGMA foreign_keys = OFF", []).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO learning_plan_materials (plan_id, material_id) VALUES (999, 999)",
            [],
        )
        .unwrap();
    store.conn.execute("PRAGMA foreign_keys = ON", []).unwrap();
    assert_eq!(
        ipc(&app, "get_maintenance_report", json!({})).unwrap_err()["code"],
        "foreign_key_violation"
    );
    assert_eq!(
        ipc(&app, "cleanup_orphan_files", json!({})).unwrap_err()["code"],
        "foreign_key_violation"
    );
    assert_eq!(
        ipc(&app, "vacuum_database", json!({})).unwrap_err()["code"],
        "foreign_key_violation"
    );
    assert!(root.join("materials/originals/orphan.txt").is_file());
    store
        .conn
        .execute("CREATE TABLE future_canary (id INTEGER)", [])
        .unwrap();
    store.conn.execute("PRAGMA user_version = 99", []).unwrap();
    let schema = |connection: &rusqlite::Connection| {
        let mut statement = connection
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap();
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap()
    };
    let before = schema(&store.conn);
    let error = learning.store().err().expect("未来版本必须拒绝打开");
    assert_eq!(error.code, "unsupported_schema");
    assert_eq!(
        schema(&store.conn),
        before,
        "拒绝未来版本之前不得执行任何建表迁移"
    );
}

// 117#2：install 的 rename→commit 毫秒窗防护——未入库的年轻清单与年轻空
// 目录处于宽限期，不报孤儿也不清理（原先清单无宽限，并发清理可把安装成功
// 的插件变成 reload 永久失败的僵尸行）；超过宽限期后按孤儿报出并回收
#[test]
fn install_window_manifest_and_dir_get_grace() {
    let (app, learning) = setup();
    let root = learning.database_path().parent().unwrap();
    write(
        root,
        "plugins/fresh.events/manifest.json",
        &json!({"id": "fresh.events", "name": "安装中", "version": "1.0.0", "description": "rename 后 commit 前的清单", "kind": "events", "subscriptions": ["focus.*"]}).to_string(),
    );
    std::fs::create_dir_all(root.join("plugins/broken.events")).unwrap();
    let report = ipc(&app, "get_maintenance_report", json!({})).unwrap();
    assert!(report["orphans"]["plugins"].as_array().unwrap().is_empty());
    let cleanup = ipc(&app, "cleanup_orphan_files", json!({})).unwrap();
    assert_eq!(cleanup["deletedFiles"], 0);
    assert!(root.join("plugins/fresh.events/manifest.json").is_file());
    assert!(root.join("plugins/broken.events").is_dir());
    // 宽限置零（模拟超过宽限期的遗留）→ 同一布局按孤儿报出并整目录回收
    *GRACE_OVERRIDE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = Some(std::time::Duration::ZERO);
    let stale = ipc(&app, "get_maintenance_report", json!({})).unwrap();
    let paths: Vec<&str> = stale["orphans"]["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["path"].as_str().unwrap())
        .collect();
    assert!(
        paths.contains(&"plugins/fresh.events/manifest.json"),
        "{paths:?}"
    );
    assert!(
        paths.contains(&"plugins/broken.events/manifest.json"),
        "{paths:?}"
    );
    let cleaned = ipc(&app, "cleanup_orphan_files", json!({})).unwrap();
    assert_eq!(cleaned["deletedFiles"], 2);
    assert!(!root.join("plugins/fresh.events").exists());
    assert!(!root.join("plugins/broken.events").exists());
    *GRACE_OVERRIDE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = None;
}

// 117#2（B-13 库驱动）：已安装但清单缺失——整目录被误删的僵尸行与只留目录
// 两种形态都能在体检报出（原先依赖 read_dir 枚举到插件目录，整目录被删的
// 僵尸行零可见：reload 恒失败、重装被 already_installed 挡死）
#[test]
fn installed_plugin_missing_manifest_is_reported() {
    let (app, learning) = setup();
    let root = learning.database_path().parent().unwrap();
    let timestamp = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
    let store = learning.store().unwrap();
    for id in ["zombie.events", "half.events"] {
        store.conn.execute(
            "INSERT INTO plugins (id, name, version, description, kind, manifest_json, created_at, updated_at) VALUES (?1, '僵尸', '1.0.0', '清单被并发清理误删', 'events', '{}', ?2, ?2)",
            params![id, timestamp],
        ).unwrap();
    }
    // zombie.events：整目录不存在；half.events：目录在、manifest.json 缺失
    write(
        root,
        "plugins/half.events/keep.txt",
        "安装态目录不被孤儿清理触碰",
    );
    let report = ipc(&app, "get_maintenance_report", json!({})).unwrap();
    let missing: Vec<&str> = report["orphans"]["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|issue| issue["code"] == "plugin_manifest_missing")
        .map(|issue| issue["message"].as_str().unwrap())
        .collect();
    assert_eq!(missing.len(), 2, "{missing:?}");
    assert!(missing
        .iter()
        .any(|message| message.contains("zombie.events")));
    assert!(missing
        .iter()
        .any(|message| message.contains("half.events")));
    let cleanup = ipc(&app, "cleanup_orphan_files", json!({})).unwrap();
    assert_eq!(cleanup["deletedFiles"], 0, "安装态目录不得被孤儿清理触碰");
    assert!(root.join("plugins/half.events/keep.txt").is_file());
}

// 117#4：整目录回收的 freedBytes 按删前目录实际内容入账（原先只记清单
// 字节，目录内 assets 等其余文件全部漏记）；deletedFiles 不因占位项虚高
#[test]
fn cleanup_accounts_directory_bytes() {
    *GRACE_OVERRIDE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = Some(std::time::Duration::ZERO);
    let (app, learning) = setup();
    let root = learning.database_path().parent().unwrap();
    write(
        root,
        "plugins/gone.events/manifest.json",
        &json!({"id": "gone.events", "name": "孤儿", "version": "1.0.0", "description": "整目录回收", "kind": "events", "subscriptions": []}).to_string(),
    );
    write(
        root,
        "plugins/gone.events/assets/payload.bin",
        &"x".repeat(8192),
    );
    let report = ipc(&app, "get_maintenance_report", json!({})).unwrap();
    assert_eq!(report["orphans"]["plugins"].as_array().unwrap().len(), 1);
    let cleanup = ipc(&app, "cleanup_orphan_files", json!({})).unwrap();
    assert_eq!(cleanup["deletedFiles"], 1);
    assert!(
        cleanup["freedBytes"].as_u64().unwrap() >= 8192,
        "目录内非清单文件的实际字节必须计入 freedBytes：{cleanup}"
    );
    assert!(!root.join("plugins/gone.events").exists());
    *GRACE_OVERRIDE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = None;
}

#[test]
fn imported_orphan_originals_are_neither_missing_nor_cleanable() {
    // P-022：备份导入把白名单外扩展名的原件保留为 `{sha}.orphan-{ext}`
    // （transfer.rs 165#1），运维扫描须认这两种落盘名——否则该原件既被
    // 误报「缺失原件」，又被当成无引用孤儿在宽限期后物理删除
    let (app, learning) = setup();
    let root = learning.database_path().parent().unwrap();
    let store = learning.store().unwrap();
    let timestamp = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
    let sha = "b".repeat(64);
    store.conn.execute("INSERT INTO materials (title, kind, size, sha256, status, progress, parse_mode, text_length, source_meta, created_at, updated_at) VALUES ('外部原件', 'xyz', 4, ?1, 'metadata_only', 0, '', 0, '', ?2, ?2)", params![sha, timestamp]).unwrap();
    let orphan = format!("materials/originals/{}.orphan-xyz", sha);
    write(root, &orphan, "外部格式原件");
    // 同扩展名的本机原件（{sha}.{kind} 落名）同样受保护——只认 .orphan-
    // 会把本机原件当成无引用孤儿清掉
    let local_sha = "c".repeat(64);
    store.conn.execute("INSERT INTO materials (title, kind, size, sha256, status, progress, parse_mode, text_length, source_meta, created_at, updated_at) VALUES ('本机原件', 'abc', 4, ?1, 'metadata_only', 0, '', 0, '', ?2, ?2)", params![local_sha, timestamp]).unwrap();
    let local = format!("materials/originals/{}.abc", local_sha);
    write(root, &local, "本机外部格式原件");
    let report = ipc(&app, "get_maintenance_report", json!({})).unwrap();
    let missing = report["orphans"]["missingOriginals"]
        .as_array()
        .unwrap()
        .clone();
    for expected in [&orphan, &local] {
        assert!(
            !missing
                .iter()
                .any(|item| item.as_str() == Some(expected.as_str())),
            "白名单外扩展名的原件不得被误报缺失原件：{missing:?}"
        );
    }
    let originals = report["orphans"]["originals"].as_array().unwrap().clone();
    for expected in [&orphan, &local] {
        assert!(
            !originals
                .iter()
                .any(|item| item["path"].as_str() == Some(expected.as_str())),
            "白名单外扩展名的原件不得被列为可清理孤儿：{originals:?}"
        );
    }
    let cleanup = ipc(&app, "cleanup_orphan_files", json!({})).unwrap();
    assert_eq!(cleanup["failures"], json!([]));
    assert!(
        root.join(&orphan).is_file(),
        "导入的 .orphan- 原件不得被运维清理删除"
    );
    assert!(
        root.join(&local).is_file(),
        "本机的白名单外原件不得被运维清理删除"
    );
}

#[test]
fn scan_skips_vanished_entries_instead_of_failing_the_report() {
    // P-023：扫描期间的并发删除（删 Agent 会话目录 remove_dir_all、sync
    // 自剪枝）不得让整份体检失败——枚举 io 错误按「跳过该项 + 记入
    // issues」处理，体检页仍要拿到数据库健康与其余孤儿清单
    let mut issues = Vec::new();
    let mut files = Vec::new();
    walk(
        Path::new("F:/deeptutor-not-existed/agent-workspaces"),
        0,
        &mut files,
        &mut issues,
    )
    .unwrap();
    assert!(files.is_empty(), "已消失的目录不得产出文件项");
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].code, "scan_skipped");
    let (app, learning) = setup();
    let root = learning.database_path().parent().unwrap();
    write(root, "materials/originals/gone.txt", "临时");
    let gone = root.join("materials/originals/gone.txt");
    std::fs::remove_file(&gone).unwrap();
    assert!(
        file_item(root, &gone).unwrap().is_none(),
        "枚举后被删除的文件必须跳过而不是报错"
    );
    let report = ipc(&app, "get_maintenance_report", json!({})).unwrap();
    assert_eq!(report["database"]["integrity"], "ok");
}

#[test]
fn cleanup_counts_orphans_vanished_after_scan_as_processed_not_failures() {
    // P-081 返工：扫描完成→删除前被外部移除的孤儿按「已处理」入账，不进
    // failures——删除会因目标不存在而报错，误报成清理失败，用户看到的是
    // 「清理失败」而文件早已不在（导入 rename、sync 自剪枝、用户手动删）。
    // 该窗口无法用线程竞态稳定复现，按 31#3 的同款做法注入删除钩子。
    *GRACE_OVERRIDE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = Some(std::time::Duration::ZERO);
    let (app, learning) = setup();
    let root = learning.database_path().parent().unwrap();
    write(root, "materials/originals/vanished.txt", "orphan");
    write(root, "agent-workspaces/999/scratch/vanished.json", "{}");
    // 扫描把两个文件都列为孤儿；钩子在删除循环开始前把它们删掉
    *VANISH_BEFORE_DELETE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = Some(Box::new(|path: &Path| {
        // 钩子是全局静态——只删本用例的两个文件，并行跑其他用例时不得误删
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        if name.starts_with("vanished.") {
            let _ = std::fs::remove_file(path);
        }
    }));
    let cleanup = ipc(&app, "cleanup_orphan_files", json!({})).unwrap();
    *VANISH_BEFORE_DELETE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = None;
    assert_eq!(
        cleanup["failures"],
        json!([]),
        "扫描后消失的孤儿不得记为清理失败：{cleanup}"
    );
    assert_eq!(
        cleanup["deletedFiles"],
        json!(0),
        "本轮未删除的文件不得计入删除数：{cleanup}"
    );
    assert_eq!(cleanup["remaining"], json!(0), "{cleanup}");
    assert!(!root.join("materials/originals/vanished.txt").exists());
    assert!(!root
        .join("agent-workspaces/999/scratch/vanished.json")
        .exists());
}

#[test]
fn concurrent_maintenance_call_is_rejected_instead_of_queueing() {
    // P-147：OPERATION 互斥原先用 lock()——第二个请求在后台线程上静默排队，
    // 等第一个任务（停机最坏约 140s + 全目录 walk 或整库重写）结束后照常
    // 执行并再停机一轮；等待期间界面没有任何提示，等待与卡死无法区分。
    // 改为 try_lock 后占用期间的重入立即返回类型化错误
    let (app, _learning) = setup();
    let _held = commands::operation_guard().unwrap();
    let cleanup = ipc(&app, "cleanup_orphan_files", json!({})).unwrap_err();
    assert_eq!(cleanup["code"], "maintenance_busy");
    let vacuum = ipc(&app, "vacuum_database", json!({})).unwrap_err();
    assert_eq!(vacuum["code"], "maintenance_busy");
}
