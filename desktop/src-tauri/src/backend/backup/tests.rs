use super::*;
use crate::backend::BackendState;
use rusqlite::params;
use serde_json::{json, Value};
use sha2::Digest;
use std::sync::Mutex;
use tauri::{
    ipc::{CallbackFn, InvokeBody},
    webview::InvokeRequest,
    Manager,
};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

fn setup(learning: &LearningState) -> tauri::App<tauri::test::MockRuntime> {
    let path = learning.database_path();
    let providers = learning.provider_state();
    let app = tauri::test::mock_builder()
        .manage(BackendState {
            store: Mutex::new(learning.store().unwrap()),
            materials: learning.material_state(),
            providers: providers.shared(),
            learning: learning.shared(),
            agent: crate::backend::agent::AgentState::new(path, &providers, learning),
            practice: crate::backend::practice::PracticeState::new(path, &providers, learning),
            review: crate::backend::review::ReviewState::new(path, learning),
            knowledge: crate::backend::knowledge::KnowledgeState::new(
                path,
                &providers,
                &learning.material_state(),
            ),
            community: crate::backend::community::CommunityState::new(path),
            plugins: crate::backend::plugins::PluginState::new(path).unwrap(),
            sharing: crate::backend::sharing::SharingState::new(learning),
        })
        .invoke_handler(tauri::generate_handler![
            commands::export_full_backup,
            commands::preview_full_backup,
            commands::import_full_backup
        ])
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    app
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

fn plan_result(material_id: i64) -> Value {
    let check = || json!({"status": "pass", "details": "备份结构校验"});
    json!({
        "goal": "备份中的真实方案", "level": "基础", "deadline": "2099-12-31", "milestone": null, "milestoneDate": null,
        "graph": {"nodes": [{"id": "node-1", "title": "真实节点", "summary": "节点摘要", "difficulty": 1, "required": true, "estimatedMinutes": 20, "citations": [{"materialId": material_id, "quote": "备份原文"}]}], "edges": []},
        "stages": [{"id": "stage-1", "title": "阶段", "nodeIds": ["node-1"], "difficulty": 1, "minutes": 20, "startDate": "2099-01-01", "endDate": "2099-01-01"}],
        "schedule": {"startDate": "2099-01-01", "endDate": "2099-01-01", "totalMinutes": 20, "days": 1, "withinDeadline": true, "milestoneDate": null, "withinMilestone": null, "entries": [{"date": "2099-01-01", "stageId": "stage-1", "nodeIds": ["node-1"], "minutes": 20}]},
        "resources": {"items": [{"materialId": material_id, "title": "原始资料", "sha256": "abc", "kind": "txt", "verified": true}], "externalSearch": {"status": "disabled", "reason": "本地", "queries": []}},
        "validation": {"dependencyClosure": check(), "difficultyStep": check(), "cognitiveLoad": check(), "milestoneFeasibility": check(), "gapAnalysis": check(), "passed": true, "fixes": []}, "warnings": []
    })
}

fn seed_source(
    app: &tauri::App<tauri::test::MockRuntime>,
    state: &LearningState,
) -> (String, String) {
    let store = state.store().unwrap();
    store.bootstrap().unwrap();
    store.replace_collection("preferences", 0, &json!({"proactive": true, "hintsOnly": true, "notifications": true, "weeklyReport": true, "highContrast": false, "reducedMotion": false, "largeText": false, "theme": "dark"})).unwrap();
    store
        .put_draft(
            "deep-tutor-draft-new",
            &json!({"title": "源草稿", "content": "保留源草稿", "tag": "复盘", "savedAt": 1}),
            None,
        )
        .unwrap();
    store.replace_collection("tasks", 0, &json!([{"id": 1, "title": "源任务", "subject": "数学", "duration": 20, "done": false, "kind": "学习"}])).unwrap();
    store.replace_collection("notes", 0, &json!([
        {"id": 1, "title": "源笔记", "excerpt": "摘要", "tag": "复盘", "updated": "now", "content": "真实笔记内容"},
        {"id": 2, "title": "第二条源笔记", "excerpt": "连续标识", "tag": "复盘", "updated": "now", "content": "不得与第一条冲突"}
    ])).unwrap();
    store.replace_collection("projects", 0, &json!([{"id": 1, "title": "源项目", "description": "真实项目", "due": "2099-01-01", "progress": 20, "tag": "项目", "milestones": []}])).unwrap();
    let timestamp = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
    store.conn.execute("INSERT INTO provider_profiles (name, preset, kind, protocol, base_url, default_model, models_json, enabled, created_at, updated_at) VALUES ('源模型', 'custom', '本地模型', 'OpenAI Chat', 'http://127.0.0.1:1', 'test-model', '[\"test-model\"]', 1, ?1, ?1)", params![timestamp]).unwrap();
    let material = crate::backend::materials::import_text(
        app.handle(),
        &state.material_state(),
        "原始资料.txt".into(),
        "备份原文：概率与贝叶斯".into(),
    )
    .unwrap()
    .material;
    let result = plan_result(material.id);
    let artifacts = json!({"step0": {"snapshot": [{"id": material.id, "title": "原始资料", "sha256": material.sha256.clone(), "text": "备份原文：概率与贝叶斯", "warning": null}]}});
    store.conn.execute("INSERT INTO learning_plans (status, provider_id, input_json, artifacts_json, result_json, created_at, updated_at) VALUES ('done', 'p1', ?1, ?4, ?2, ?3, ?3)", params![json!({"goal": "备份中的真实方案", "level": "基础", "dailyMinutes": 45, "deadline": "2099-12-31", "materialIds": [material.id], "providerId": "p1", "milestone": null, "milestoneDate": null}).to_string(), result.to_string(), timestamp, artifacts.to_string()]).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO learning_plan_materials (plan_id, material_id) VALUES (1, ?1)",
            params![material.id],
        )
        .unwrap();
    store.conn.execute("INSERT INTO learning_plan_adoptions (plan_id, project_id, created_at) VALUES (1, 1, ?1)", params![timestamp]).unwrap();
    store.conn.execute("INSERT INTO learning_annotations (plan_id, stage_id, note_id, created_at) VALUES (1, 'stage-1', 1, ?1)", params![timestamp]).unwrap();
    // 34#7：请求行携带会话外键 agent_session_id=1——导入时必须按表间依赖
    // 重映射到目标库会话 id，不得残留源库字面值
    store.conn.execute("INSERT INTO provider_requests (request_id, provider_id, model, status, output, attempts, agent_session_id, created_at, updated_at) VALUES ('request-1', 1, 'test-model', 'done', '已保存的真实模型输出', 1, 1, ?1, ?1)", params![timestamp]).unwrap();
    store.conn.execute("INSERT INTO learning_plan_steps (plan_id, step_index, status, request_id, created_at, updated_at) VALUES (1, 0, 'done', 'request-1', ?1, ?1)", params![timestamp]).unwrap();
    let share = crate::backend::sharing::create(
        app.handle(),
        &crate::backend::sharing::SharingState::new(state),
        "plan-1",
        None,
    )
    .unwrap();
    crate::backend::plugins::install(app.handle(), &crate::backend::plugins::PluginState::new(state.database_path()).unwrap(), json!({"id": "test.events", "name": "备份事件插件", "version": "1.0.0", "description": "声明式记录", "kind": "events", "subscriptions": ["backup.*"]}).to_string()).unwrap();
    store.conn.execute("INSERT INTO agent_sessions (title, plan_id, provider_id, created_at, updated_at) VALUES ('真实会话', 'plan-1', 'p1', ?1, ?1)", params![timestamp]).unwrap();
    let content = json!({"title": "真实产物", "overview": "产物概述", "sections": [{"heading": "正文", "content": "产物正文"}], "examples": [], "checkpoints": [{"question": "检查", "answer": "答案"}], "citations": [{"materialId": material.id, "quote": "备份原文"}]});
    let bytes = serde_json::to_vec_pretty(&content).unwrap();
    let hash = format!("{:x}", sha2::Sha256::digest(&bytes));
    let path = state
        .database_path()
        .parent()
        .unwrap()
        .join("agent-workspaces/1/scratch/real.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, &bytes).unwrap();
    store.conn.execute("INSERT INTO agent_artifacts (session_id, path, plan_id, stage_id, unit_index, content_json, sha256, status, created_at, expires_at) VALUES (1, 'real.json', 'plan-1', 'stage-1', 0, ?1, ?2, 'committed', ?3, '2099-01-01T00:00:00Z')", params![content.to_string(), hash, timestamp]).unwrap();
    store.conn.execute("INSERT INTO provider_requests (request_id, provider_id, model, status, output, attempts, created_at, updated_at) VALUES ('request-2', 1, 'test-model', 'done', ?1, 1, ?2, ?2)", params![json!({"citations": [{"materialId": material.id, "quote": "备份原文"}]}).to_string(), timestamp]).unwrap();
    store.conn.execute("INSERT INTO provider_meta (key, value) VALUES ('routing_settings', ?1)", params![json!({"mode": "routing", "routes": {"plan": {"providerId": "p1", "model": "test-model"}}, "aggregateProviderIds": ["p1"], "aggregateDefault": "p1", "failover": ["p1"], "circuit": {"failures": 3, "cooldown": 30, "timeout": 30, "retries": 1}}).to_string()]).unwrap();
    crate::backend::store::Store::event(
        &store.conn,
        "agent.artifact_committed",
        json!({"sessionId": 1, "artifactId": 1, "planId": "plan-1"}),
    )
    .unwrap();
    (share.token, material.sha256)
}

fn seed_target(app: &tauri::App<tauri::test::MockRuntime>, state: &LearningState) {
    let store = state.store().unwrap();
    store.bootstrap().unwrap();
    store
        .put_draft(
            "deep-tutor-draft-new",
            &json!({"title": "目标草稿", "content": "保留目标草稿", "tag": "复盘", "savedAt": 1}),
            None,
        )
        .unwrap();
    store.replace_collection("notes", 0, &json!([{"id": 1, "title": "目标已有笔记", "excerpt": "保留", "tag": "复盘", "updated": "now", "content": "不得覆盖"}])).unwrap();
    let timestamp = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
    store.conn.execute("INSERT INTO provider_profiles (name, preset, kind, protocol, base_url, default_model, models_json, enabled, created_at, updated_at) VALUES ('目标模型', 'custom', '本地模型', 'OpenAI Chat', 'http://127.0.0.1:2', 'target-model', '[\"target-model\"]', 1, ?1, ?1)", params![timestamp]).unwrap();
    store.conn.execute("INSERT INTO provider_requests (request_id, provider_id, model, status, output, attempts, created_at, updated_at) VALUES ('request-1', 1, 'target-model', 'done', '目标已有输出', 1, ?1, ?1)", params![timestamp]).unwrap();
    store.replace_collection("projects", 0, &json!([{"id": 1, "title": "目标项目", "description": "保留目标项目", "due": "2099-01-01", "progress": 10, "tag": "项目", "milestones": []}])).unwrap();
    crate::backend::materials::import_text(
        app.handle(),
        &state.material_state(),
        "目标资料.txt".into(),
        "目标库的不同原件".into(),
    )
    .unwrap();
    let input = json!({"goal": "目标方案", "level": "基础", "dailyMinutes": 30, "deadline": "2099-12-31", "materialIds": [1], "providerId": "p1", "milestone": null, "milestoneDate": null});
    store.conn.execute("INSERT INTO learning_plans (status, provider_id, input_json, result_json, created_at, updated_at) VALUES ('done', 'p1', ?1, ?2, ?3, ?3)", params![input.to_string(), plan_result(1).to_string(), timestamp]).unwrap();
    store.conn.execute("INSERT INTO agent_sessions (title, plan_id, provider_id, created_at, updated_at) VALUES ('目标会话', 'plan-1', 'p1', ?1, ?1)", params![timestamp]).unwrap();
    crate::backend::plugins::install(app.handle(), &crate::backend::plugins::PluginState::new(state.database_path()).unwrap(), json!({"id": "test.events", "name": "目标插件", "version": "1.0.0", "description": "保留目标插件", "kind": "events", "subscriptions": []}).to_string()).unwrap();
}

#[test]
fn full_backup_round_trip_remaps_ids_and_restores_real_files_without_secrets() {
    let _lock = crate::backend::sync::tests::TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let source = LearningState::for_tests().unwrap();
    let source_app = setup(&source);
    let (token, material_hash) = seed_source(&source_app, &source);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("full.dtbackup");
    let exported = ipc(
        &source_app,
        "export_full_backup",
        json!({"destination": path.to_string_lossy()}),
    )
    .unwrap();
    assert_eq!(exported["files"], 3);
    let archive_bytes = std::fs::read(&path).unwrap();
    assert!(!archive_bytes
        .windows(token.len())
        .any(|window| window == token.as_bytes()));
    let target = LearningState::for_tests().unwrap();
    let target_app = setup(&target);
    seed_target(&target_app, &target);
    let preview = ipc(
        &target_app,
        "preview_full_backup",
        json!({"path": path.to_string_lossy()}),
    )
    .unwrap();
    assert_eq!(preview["format"], "deep-tutor-backup");
    assert_eq!(preview["version"], 3);
    assert_eq!(preview["tableCounts"]["learning_plans"], 1);
    assert_eq!(preview["files"], 3);
    // 26#4：成功路径预演不落盘的直接断言——预演后目标笔记数必须保持
    // 导入前的 1 条（此前仅失败路径有该性质断言，成功路径靠实现自证）
    let before_import: usize = target
        .store()
        .unwrap()
        .collection("notes")
        .unwrap()
        .value
        .as_array()
        .map(Vec::len)
        .unwrap_or(0);
    assert_eq!(before_import, 1, "预演不得写入任何记录");
    let state = ipc(
        &target_app,
        "import_full_backup",
        json!({"path": path.to_string_lossy()}),
    )
    .unwrap();
    let notes = state["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 3, "{state}");
    assert!(notes
        .iter()
        .any(|note| note["title"] == "目标已有笔记" && note["content"] == "不得覆盖"));
    assert!(notes
        .iter()
        .any(|note| note["id"] == 2 && note["title"] == "源笔记"));
    assert!(notes
        .iter()
        .any(|note| note["id"] == 3 && note["title"] == "第二条源笔记"));
    assert_eq!(state["tasks"].as_array().unwrap().len(), 1);
    // 99#1：资料镜像（kv resources）必须包含导入的资料——原先镜像在
    // materials 行插入前重建，导入完成后资料库页缺条目直到任意资料操作
    // 触发全量重建才自愈
    let resources = state["resources"].as_array().unwrap();
    assert!(
        resources
            .iter()
            .any(|item| item["id"] == 2 && item["title"] == "原始资料.txt"),
        "资料镜像缺少导入的资料：{state}"
    );
    let plans = crate::backend::learning::list(&target).unwrap();
    let imported = plans.iter().find(|plan| plan.id != "plan-1").unwrap();
    assert_eq!(imported.material_ids, [2]);
    assert_eq!(imported.provider_id, "p2");
    assert_eq!(
        imported.result.as_ref().unwrap().resources["items"][0]["materialId"],
        2
    );
    assert_eq!(imported.adopted_project_id, Some(2));
    assert_eq!(imported.artifacts["step0"]["snapshot"][0]["id"], 2);
    assert!(
        crate::backend::providers::get_chat(&target.provider_state(), "request-2")
            .unwrap()
            .output
            .contains("\"materialId\":2")
    );
    let routing = target
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT value FROM provider_meta WHERE key = 'routing_settings'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap();
    assert!(routing.contains("\"p2\"") && !routing.contains("\"p1\""));
    let events = target.store().unwrap().events_since(0).unwrap();
    assert!(events
        .events
        .iter()
        .any(|event| event.kind == "agent.artifact_committed"
            && event.payload["sessionId"] == 2
            && event.payload["planId"] == "plan-2"));
    assert_eq!(imported.steps[0].request_id.as_deref(), Some("imported-1"));
    assert_eq!(
        crate::backend::providers::get_chat(&target.provider_state(), "imported-1")
            .unwrap()
            .output,
        "已保存的真实模型输出"
    );
    // 34#7：agent_session_id 按表间依赖重映射——源会话 1 → 目标会话 2；
    // 恒为源库字面值 1 会把预算挂到目标库无关会话上
    let remapped_session: i64 = target
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT agent_session_id FROM provider_requests WHERE request_id = 'imported-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(remapped_session, 2);
    let original = target
        .database_path()
        .parent()
        .unwrap()
        .join("materials/originals")
        .join(format!("{material_hash}.txt"));
    assert_eq!(
        std::fs::read_to_string(original).unwrap(),
        "备份原文：概率与贝叶斯"
    );
    let artifact = target
        .database_path()
        .parent()
        .unwrap()
        .join("agent-workspaces/2/scratch/real.json");
    assert!(std::fs::read_to_string(artifact)
        .unwrap()
        .contains("真实产物"));
    let plugins = crate::backend::plugins::list(
        &crate::backend::plugins::PluginState::new(target.database_path()).unwrap(),
    )
    .unwrap();
    assert_eq!(plugins.len(), 2);
    assert_eq!(
        crate::backend::sharing::read_token(
            &crate::backend::sharing::SharingState::new(&target),
            &token
        )
        .unwrap()
        .plan
        .goal,
        "备份中的真实方案"
    );
    assert_eq!(state["preferences"]["theme"], "light");
    assert_eq!(
        target
            .store()
            .unwrap()
            .draft("deep-tutor-draft-1")
            .unwrap()
            .value["content"],
        "保留源草稿"
    );
    assert_eq!(
        target
            .store()
            .unwrap()
            .draft("deep-tutor-draft-new")
            .unwrap()
            .value["content"],
        "保留目标草稿"
    );
    let agent = crate::backend::agent::get(
        &crate::backend::agent::AgentState::new(
            target.database_path(),
            &target.provider_state(),
            &target,
        ),
        "agent-2",
    )
    .unwrap();
    assert_eq!(agent.artifacts[0].content["title"], "真实产物");
    assert!(ipc(
        &target_app,
        "import_full_backup",
        json!({"path": path.to_string_lossy()})
    )
    .is_ok());
    let material_count = target
        .store()
        .unwrap()
        .conn
        .query_row("SELECT COUNT(*) FROM materials", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap();
    assert_eq!(material_count, 2);
}

#[test]
fn missing_plugin_manifest_does_not_block_backup_preview_and_import() {
    // P-004：导出时缺失的插件清单不随档携带（杀毒隔离/同步盘部分同步）——
    // 原先整单 invalid_backup_reference 使唯一一份「导出成功」的备份既不能
    // 预演也不能导入，用户只看到「插件记录缺少声明式清单」
    let _lock = crate::backend::sync::tests::TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let source = LearningState::for_tests().unwrap();
    let source_app = setup(&source);
    seed_source(&source_app, &source);
    let manifest = source
        .workspace_path()
        .parent()
        .unwrap()
        .join("plugins/test.events/manifest.json");
    assert!(manifest.exists(), "插件清单应已落盘");
    std::fs::remove_file(&manifest).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("missing-plugin.dtbackup");
    let exported = ipc(
        &source_app,
        "export_full_backup",
        json!({"destination": path.to_string_lossy()}),
    )
    .unwrap();
    assert!(
        exported["missingFiles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|file| file
                .as_str()
                .unwrap_or_default()
                .contains("plugins/test.events/manifest.json")),
        "导出回执必须报告缺失文件：{exported}"
    );
    let target = LearningState::for_tests().unwrap();
    let target_app = setup(&target);
    seed_target(&target_app, &target);
    // 预演不得被整单拒绝，且必须给出缺件警告
    let preview = ipc(
        &target_app,
        "preview_full_backup",
        json!({"path": path.to_string_lossy()}),
    )
    .unwrap();
    assert!(
        preview["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning
                .as_str()
                .unwrap_or_default()
                .contains("清单文件未随备份携带")),
        "预演必须报告缺件：{preview}"
    );
    // 导入必须成功，其余数据照常恢复
    let state = ipc(
        &target_app,
        "import_full_backup",
        json!({"path": path.to_string_lossy()}),
    )
    .unwrap();
    assert!(
        state["backupImportWarnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning
                .as_str()
                .unwrap_or_default()
                .contains("清单文件未随备份携带")),
        "导入必须报告缺件：{state}"
    );
    let plugins: Vec<String> = target
        .store()
        .unwrap()
        .conn
        .prepare("SELECT name FROM plugins ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        plugins,
        vec!["目标插件".to_string()],
        "缺清单的插件记录必须跳过"
    );
    assert!(
        state["notes"].as_array().unwrap().len() >= 3,
        "其余数据照常恢复"
    );
}

#[test]
fn corrupt_or_incomplete_backups_are_rejected_without_partial_writes() {
    let _lock = crate::backend::sync::tests::TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let source = LearningState::for_tests().unwrap();
    let source_app = setup(&source);
    seed_source(&source_app, &source);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("source.dtbackup");
    ipc(
        &source_app,
        "export_full_backup",
        json!({"destination": path.to_string_lossy()}),
    )
    .unwrap();
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    let manifest: Value = serde_json::from_str(
        &std::io::read_to_string(archive.by_name("manifest.json").unwrap()).unwrap(),
    )
    .unwrap();
    let mut files = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        if entry.name() == "manifest.json" {
            continue;
        }
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut entry, &mut bytes).unwrap();
        files.push((entry.name().to_string(), bytes));
    }
    let file = manifest["files"][0]["path"].as_str().unwrap().to_string();
    let corrupted = directory.path().join("corrupt.dtbackup");
    let mut writer = zip::ZipWriter::new(std::fs::File::create(&corrupted).unwrap());
    writer
        .start_file("manifest.json", zip::write::SimpleFileOptions::default())
        .unwrap();
    std::io::Write::write_all(&mut writer, manifest.to_string().as_bytes()).unwrap();
    for (name, content) in files {
        writer
            .start_file(&name, zip::write::SimpleFileOptions::default())
            .unwrap();
        let content = if name == format!("files/{file}") {
            b"corrupted original".as_slice()
        } else {
            content.as_slice()
        };
        std::io::Write::write_all(&mut writer, content).unwrap();
    }
    writer.finish().unwrap();
    let target = LearningState::for_tests().unwrap();
    let target_app = setup(&target);
    assert_eq!(
        ipc(
            &target_app,
            "preview_full_backup",
            json!({"path": corrupted.to_string_lossy()})
        )
        .unwrap_err()["code"],
        "backup_checksum_mismatch"
    );
    assert_eq!(
        ipc(
            &target_app,
            "import_full_backup",
            json!({"path": corrupted.to_string_lossy()})
        )
        .unwrap_err()["code"],
        "backup_checksum_mismatch"
    );
    assert!(target.store().unwrap().app_state().unwrap()["notes"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn unsafe_archive_paths_are_rejected_before_any_file_write() {
    let _lock = crate::backend::sync::tests::TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let source = LearningState::for_tests().unwrap();
    let source_app = setup(&source);
    seed_source(&source_app, &source);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("source.dtbackup");
    ipc(
        &source_app,
        "export_full_backup",
        json!({"destination": path.to_string_lossy()}),
    )
    .unwrap();
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    let mut manifest: Value = serde_json::from_str(
        &std::io::read_to_string(archive.by_name("manifest.json").unwrap()).unwrap(),
    )
    .unwrap();
    manifest["files"][0]["path"] = json!("../outside.txt");
    let mut entries = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        if entry.name() == "manifest.json" {
            continue;
        }
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut entry, &mut bytes).unwrap();
        entries.push((entry.name().to_string(), bytes));
    }
    let unsafe_path = directory.path().join("unsafe.dtbackup");
    let mut writer = zip::ZipWriter::new(std::fs::File::create(&unsafe_path).unwrap());
    writer
        .start_file("manifest.json", zip::write::SimpleFileOptions::default())
        .unwrap();
    std::io::Write::write_all(&mut writer, manifest.to_string().as_bytes()).unwrap();
    for (name, bytes) in entries {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut writer, &bytes).unwrap();
    }
    writer.finish().unwrap();
    let target = LearningState::for_tests().unwrap();
    let target_app = setup(&target);
    assert_eq!(
        ipc(
            &target_app,
            "preview_full_backup",
            json!({"path": unsafe_path.to_string_lossy()})
        )
        .unwrap_err()["code"],
        "invalid_backup_path"
    );
    assert_eq!(
        ipc(
            &target_app,
            "import_full_backup",
            json!({"path": unsafe_path.to_string_lossy()})
        )
        .unwrap_err()["code"],
        "invalid_backup_path"
    );
    assert!(target.store().unwrap().app_state().unwrap()["notes"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn broken_provider_reference_rolls_back_database_and_staged_originals() {
    let _lock = crate::backend::sync::tests::TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let source = LearningState::for_tests().unwrap();
    let source_app = setup(&source);
    seed_source(&source_app, &source);
    source
        .store()
        .unwrap()
        .conn
        .execute(
            "UPDATE learning_plans SET provider_id = 'p999' WHERE id = 1",
            [],
        )
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("broken.dtbackup");
    ipc(
        &source_app,
        "export_full_backup",
        json!({"destination": path.to_string_lossy()}),
    )
    .unwrap();
    let target = LearningState::for_tests().unwrap();
    let target_app = setup(&target);
    assert_eq!(
        ipc(
            &target_app,
            "import_full_backup",
            json!({"path": path.to_string_lossy()})
        )
        .unwrap_err()["code"],
        "invalid_backup_reference"
    );
    assert!(target.store().unwrap().app_state().unwrap()["notes"]
        .as_array()
        .unwrap()
        .is_empty());
    let originals = target
        .database_path()
        .parent()
        .unwrap()
        .join("materials/originals");
    assert!(!originals.exists() || std::fs::read_dir(originals).unwrap().count() == 0);
}

#[test]
fn append_import_rewrites_pk_fk_child_tables_with_parent() {
    // 23#4：material_text 主键=外键——追加导入时主键必须随父资料映射重写，
    // 不能按子表自身 MAX+1 重映射（会撞外键或静默挂到错误资料）
    let _lock = crate::backend::sync::tests::TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let source = LearningState::for_tests().unwrap();
    let source_app = setup(&source);
    let (_, material_hash) = seed_source(&source_app, &source);
    // 直接为源资料落一行解析文本（import_text 只 staged，正常路径由解析写入）
    {
        let store = source.store().unwrap();
        let material_id: i64 = store
            .conn
            .query_row("SELECT id FROM materials ORDER BY id LIMIT 1", [], |row| {
                row.get(0)
            })
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO material_text (material_id, content, mode, updated_at) VALUES (?1, '源解析文本', 'standard', '2026-01-01T00:00:00Z')",
                params![material_id],
            )
            .unwrap();
    }
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("append.dtbackup");
    ipc(
        &source_app,
        "export_full_backup",
        json!({"destination": path.to_string_lossy()}),
    )
    .unwrap();
    // 目标库已有 id=1 的不同资料：源资料 id 必须重映射，material_text 随行
    let target = LearningState::for_tests().unwrap();
    let target_app = setup(&target);
    seed_target(&target_app, &target);
    let state = ipc(
        &target_app,
        "import_full_backup",
        json!({"path": path.to_string_lossy()}),
    )
    .unwrap();
    let _ = &state;
    let store = target.store().unwrap();
    let imported_material: i64 = store
        .conn
        .query_row(
            "SELECT id FROM materials WHERE sha256 = ?1",
            params![material_hash],
            |row| row.get(0),
        )
        .unwrap();
    assert_ne!(imported_material, 1, "同哈希资料未复用时源资料应获新 id");
    let text: String = store
        .conn
        .query_row(
            "SELECT content FROM material_text WHERE material_id = ?1",
            params![imported_material],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(text, "源解析文本", "material_text 主键应随父资料映射重写");
    // 孤儿检查：material_text 的每一行都必须能 JOIN 到 materials
    let orphans: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM material_text t LEFT JOIN materials m ON m.id = t.material_id WHERE m.id IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(orphans, 0, "material_text 不得出现孤儿行");
    let total: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM materials", [], |row| row.get(0))
        .unwrap();
    assert_eq!(total, 2, "追加导入后目标库应有 2 条资料（原有 1 + 追加 1）");
}

#[test]
fn repeat_import_with_quota_rows_skips_by_composite_key() {
    // 23#5：security_quotas 复合主键 (user_id, resource)——同一份备份重复
    // 导入必须按原键跳过，不再撞 UNIQUE 整单回滚
    let _lock = crate::backend::sync::tests::TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let source = LearningState::for_tests().unwrap();
    let source_app = setup(&source);
    seed_source(&source_app, &source);
    // 模拟登录态快照：源库带 local_users + security_quotas 行（生产导出时
    // 由 archive 注入当前用户配额）
    {
        let store = source.store().unwrap();
        let timestamp = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO local_users (id, display_name, role, active, created_at, updated_at) VALUES (1, '源用户', '管理员', 1, ?1, ?1)",
                params![timestamp],
            )
            .unwrap();
        for resource in ["notes", "materials"] {
            store
                .conn
                .execute(
                    "INSERT INTO security_quotas (user_id, resource, item_limit) VALUES (1, ?1, 500)",
                    params![resource],
                )
                .unwrap();
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("quota.dtbackup");
    ipc(
        &source_app,
        "export_full_backup",
        json!({"destination": path.to_string_lossy()}),
    )
    .unwrap();
    let target = LearningState::for_tests().unwrap();
    let target_app = setup(&target);
    seed_target(&target_app, &target);
    let first = ipc(
        &target_app,
        "import_full_backup",
        json!({"path": path.to_string_lossy()}),
    );
    assert!(first.is_ok(), "首次导入应成功：{first:?}");
    let second = ipc(
        &target_app,
        "import_full_backup",
        json!({"path": path.to_string_lossy()}),
    );
    assert!(second.is_ok(), "重复导入必须按原键跳过配额行：{second:?}");
    let store = target.store().unwrap();
    let quotas: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM security_quotas", [], |row| row.get(0))
        .unwrap();
    assert_eq!(quotas, 2, "重复导入不得新增配额行");
    // 124#2：账号行同口径——重复导入按 display_name+role 复用已有行，
    // 不再 MAX+1 复制出同名自己
    let users: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM local_users", [], |row| row.get(0))
        .unwrap();
    assert_eq!(users, 1, "重复导入不得复制账号行");
    // 31#43：provider_requests 重复导入幂等——同备份二次导入按内容签名找回
    // 首次导入的 imported-N 行并跳过，不再复制出重复请求行
    let requests_after_first: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM provider_requests", [], |row| {
            row.get(0)
        })
        .unwrap();
    let third = ipc(
        &target_app,
        "import_full_backup",
        json!({"path": path.to_string_lossy()}),
    );
    assert!(third.is_ok(), "三次导入仍应成功：{third:?}");
    let requests_after_third: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM provider_requests", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(
        requests_after_third, requests_after_first,
        "重复导入不得复制请求行"
    );
}

// 64#6：导入后 events id 续接与 payload 内嵌 eventId 重映射——导入事件
// id 全部高于导入前最大值（游标不重叠），导入后新事件 AUTOINCREMENT 接续
// 不回退，payload 里引用的源事件 id 改写为目标 id（插件去重/前端游标
// 续接的前提）
#[test]
fn imported_events_continue_ids_and_remap_payload_references() {
    let _lock = crate::backend::sync::tests::TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let source = LearningState::for_tests().unwrap();
    let source_app = setup(&source);
    seed_source(&source_app, &source);
    // 一对带引用的事件：referencing.payload.eventId 指向 referenced
    let source_store = source.store().unwrap();
    let timestamp = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
    source_store.conn.execute("INSERT INTO proactive_jobs (id, kind, plan_id, stage_id, status, created_at, updated_at) VALUES ('practice:1:stage-1', 'practice', 1, 'stage-1', 'done', ?1, ?1)", params![timestamp]).unwrap();
    crate::backend::store::Store::event(
        &source_store.conn,
        "plan.proactive_updated",
        json!({"jobId": "practice:1:stage-1", "status": "done"}),
    )
    .unwrap();
    let referenced = crate::backend::store::Store::event(
        &source_store.conn,
        "plugin.ping",
        json!({"marker": "referenced"}),
    )
    .unwrap();
    let referencing = crate::backend::store::Store::event(
        &source_store.conn,
        "plugin.ping",
        json!({"marker": "referencing", "eventId": referenced.id}),
    )
    .unwrap();
    assert!(referencing.id > referenced.id);
    drop(source_store);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("events.dtbackup");
    ipc(
        &source_app,
        "export_full_backup",
        json!({"destination": path.to_string_lossy()}),
    )
    .unwrap();
    let target = LearningState::for_tests().unwrap();
    let target_app = setup(&target);
    seed_target(&target_app, &target);
    let pre_max: i64 = target
        .store()
        .unwrap()
        .conn
        .query_row("SELECT COALESCE(MAX(id), 0) FROM events", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(pre_max > 0, "目标库导入前须已有事件");
    ipc(
        &target_app,
        "import_full_backup",
        json!({"path": path.to_string_lossy()}),
    )
    .unwrap();
    let imported: i64 = target
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT COUNT(*) FROM events WHERE id > ?1",
            params![pre_max],
            |row| row.get(0),
        )
        .unwrap();
    assert!(imported > 0, "导入必须带入源库事件");
    // payload 内嵌 eventId 已改写为目标库中被引用事件的新 id
    let remapped: (i64, Value) = target
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT id, payload FROM events WHERE kind = 'plugin.ping' AND json_extract(payload, '$.marker') = 'referencing'",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    serde_json::from_str::<Value>(&row.get::<_, String>(1)?)
                        .expect("事件载荷必须是 JSON"),
                ))
            },
        )
        .unwrap();
    let referenced_target: i64 = target
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT id FROM events WHERE kind = 'plugin.ping' AND json_extract(payload, '$.marker') = 'referenced'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(remapped.1["eventId"].as_i64(), Some(referenced_target));
    assert_ne!(
        remapped.1["eventId"].as_i64(),
        Some(referenced.id),
        "不得残留源库字面 id"
    );
    let imported_job: (String, i64) = target
        .store()
        .unwrap()
        .conn
        .query_row("SELECT id, plan_id FROM proactive_jobs", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap();
    assert_eq!(imported_job.1, 2, "提前生成任务须跟随方案外键映射");
    let proactive_payload: Value = target
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT payload FROM events WHERE kind = 'plan.proactive_updated'",
            [],
            |row| {
                Ok(serde_json::from_str(&row.get::<_, String>(0)?)
                    .expect("提前生成事件载荷必须是 JSON"))
            },
        )
        .unwrap();
    assert_eq!(
        proactive_payload["jobId"].as_str(),
        Some(imported_job.0.as_str()),
        "提前生成事件不得误映射为资料任务或丢失 jobId"
    );
    // 导入后新事件 AUTOINCREMENT 接续（前端 lastEventId 游标不回退的前提）
    let max_after: i64 = target
        .store()
        .unwrap()
        .conn
        .query_row("SELECT COALESCE(MAX(id), 0) FROM events", [], |row| {
            row.get(0)
        })
        .unwrap();
    let target_store = target.store().unwrap();
    let fresh = crate::backend::store::Store::event(
        &target_store.conn,
        "plugin.ping",
        json!({"marker": "post-import"}),
    )
    .unwrap();
    assert!(
        fresh.id > max_after,
        "AUTOINCREMENT 必须接续导入后的最大 id"
    );
}

// 102#1：用户内容表的请求列悬挂（vacuum 裁掉 provider_requests 后导出的
// 备份）时置空该列并保留行——原先按父表粒度整行跳过，恢复后的库静默缺
// 方案步骤/讲义单元/问答/练习/项目版本；102#4：预演与导入同口径给出警告
#[test]
fn dangling_request_column_on_user_content_rows_is_nulled_and_kept() {
    let _lock = crate::backend::sync::tests::TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let source = LearningState::for_tests().unwrap();
    let source_app = setup(&source);
    seed_source(&source_app, &source);
    // 模拟常规维护（vacuum「90 天窗口外」）裁掉请求行——用户内容行悬挂
    source
        .store()
        .unwrap()
        .conn
        .execute(
            "DELETE FROM provider_requests WHERE request_id = 'request-1'",
            [],
        )
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("pruned.dtbackup");
    ipc(
        &source_app,
        "export_full_backup",
        json!({"destination": path.to_string_lossy()}),
    )
    .unwrap();
    let target = LearningState::for_tests().unwrap();
    let target_app = setup(&target);
    seed_target(&target_app, &target);
    let preview = ipc(
        &target_app,
        "preview_full_backup",
        json!({"path": path.to_string_lossy()}),
    )
    .unwrap();
    let preview_warnings = preview["warnings"].as_array().cloned().unwrap_or_default();
    assert!(
        preview_warnings
            .iter()
            .any(|warning| warning.as_str().unwrap_or_default().contains("置空保留")),
        "预演应同口径报出降级警告：{preview_warnings:?}"
    );
    let state = ipc(
        &target_app,
        "import_full_backup",
        json!({"path": path.to_string_lossy()}),
    )
    .unwrap();
    let store = target.store().unwrap();
    let (steps, request_id): (i64, Option<String>) = store
        .conn
        .query_row(
            "SELECT COUNT(*), MAX(request_id) FROM learning_plan_steps",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(steps, 1, "悬挂请求列的用户内容行必须保留，不得整行跳过");
    assert!(request_id.is_none(), "悬挂请求列应置空：{request_id:?}");
    let import_warnings = state["backupImportWarnings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        import_warnings
            .iter()
            .any(|warning| warning.as_str().unwrap_or_default().contains("置空保留")),
        "导入回执应包含置空警告：{import_warnings:?}"
    );
    // P-035：置空是不可逆的数据降级，重启不会补跑——不得出现在「重启后
    // 自动重试」那一类里，否则前端会给出与事实相反的提示
    let retry_warnings = state["backupImportRetryWarnings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        !retry_warnings
            .iter()
            .any(|warning| warning.as_str().unwrap_or_default().contains("置空保留")),
        "数据降级不得被归入重启自动重试：{retry_warnings:?}"
    );
}

#[test]
fn image_original_keeps_its_recorded_extension_after_backup_restore() {
    let _lock = crate::backend::sync::tests::TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let source = LearningState::for_tests().unwrap();
    let source_app = setup(&source);
    let directory = tempfile::tempdir().unwrap();
    let input_path = directory.path().join("image.png");
    let bytes = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    std::fs::write(&input_path, bytes).unwrap();
    let imported = crate::backend::materials::import_files(
        source_app.handle(),
        &source.material_state(),
        vec![input_path.to_string_lossy().into_owned()],
    );
    let material = imported[0].material.as_ref().unwrap();
    let backup = directory.path().join("image.dtbackup");
    ipc(
        &source_app,
        "export_full_backup",
        json!({"destination": backup.to_string_lossy()}),
    )
    .unwrap();
    let target = LearningState::for_tests().unwrap();
    let target_app = setup(&target);
    ipc(
        &target_app,
        "import_full_backup",
        json!({"path": backup.to_string_lossy()}),
    )
    .unwrap();
    let restored = target
        .database_path()
        .parent()
        .unwrap()
        .join("materials/originals")
        .join(format!("{}.png", material.sha256));
    assert_eq!(std::fs::read(restored).unwrap(), bytes);
}

/// P-021：导出侧须与读侧同一组上限——清单 1 MiB、归档 20002 条。
/// 导出侧原先无检查，文件条目多的备份「导出成功、预演与导入双双被拒」。
#[test]
fn export_rejects_backups_beyond_manifest_and_entry_limits() {
    let error = super::archive::ensure_export_limits(1024 * 1024 + 1, 0).unwrap_err();
    assert_eq!(error.code, "backup_manifest_too_large");
    assert!(error.message.contains("1 MB"), "{}", error.message);
    let error = super::archive::ensure_export_limits(16, 20_001).unwrap_err();
    assert_eq!(error.code, "backup_too_many_files");
    // 上限之内放行
    assert!(super::archive::ensure_export_limits(1024 * 1024, 20_000).is_ok());
}

/// P-021：上限须在真实导出路径上生效——只测辅助函数不能证明 export
/// 真的调用了检查：超限备份若仍写盘，日后预演与导入照样双双被拒。
#[test]
fn export_fails_before_writing_an_archive_whose_manifest_exceeds_the_limit() {
    let _lock = crate::backend::sync::tests::TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let learning = LearningState::for_tests().unwrap();
    let app = setup(&learning);
    // 清单条目累积：资料行有记录而原件不在盘（缺失条目同样进清单）
    let store = learning.store().unwrap();
    let timestamp = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
    let tx = store.conn.unchecked_transaction().unwrap();
    for index in 1..=13_000i64 {
        tx.execute(
            "INSERT INTO materials (title, kind, size, sha256, status, created_at, updated_at) VALUES ('累积条目', 'txt', 0, ?1, 'ready', ?2, ?2)",
            params![format!("{index:064x}"), timestamp],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    drop(store);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("too-large.dtbackup");
    let error = ipc(
        &app,
        "export_full_backup",
        json!({"destination": path.to_string_lossy()}),
    )
    .unwrap_err();
    assert_eq!(error["code"], "backup_manifest_too_large", "{error}");
    assert!(!path.exists(), "超限导出不得落盘备份文件");
}

#[test]
fn dangling_community_post_project_does_not_block_the_import() {
    // P-094：互评帖的 project_id 悬挂（项目删除后残留）原先使整单导入被拒
    // （invalid_backup_reference）——帖子正文与回复是用户内容，导入时解除
    // 已不存在的项目关联并保留帖子与回复
    let _lock = crate::backend::sync::tests::TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let source = LearningState::for_tests().unwrap();
    let source_app = setup(&source);
    {
        let store = source.store().unwrap();
        let timestamp = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO community_posts (title, body, kind, project_id, project_title, created_at, updated_at) VALUES ('互评帖', '帖子正文', 'peer_review', 99, '已删项目', ?1, ?1)",
                params![timestamp],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO community_replies (post_id, body, created_at) VALUES (1, '真实回复', ?1)",
                params![timestamp],
            )
            .unwrap();
    }
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("dangling.dtbackup");
    ipc(
        &source_app,
        "export_full_backup",
        json!({"destination": path.to_string_lossy()}),
    )
    .unwrap();
    let target = LearningState::for_tests().unwrap();
    let target_app = setup(&target);
    let state = ipc(
        &target_app,
        "import_full_backup",
        json!({"path": path.to_string_lossy()}),
    )
    .unwrap();
    let store = target.store().unwrap();
    let (project_id, project_title): (Option<i64>, Option<String>) = store
        .conn
        .query_row(
            "SELECT project_id, project_title FROM community_posts WHERE title = '互评帖'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(project_id.is_none(), "悬挂的项目引用须在导入时解除");
    assert!(project_title.is_none());
    let replies: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM community_replies", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(replies, 1, "帖子回复是用户内容，不随项目引用解除而丢失");
    let warnings = state["backupImportWarnings"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str())
                .collect::<Vec<_>>()
                .join("；")
        })
        .unwrap_or_default();
    assert!(
        warnings.contains("已解除项目关联"),
        "导入告警须说明项目关联已解除，实际：{warnings}"
    );
}

#[test]
fn imported_quota_limits_land_in_the_root_account_store() {
    // P-097：备份携带的配额上限属账户数据——执行侧（store::ensure_quota_in_tx
    // 走 account_path）与安全面板都读根账户库，导入原先把 security_quotas
    // 行写进工作区库，成了无人读取的死副本，恢复后自定义上限不生效
    let _lock = crate::backend::sync::tests::TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let source = LearningState::for_tests().unwrap();
    let source_app = setup(&source);
    {
        let store = source.store().unwrap();
        let timestamp = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO local_users (id, display_name, role, active, created_at, updated_at) VALUES (1, '源用户', '管理员', 1, ?1, ?1)",
                params![timestamp],
            )
            .unwrap();
        for resource in ["notes", "materials"] {
            store
                .conn
                .execute(
                    "INSERT INTO security_quotas (user_id, resource, item_limit) VALUES (1, ?1, 77)",
                    params![resource],
                )
                .unwrap();
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("quota-account.dtbackup");
    ipc(
        &source_app,
        "export_full_backup",
        json!({"destination": path.to_string_lossy()}),
    )
    .unwrap();
    let target = LearningState::for_tests().unwrap();
    // 目标机的根账户库须有当前账户——生产拓扑下工作区库在 users/<id>/
    // 下，与根账户库分离
    let account = crate::backend::store::Store::root(target.database_path().to_path_buf()).unwrap();
    account
        .conn
        .execute(
            "INSERT INTO local_users (id, display_name, role, active, created_at, updated_at) VALUES (1, '本地管理员', '管理员', 1, 'now', 'now')",
            [],
        )
        .unwrap();
    let target_app = crate::backend::security::with_user(1, || setup(&target));
    crate::backend::security::with_user(1, || {
        ipc(
            &target_app,
            "import_full_backup",
            json!({"path": path.to_string_lossy()}),
        )
    })
    .unwrap();
    // 配额上限落在根账户库的当前账户行——恢复后自定义上限立即生效
    let limit: i64 = account
        .conn
        .query_row(
            "SELECT item_limit FROM security_quotas WHERE user_id = 1 AND resource = 'notes'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(limit, 77, "备份携带的配额上限须写回根账户库");
    // 工作区库不再留死副本
    let workspace = crate::backend::security::with_user(1, || target.store().unwrap());
    let copied: i64 = workspace
        .conn
        .query_row("SELECT COUNT(*) FROM security_quotas", [], |row| row.get(0))
        .unwrap();
    assert_eq!(copied, 0, "工作区库不得再留无人读取的配额副本");
}

#[test]
fn importing_keeps_locally_customized_quota_limits() {
    // P-097 返工：导入不得用备份里的上限静默覆盖本机已自定义的配额上限
    // （旧备份可能放宽上限）——本机已自定义的行保留当前值并告警；仍是出厂
    // 默认值的行才由备份携带的上限替换（那正是恢复用户自定义值的场景）
    let _lock = crate::backend::sync::tests::TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let source = LearningState::for_tests().unwrap();
    let source_app = setup(&source);
    {
        let store = source.store().unwrap();
        let timestamp = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO local_users (id, display_name, role, active, created_at, updated_at) VALUES (1, '源用户', '管理员', 1, ?1, ?1)",
                params![timestamp],
            )
            .unwrap();
        for resource in ["notes", "materials"] {
            store
                .conn
                .execute(
                    "INSERT INTO security_quotas (user_id, resource, item_limit) VALUES (1, ?1, 77)",
                    params![resource],
                )
                .unwrap();
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("quota-keep.dtbackup");
    ipc(
        &source_app,
        "export_full_backup",
        json!({"destination": path.to_string_lossy()}),
    )
    .unwrap();
    let target = LearningState::for_tests().unwrap();
    let account = crate::backend::store::Store::root(target.database_path().to_path_buf()).unwrap();
    account
        .conn
        .execute(
            "INSERT INTO local_users (id, display_name, role, active, created_at, updated_at) VALUES (1, '本地管理员', '管理员', 1, 'now', 'now')",
            [],
        )
        .unwrap();
    // notes=100 是用户自定义（出厂默认 500），materials=200 仍是出厂默认值
    account
        .conn
        .execute(
            "INSERT INTO security_quotas (user_id, resource, item_limit) VALUES (1, 'notes', 100)",
            [],
        )
        .unwrap();
    account
        .conn
        .execute(
            "INSERT INTO security_quotas (user_id, resource, item_limit) VALUES (1, 'materials', 200)",
            [],
        )
        .unwrap();
    let target_app = crate::backend::security::with_user(1, || setup(&target));
    let state = crate::backend::security::with_user(1, || {
        ipc(
            &target_app,
            "import_full_backup",
            json!({"path": path.to_string_lossy()}),
        )
    })
    .unwrap();
    let limit: i64 = account
        .conn
        .query_row(
            "SELECT item_limit FROM security_quotas WHERE user_id = 1 AND resource = 'notes'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(limit, 100, "本机已自定义的配额上限不得被旧备份静默覆盖");
    let restored: i64 = account
        .conn
        .query_row(
            "SELECT item_limit FROM security_quotas WHERE user_id = 1 AND resource = 'materials'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        restored, 77,
        "本机仍是出厂默认值的配额上限须由备份携带的上限替换"
    );
    let warnings = state["backupImportWarnings"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str())
                .collect::<Vec<_>>()
                .join("；")
        })
        .unwrap_or_default();
    assert!(
        warnings.contains("保留当前设置"),
        "导入告警须说明本机已自定义的配额上限被保留，实际：{warnings}"
    );
}

#[test]
fn preview_degrades_when_the_account_store_is_unavailable() {
    // P-097 返工：根账户库不可用时预演不得整单失败——导入路径把同一错误
    // 降级为导入警告（工作区数据已恢复，配额写不回而已），两条路径口径
    // 必须一致，否则用户看到「预览失败」却能正常导入
    let _lock = crate::backend::sync::tests::TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let source = LearningState::for_tests().unwrap();
    let source_app = setup(&source);
    {
        let store = source.store().unwrap();
        let timestamp = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO local_users (id, display_name, role, active, created_at, updated_at) VALUES (1, '源用户', '管理员', 1, ?1, ?1)",
                params![timestamp],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO security_quotas (user_id, resource, item_limit) VALUES (1, 'notes', 77)",
                [],
            )
            .unwrap();
    }
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("quota-preview.dtbackup");
    ipc(
        &source_app,
        "export_full_backup",
        json!({"destination": path.to_string_lossy()}),
    )
    .unwrap();
    let target = LearningState::for_tests().unwrap();
    let store = target.store().unwrap();
    // 账户库文件不存在——account_connection 返回 account_store_unavailable
    let broken = LearningState::new(
        &target
            .database_path()
            .parent()
            .unwrap()
            .join("missing-account.db"),
        &target.provider_state(),
        &target.material_state(),
    );
    let preview = super::preview(&broken, &store, &path).unwrap();
    let warnings = preview.warnings.join("；");
    assert!(
        warnings.contains("配额上限未随备份恢复"),
        "预演须把账户库不可用降级为警告，实际：{warnings}"
    );
}

fn seed_learning_bank_roundtrip(store: &crate::backend::store::Store) {
    store.conn.execute("INSERT INTO provider_profiles(id,name,preset,kind,protocol,base_url,default_model,models_json,enabled,created_at,updated_at) VALUES(1,'测试模型','custom','本地模型','OpenAI Chat','http://127.0.0.1:1','test-model','[\"test-model\"]',1,'now','now')",[]).unwrap();
    for plan in [1, 2] {
        store.conn.execute("INSERT INTO learning_plans(id,status,provider_id,input_json,created_at,updated_at) VALUES(?1,'done','p1','{\"goal\":\"数学\"}','now','now')",[plan]).unwrap();
        store.conn.execute("INSERT INTO learning_knowledge_nodes(plan_id,parent_key,level,node_key,title,source,created_at,updated_at) VALUES(?1,NULL,1,'subject','数学','system','now','now'),(?1,'subject',2,'section','代数','system','now','now'),(?1,'section',3,'node','方程','plan','now','now'),(?1,'section',3,'merged','合并节点','plan','now','now')",[plan]).unwrap();
        crate::backend::learning::taxonomy::mark_copy_done(&store.conn, plan).unwrap();
    }
    store.conn.execute("INSERT INTO practice_bank_sources(id,name,license,allowed_use,retrieved_at) VALUES(7,'自建示例','CC0','commercial','now')",[]).unwrap();
    store.conn.execute("INSERT INTO practice_bank_items(id,plan_id,subject,stage,kind,prompt,options_json,answer_json,citations_json,source_id,source_type,source_ref,source_license,review_status,normalized_hash,created_at,updated_at) VALUES(11,1,'数学','高中','fill','1+1=?','[]','\"2\"','[]',7,'open_bank','自建示例','CC0','reviewed_by_program_only','roundtrip-hash','now','now')",[]).unwrap();
    store.conn.execute("INSERT INTO practice_bank_item_nodes(item_id,target_plan_id,node_key,weight,raw_weight,weight_basis,rank,role,relation_source,relation_verified,created_at) VALUES(11,2,'node',1,1,'manual',1,'core','manual',1,'now')",[]).unwrap();
    store.conn.execute("INSERT INTO practice_sets(id,mode,status,plan_id,provider_id,difficulty,feedback_mode,kinds_json,total_questions,max_score,created_at,updated_at) VALUES(9,'plan','ready',1,'p1','basic','immediate','[]',1,1,'now','now')",[]).unwrap();
    store.conn.execute("INSERT INTO practice_questions(id,set_id,position,kind,prompt,options_json,answer_json,hint,explanation,citations_json,node_ids_json,difficulty) VALUES(9,9,0,'fill','1+1=?','[]','\"2\"','','','[]','[\"node\"]',1)",[]).unwrap();
    store.conn.execute("INSERT INTO practice_question_nodes(question_id,target_plan_id,node_key,target_path_json,weight,raw_weight,weight_basis,rank,role,relation_source,relation_verified) VALUES(9,2,'node','[\"数学\",\"代数\",\"方程\"]',1,1,'manual',1,'core','manual',1)",[]).unwrap();
    store.conn.execute("INSERT INTO practice_answers(id,question_id,set_id,response_json,score,max_score,correct,feedback_json,status,created_at) VALUES(5,9,9,'\"2\"',1,1,1,'{}','done','now')",[]).unwrap();
    store.conn.execute("INSERT INTO learning_mastery_observations(answer_id,target_plan_id,node_key,question_id,weight,g,s,star,score_ratio,correct,before_mastery,after_mastery,model_version,details_json,created_at) VALUES(5,2,'node',9,1,0.3,0.05,1,1,1,0.3,0.6,'bkt-weighted-v1',?1,'now')",[json!({"questionId":9,"originPlanId":1,"snapshotKey":"practice_question_nodes:9:2:node","parameterVersion":"bkt-gs-table-v1"}).to_string()]).unwrap();
    store.conn.execute("INSERT INTO learning_node_mastery(plan_id,node_key,mastery,p_init,p_learn,evidence_count,model_version,updated_at) VALUES(2,'node',0.6,0.3,0.2,1,'bkt-weighted-v1','now')",[]).unwrap();
    store.conn.execute("INSERT INTO learning_knowledge_adjustments(plan_id,node_key,field,old_value,new_value,actor,adjustment_version,created_at) VALUES(2,'node','title','方程','方程（人工）','user',1,'now')",[]).unwrap();
    store.conn.execute("INSERT INTO learning_knowledge_snapshots(plan_id,snapshot_version,tree_json,trigger_reason,created_at) VALUES(2,1,'{\"nodes\":[],\"edges\":[],\"aliases\":[]}','test','now')",[]).unwrap();
    store.conn.execute("INSERT INTO learning_knowledge_merges(plan_id,from_node_key,to_node_key,merge_version,created_at) VALUES(2,'node','merged',1,'now')",[]).unwrap();
    store.conn.execute("INSERT INTO learning_report_snapshots(plan_id,report_kind,period_start,period_end,taxonomy_version,model_version,payload_json,evidence_hash,created_at) VALUES(2,'learning_report','2026-01-01','2026-02-01',1,'learning-score-report-v1',?1,'evidence-hash','now')",[json!({"planId":"plan-2","masteries":[{"planId":"plan-2","nodeId":"node","title":"原节点"}]}).to_string()]).unwrap();
}

#[test]
fn taxonomy_bank_mastery_and_report_snapshots_roundtrip_with_id_remapping() {
    let source = LearningState::for_tests().unwrap();
    let source_app = setup(&source);
    let store = source.store().unwrap();
    seed_learning_bank_roundtrip(&store);
    store
        .conn
        .execute(
            "UPDATE practice_bank_item_nodes SET relation_verified=0",
            [],
        )
        .unwrap();
    crate::backend::practice::bank::set_relation_verification(
        source_app.handle(),
        &crate::backend::practice::PracticeState::new(
            source.database_path(),
            &source.provider_state(),
            &source,
        ),
        11,
        "plan-2",
        "node",
        true,
    )
    .unwrap();
    crate::backend::learning::taxonomy_actions::capture_snapshot(
        &store.conn,
        2,
        "before_roundtrip",
    )
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("learning-bank.dtbackup");
    export(source_app.handle(), &store, &source, &path).unwrap();
    crate::backend::practice::clear_all(&store.conn).unwrap();
    crate::backend::learning::clear_all(&store.conn).unwrap();
    store
        .conn
        .execute("DELETE FROM meta WHERE key LIKE 'learning.knowledge_%'", [])
        .unwrap();
    import(source_app.handle(), &store, &source, &path).unwrap();
    assert_eq!(
        store
            .conn
            .query_row(
                "SELECT target_plan_id FROM practice_bank_item_nodes",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
    assert_eq!(
        store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM learning_mastery_observations",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );

    let target = LearningState::for_tests().unwrap();
    let target_app = setup(&target);
    let target_store = target.store().unwrap();
    for plan in [1, 2] {
        target_store.conn.execute("INSERT INTO learning_plans(id,status,provider_id,input_json,created_at,updated_at) VALUES(?1,'done','p','{\"goal\":\"已有方案\"}','now','now')",[plan]).unwrap();
    }
    target_store.conn.execute("INSERT INTO practice_bank_sources(id,name,license,allowed_use,retrieved_at) VALUES(7,'目标已有来源','CC0','commercial','now')",[]).unwrap();
    target_store.conn.execute("INSERT INTO practice_bank_items(id,plan_id,subject,stage,kind,prompt,source_type,normalized_hash,created_at,updated_at) VALUES(11,1,'已有','高中','fill','已有题','manual','existing-bank','now','now')",[]).unwrap();
    target_store.conn.execute("INSERT INTO practice_sets(id,mode,status,plan_id,provider_id,difficulty,feedback_mode,kinds_json,total_questions,max_score,created_at,updated_at) VALUES(9,'plan','ready',1,'p','basic','immediate','[]',1,1,'now','now')",[]).unwrap();
    target_store.conn.execute("INSERT INTO practice_questions(id,set_id,position,kind,prompt,options_json,answer_json,hint,explanation,citations_json,node_ids_json,difficulty) VALUES(9,9,0,'fill','已有题','[]','\"2\"','','','[]','[]',1)",[]).unwrap();
    target_store.conn.execute("INSERT INTO practice_answers(id,question_id,set_id,response_json,score,max_score,correct,feedback_json,status,created_at) VALUES(5,9,9,'\"2\"',1,1,1,'{}','done','now')",[]).unwrap();
    import(target_app.handle(), &target_store, &target, &path).unwrap();
    let mapped_plan: i64 = target_store
        .conn
        .query_row(
            "SELECT target_plan_id FROM practice_bank_item_nodes",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(mapped_plan, 4, "跨方案目标不得残留源侧 ID");
    let question_plan: i64 = target_store
        .conn
        .query_row(
            "SELECT target_plan_id FROM practice_question_nodes",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(question_plan, 4);
    let (plan, payload): (i64, String) = target_store
        .conn
        .query_row(
            "SELECT plan_id,payload_json FROM learning_report_snapshots",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(plan, 4);
    assert!(
        payload.contains("plan-2"),
        "历史快照 payload 不得按导入 ID 改写"
    );
    assert!(!payload.contains("plan-4"));
    assert_eq!(
        target_store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM learning_knowledge_adjustments",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    assert_eq!(
        target_store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM learning_knowledge_snapshots",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
    assert_eq!(
        target_store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM learning_knowledge_merges",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    assert_eq!(target_store.conn.query_row("SELECT COUNT(*) FROM learning_mastery_observations WHERE target_plan_id=4 AND answer_id=6 AND question_id=10", [], |row|row.get::<_,i64>(0)).unwrap(), 1);
    assert_eq!(
        target_store
            .conn
            .query_row("SELECT item_id FROM practice_bank_item_nodes", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap(),
        12
    );
    let tree:String=target_store.conn.query_row("SELECT tree_json FROM learning_knowledge_snapshots WHERE plan_id=4 ORDER BY id DESC LIMIT 1",[],|row|row.get(0)).unwrap();
    assert!(
        tree.contains("\"itemId\":12"),
        "分类快照题目 ID 必须随本机映射：{tree}"
    );
    assert!(
        tree.contains("\"targetPlanId\":4"),
        "分类快照目标方案必须随本机映射：{tree}"
    );
    let observation: String = target_store
        .conn
        .query_row(
            "SELECT details_json FROM learning_mastery_observations WHERE answer_id=6",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        observation.contains("practice_question_nodes:10:4:node"),
        "观测快照标识必须随题目和方案重映射：{observation}"
    );
    assert!(observation.contains("\"originPlanId\":3"));
    let event_payload: String = target_store
        .conn
        .query_row(
            "SELECT payload FROM events WHERE kind='practice.bank_relation_updated'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        event_payload.contains("\"itemId\":12"),
        "题库事件必须映射到本机题目：{event_payload}"
    );
    assert!(event_payload.contains("\"targetPlanId\":\"plan-4\""));
}
