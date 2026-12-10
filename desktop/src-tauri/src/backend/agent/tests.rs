use super::super::learning::{self, PlanInput};
use super::super::materials;
use super::super::providers::test_support::{response, server, TestServer};
use super::super::providers::{self, ProfileInput};
use super::super::BackendState;
use super::*;
use serde_json::json;
use std::time::Duration;

fn setup() -> (tauri::App<tauri::test::MockRuntime>, AgentState) {
    let state = AgentState::for_tests().unwrap();
    let app = tauri::test::mock_builder()
        .manage(BackendState {
            store: Mutex::new(state.store().unwrap()),
            materials: state.learning.material_state().shared(),
            providers: state.providers.shared(),
            learning: state.learning.shared(),
            agent: state.shared(),
            practice: crate::backend::practice::PracticeState::for_tests().unwrap(),
            review: crate::backend::review::ReviewState::for_tests().unwrap(),
            knowledge: crate::backend::knowledge::KnowledgeState::for_tests().unwrap(),
            community: crate::backend::community::CommunityState::for_tests().unwrap(),
            plugins: crate::backend::plugins::PluginState::for_tests().unwrap(),
            sharing: crate::backend::sharing::SharingState::new(&state.learning),
        })
        .invoke_handler(tauri::generate_handler![
            super::commands::create_agent_session,
            super::commands::list_agent_sessions,
            super::commands::get_agent_session,
            super::commands::send_agent_message,
            super::commands::cancel_agent_run,
            super::commands::resume_agent_run,
            super::commands::delete_agent_session,
            super::commands::approve_agent_request,
            super::commands::cancel_agent_approval,
        ])
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    (app, state)
}

fn add_material(app: &tauri::App<tauri::test::MockRuntime>, state: &AgentState) -> i64 {
    let path = state.database_path.parent().unwrap().join("chapter.txt");
    std::fs::write(
        &path,
        "概率 条件概率 独立性 贝叶斯定理 先验 似然 后验 分类 模型评估。每个概念都有教材原文。",
    )
    .unwrap();
    let imported = materials::import_files(
        app.handle(),
        &state.learning.material_state(),
        vec![path.to_string_lossy().into_owned()],
    );
    let id = imported[0].material.as_ref().unwrap().id;
    materials::enqueue(app.handle(), &state.learning.material_state(), id).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let detail = materials::detail(&state.learning.material_state(), id).unwrap();
        if detail.material.status == "parsed" {
            return id;
        }
        assert_ne!(detail.material.status, "failed");
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn configure_provider(
    app: &tauri::App<tauri::test::MockRuntime>,
    state: &AgentState,
    url: &str,
) -> String {
    let profile = providers::upsert(
        app.handle(),
        &state.providers,
        ProfileInput {
            id: None,
            name: "Agent 测试".into(),
            preset: Some("custom".into()),
            kind: "本地模型".into(),
            protocol: "OpenAI Chat".into(),
            base_url: url.into(),
            default_model: "test-model".into(),
            models: vec!["test-model".into()],
            enabled: Some(true),
            note: None,
            api_key: Some("agent-test-token".into()),
        },
    )
    .unwrap();
    providers::set_active(app.handle(), &state.providers, &profile.id).unwrap();
    profile.id
}

fn model_server(material_id: i64) -> TestServer {
    server(move |request, stream| {
        let body = if request.contains("\"role\":\"tool\"") {
            json!("工具结果已确认")
        } else if request.contains("自学讲义") {
            json!({
                "title": "原生讲义", "overview": "真实讲义概述",
                "sections": [{"heading": "真实概念", "content": "依据资料生成的讲义正文"}],
                "examples": [{"title": "真实例题", "content": "例题与解答"}],
                "checkpoints": [{"question": "检查问题", "answer": "检查答案"}],
                "citations": [{"materialId": material_id, "quote": "概率"}],
            })
        } else if request.contains("构建知识图谱") {
            let concepts = [
                ("prob", "概率"),
                ("cond", "条件概率"),
                ("indep", "独立性"),
                ("bayes", "贝叶斯定理"),
                ("prior", "先验"),
                ("likelihood", "似然"),
                ("posterior", "后验"),
                ("classify", "分类"),
                ("evaluation", "模型评估"),
            ];
            let nodes = concepts
                .iter()
                .enumerate()
                .map(|(index, (id, title))| {
                    json!({
                        "id": id, "title": title, "summary": format!("依据教材学习{title}"),
                        "difficulty": index / 3 + 1, "required": true, "estimatedMinutes": 15,
                        "citations": [{"materialId": material_id, "quote": title}],
                    })
                })
                .collect::<Vec<_>>();
            json!({
                "nodes": nodes,
                "edges": [
                    {"from": "prob", "to": "bayes"}, {"from": "cond", "to": "bayes"},
                    {"from": "indep", "to": "likelihood"}, {"from": "bayes", "to": "posterior"},
                    {"from": "prior", "to": "classify"}, {"from": "likelihood", "to": "classify"},
                ],
            })
        } else if request.contains("设计渐进学习阶段") {
            json!({"stages": [
                {"id": "stage-1", "title": "概率基础", "nodeIds": ["prob", "cond", "indep"], "difficulty": 1},
                {"id": "stage-2", "title": "贝叶斯更新", "nodeIds": ["bayes", "prior", "likelihood"], "difficulty": 2},
                {"id": "stage-3", "title": "分类与评估", "nodeIds": ["posterior", "classify", "evaluation"], "difficulty": 3},
            ]})
        } else if request.contains("校验这份学习方案") {
            let check = || json!({"status": "pass", "details": ""});
            json!({"report": {
                "dependency_closure": check(), "difficulty_step": check(), "cognitive_load": check(),
                "milestone_feasibility": check(), "gap_analysis": check(),
            }, "passed": true, "fixes": []})
        } else {
            json!({"choices": [{"delta": {"tool_calls": [{
                "index": 0, "id": "call-read", "type": "function",
                "function": {"name": "workspace.read", "arguments": "{\"reference\":\"current\"}"},
            }]}}]})
        };
        let event = if body.pointer("/choices/0/delta").is_some() {
            body.to_string()
        } else {
            serde_json::to_string(&json!({"choices": [{"delta": {"content": body.as_str().map(str::to_owned).unwrap_or_else(|| body.to_string())}}]}))
                .unwrap()
        };
        response(stream, "200 OK", &format!("data: {event}\n\ndata: {{\"usage\":{{\"prompt_tokens\":12,\"completion_tokens\":33}},\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n"));
    })
}

fn wait_run(state: &AgentState, id: &str) -> AgentRun {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let run = get_run(state, numeric_id(id).unwrap()).unwrap();
        if !["running", "cancelling"].contains(&run.status.as_str()) {
            return run;
        }
        assert!(Instant::now() < deadline, "Agent 运行未在限时内结束");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn prepare() -> (
    tauri::App<tauri::test::MockRuntime>,
    AgentState,
    TestServer,
    AgentSession,
) {
    let (app, state) = setup();
    let material_id = add_material(&app, &state);
    let server = model_server(material_id);
    configure_provider(&app, &state, &server.url());
    let started = learning::start(
        app.handle(),
        &state.learning,
        PlanInput {
            goal: "掌握贝叶斯定理并应用于分类".into(),
            level: "了解基础概率，不熟悉贝叶斯应用".into(),
            daily_minutes: 45,
            deadline: "2099-01-01".into(),
            material_ids: vec![material_id],
            provider_id: None,
            milestone: None,
            milestone_date: None,
            intensity: None,
        },
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let plan = learning::get(&state.learning, &started.id).unwrap();
        if !["running", "cancelling"].contains(&plan.status.as_str()) {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    learning::actions::adopt(app.handle(), &state.learning, &started.id).unwrap();
    let session = new_session(app.handle(), &state, None, Some(started.id), Some(16_000)).unwrap();
    (app, state, server, session)
}

#[test]
fn agent_rejects_secrets_before_persisting_or_calling_model() {
    let (app, state, server, session) = prepare();
    let requests_before = server.request_count();
    for content in [
        "sk-test-1234567890abcdef1234567890abcdef",
        "密钥：abc1234567890defghij",
    ] {
        let error = send(
            app.handle(),
            &state,
            &session.id.to_string(),
            content.into(),
        )
        .unwrap_err();
        assert_eq!(error.code, "secret_in_message");
    }
    let store = state.store().unwrap();
    let messages: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM agent_messages", [], |row| row.get(0))
        .unwrap();
    assert_eq!(messages, 0);
    assert_eq!(server.request_count(), requests_before);
}

#[test]
fn agent_executes_tools_and_returns_real_model_output() {
    let (app, state, server, session) = prepare();
    let run = send(
        app.handle(),
        &state,
        &session.id.to_string(),
        "读取当前方案".into(),
    )
    .unwrap();
    let completed = wait_run(&state, &run.id.to_string());
    assert_eq!(completed.status, "done");
    assert_eq!(completed.steps, 2);
    assert_eq!(completed.input_tokens, 24);
    assert_eq!(completed.output_tokens, 66);
    let session = get(&state, &session.id.to_string()).unwrap();
    assert_eq!(session.messages.len(), 4);
    assert_eq!(session.messages[0].role, "user");
    assert_eq!(session.messages[1].tool_calls[0].name, "workspace.read");
    assert_eq!(session.messages[2].role, "tool");
    assert_eq!(session.messages[3].content, "工具结果已确认");
    assert!(session.messages[2].content.contains("plan-1"));
    let calls: i64 = state
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT COUNT(*) FROM agent_tool_calls WHERE id = 'call-read' AND status = 'done'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(server.request_count(), 5);
    let sessions = list(&state).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].title, "读取当前方案");
}

fn ipc(
    window: &tauri::WebviewWindow<tauri::test::MockRuntime>,
    command: &str,
    arguments: Value,
) -> std::result::Result<Value, Value> {
    tauri::test::get_ipc_response(
        window,
        tauri::webview::InvokeRequest {
            cmd: command.into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: "http://tauri.localhost".parse().unwrap(),
            body: tauri::ipc::InvokeBody::Json(arguments),
            headers: Default::default(),
            invoke_key: tauri::test::INVOKE_KEY.into(),
        },
    )
    .map(|body| body.deserialize::<Value>().unwrap())
}

fn call(
    app: &tauri::App<tauri::test::MockRuntime>,
    state: &AgentState,
    run_id: i64,
    session: &AgentSession,
    id: &str,
    name: &str,
    arguments: Value,
) -> Value {
    tools::execute(
        app.handle(),
        state,
        run_id,
        session,
        &ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: arguments.to_string(),
        },
        1,
    )
    .unwrap_or_else(|error| panic!("工具 {name} 执行失败：{error}"))
}

fn deferred_run(
    app: &tauri::App<tauri::test::MockRuntime>,
    state: &AgentState,
    session: &AgentSession,
) -> AgentRun {
    state.defer.store(true, Ordering::Release);
    send(
        app.handle(),
        state,
        &session.id.to_string(),
        "执行真实工具测试".into(),
    )
    .unwrap()
}

#[test]
fn ipc_commands_enforce_single_run_and_recover_a_session() {
    let (app, state, _server, session) = prepare();
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    state.defer.store(true, Ordering::Release);
    let started = ipc(
        &window,
        "send_agent_message",
        json!({"sessionId": session.id.to_string(), "content": "从 IPC 读取方案"}),
    )
    .unwrap();
    let run_id = started["id"].as_i64().unwrap();
    let duplicate = ipc(
        &window,
        "send_agent_message",
        json!({"sessionId": session.id.to_string(), "content": "不能并发执行"}),
    )
    .unwrap_err();
    assert_eq!(duplicate["code"], "run_active");
    ipc(
        &window,
        "cancel_agent_run",
        json!({"id": run_id.to_string()}),
    )
    .unwrap();
    recover(app.handle(), &state).unwrap();
    state.active.lock().unwrap().clear();
    state.defer.store(false, Ordering::Release);
    ipc(
        &window,
        "resume_agent_run",
        json!({"id": run_id.to_string()}),
    )
    .unwrap();
    assert_eq!(wait_run(&state, &run_id.to_string()).status, "done");
    let fetched = ipc(
        &window,
        "get_agent_session",
        json!({"id": session.id.to_string()}),
    )
    .unwrap();
    assert_eq!(fetched["messages"].as_array().unwrap().len(), 4);
    assert_eq!(fetched["messages"][2]["role"], "tool");
    let run = fetched["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|run| run["id"] == json!(run_id))
        .unwrap();
    assert_eq!(run["inputTokens"], 24);
    assert_eq!(run["outputTokens"], 66);
    let sessions = ipc(&window, "list_agent_sessions", json!({})).unwrap();
    assert_eq!(sessions.as_array().unwrap().len(), 1);
    ipc(
        &window,
        "delete_agent_session",
        json!({"id": session.id.to_string()}),
    )
    .unwrap();
    assert_eq!(
        ipc(
            &window,
            "get_agent_session",
            json!({"id": session.id.to_string()}),
        )
        .unwrap_err()["code"],
        "not_found"
    );
}

#[test]
fn memory_requires_approval_and_supports_recall_delete_and_cancel() {
    let (app, state, _server, session) = prepare();
    let run = deferred_run(&app, &state, &session);
    let saved = call(
        &app,
        &state,
        run.id,
        &session,
        "memory-save-cancelled",
        "memory.save",
        json!({"key": "learning-style", "value": "先提示再作答"}),
    );
    assert_eq!(saved["status"], "approval_required");
    tools::cancel_approval(
        app.handle(),
        &state,
        &saved["approvalId"].as_i64().unwrap().to_string(),
    )
    .unwrap();
    assert!(get(&state, &session.id.to_string())
        .unwrap()
        .memory
        .is_empty());
    let saved = call(
        &app,
        &state,
        run.id,
        &session,
        "memory-save",
        "memory.save",
        json!({"key": "learning-style", "value": "先提示再作答"}),
    );
    let repeated = call(
        &app,
        &state,
        run.id,
        &session,
        "memory-save",
        "memory.save",
        json!({"key": "learning-style", "value": "先提示再作答"}),
    );
    assert_eq!(repeated, saved);
    let approval_id = saved["approvalId"].as_i64().unwrap().to_string();
    assert!(get(&state, &session.id.to_string())
        .unwrap()
        .memory
        .is_empty());
    tools::approve(app.handle(), &state, &approval_id).unwrap();
    assert_eq!(
        tools::approve(app.handle(), &state, &approval_id)
            .unwrap_err()
            .code,
        "approval_resolved"
    );
    let recalled = call(
        &app,
        &state,
        run.id,
        &session,
        "memory-recall",
        "memory.recall",
        json!({"query": "提示"}),
    );
    assert_eq!(recalled["entries"][0]["value"], "先提示再作答");
    let literal_wildcard = call(
        &app,
        &state,
        run.id,
        &session,
        "memory-recall-wildcard",
        "memory.recall",
        json!({"query": "%"}),
    );
    assert_eq!(literal_wildcard["entries"], json!([]));
    let deleted = call(
        &app,
        &state,
        run.id,
        &session,
        "memory-delete",
        "memory.delete",
        json!({"key": "learning-style"}),
    );
    tools::approve(
        app.handle(),
        &state,
        &deleted["approvalId"].as_i64().unwrap().to_string(),
    )
    .unwrap();
    assert!(get(&state, &session.id.to_string())
        .unwrap()
        .memory
        .is_empty());
}

#[test]
fn scratch_edits_preserve_lecture_versions_and_block_unsafe_paths() {
    let (app, state, _server, session) = prepare();
    learning::lecture::generate(
        app.handle(),
        &state.learning,
        session.plan_id.as_deref().unwrap(),
        "stage-1",
        false,
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let original = loop {
        let lecture = learning::lecture::get(
            &state.learning,
            session.plan_id.as_deref().unwrap(),
            "stage-1",
            None,
        )
        .unwrap();
        if !["running", "cancelling"].contains(&lecture.status.as_str()) {
            break lecture;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(original.status, "done");
    let run = deferred_run(&app, &state, &session);
    let unit = serde_json::to_value(original.units[0].content.as_ref().unwrap()).unwrap();
    let written = call(
        &app,
        &state,
        run.id,
        &session,
        "artifact-write",
        "workspace.write",
        json!({"path": "notes/unit.json", "stageId": "stage-1", "unitIndex": 0, "content": unit.clone()}),
    );
    assert_eq!(written["status"], "committed");
    let artifact_id = written["artifactId"].as_i64().unwrap();
    let saved = get(&state, &session.id.to_string()).unwrap();
    assert_eq!(saved.artifacts[0].content["title"], "原生讲义");
    assert!(saved.artifacts[0].created_at.contains('T'));
    assert!(saved.artifacts[0].expires_at.contains('T'));
    let edited = call(
        &app,
        &state,
        run.id,
        &session,
        "artifact-edit",
        "workspace.edit",
        json!({"artifactId": artifact_id, "oldText": "依据资料生成的讲义正文", "newText": "Agent 修改后的讲义正文"}),
    );
    assert_eq!(edited["status"], "committed");
    let replayed = call(
        &app,
        &state,
        run.id,
        &session,
        "artifact-edit",
        "workspace.edit",
        json!({"artifactId": artifact_id, "oldText": "依据资料生成的讲义正文", "newText": "Agent 修改后的讲义正文"}),
    );
    assert_eq!(replayed, edited);
    let expected: String = state
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT sha256 FROM agent_artifacts WHERE id = ?1",
            params![artifact_id],
            |row| row.get(0),
        )
        .unwrap();
    let bytes = std::fs::read(
        state
            .database_path
            .parent()
            .unwrap()
            .join("agent-workspaces")
            .join(session.id.to_string())
            .join("scratch")
            .join("notes/unit.json"),
    )
    .unwrap();
    assert_eq!(
        format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(&bytes)),
        expected
    );
    let promotion = call(
        &app,
        &state,
        run.id,
        &session,
        "artifact-promote",
        "artifact.promote",
        json!({"artifactId": artifact_id}),
    );
    tools::approve(
        app.handle(),
        &state,
        &promotion["approvalId"].as_i64().unwrap().to_string(),
    )
    .unwrap();
    let updated = learning::lecture::get(
        &state.learning,
        session.plan_id.as_deref().unwrap(),
        "stage-1",
        None,
    )
    .unwrap();
    assert_eq!(updated.version, 2);
    assert_eq!(
        updated.units[0].content.as_ref().unwrap().sections[0].content,
        "Agent 修改后的讲义正文"
    );
    let old = learning::lecture::get(
        &state.learning,
        session.plan_id.as_deref().unwrap(),
        "stage-1",
        Some(1),
    )
    .unwrap();
    assert_eq!(
        old.units[0].content.as_ref().unwrap().sections[0].content,
        "依据资料生成的讲义正文"
    );
    for (index, path) in ["../escape.json", "C:/escape.json"].into_iter().enumerate() {
        let rejected = call(
            &app,
            &state,
            run.id,
            &session,
            &format!("unsafe-path-{index}"),
            "workspace.write",
            json!({"path": path, "stageId": "stage-1", "unitIndex": 0, "content": unit.clone()}),
        );
        assert_eq!(rejected["error"]["code"], "invalid_artifact_path");
    }
    let external = call(
        &app,
        &state,
        run.id,
        &session,
        "external-artifact",
        "workspace.write",
        json!({"path": "external.json", "stageId": "stage-1", "unitIndex": 1, "content": serde_json::to_value(original.units[1].content.as_ref().unwrap()).unwrap()}),
    );
    let root = state
        .database_path
        .parent()
        .unwrap()
        .join("agent-workspaces")
        .join(session.id.to_string())
        .join("scratch");
    std::fs::write(root.join("external.json"), "{}").unwrap();
    let modified = call(
        &app,
        &state,
        run.id,
        &session,
        "external-modified",
        "artifact.promote",
        json!({"artifactId": external["artifactId"]}),
    );
    assert_eq!(modified["error"]["code"], "artifact_modified_externally");
    let late = call(
        &app,
        &state,
        run.id,
        &session,
        "late-artifact",
        "workspace.write",
        json!({"path": "late.json", "stageId": "stage-1", "unitIndex": 2, "content": serde_json::to_value(original.units[2].content.as_ref().unwrap()).unwrap()}),
    );
    let pending = call(
        &app,
        &state,
        run.id,
        &session,
        "late-promote",
        "artifact.promote",
        json!({"artifactId": late["artifactId"]}),
    );
    let pending_id = pending["approvalId"].as_i64().unwrap().to_string();
    let approval = get(&state, &session.id.to_string())
        .unwrap()
        .approvals
        .into_iter()
        .find(|approval| approval.id.to_string() == pending_id)
        .unwrap();
    assert_eq!(approval.payload["sha256"].as_str().unwrap().len(), 64);
    std::fs::write(root.join("late.json"), "{}").unwrap();
    assert_eq!(
        tools::approve(app.handle(), &state, &pending_id)
            .unwrap_err()
            .code,
        "artifact_modified_externally"
    );
    // 156#1：拒绝分支统一收口 pending——外部改动拒绝后审批行应已过期，
    // 不再停留 pending（原先是此处再手动 cancel_approval，审批卡会永驻
    // 反复报错）
    let resolved = get(&state, &session.id.to_string())
        .unwrap()
        .approvals
        .into_iter()
        .find(|approval| approval.id.to_string() == pending_id);
    assert!(
        resolved.is_none() || !resolved.is_some_and(|approval| approval.status == "pending"),
        "拒绝后审批必须已收口为非 pending"
    );
    let expired = call(
        &app,
        &state,
        run.id,
        &session,
        "expired-artifact",
        "workspace.write",
        json!({"path": "expired.json", "stageId": "stage-1", "unitIndex": 0, "content": unit.clone()}),
    );
    state
        .store()
        .unwrap()
        .conn
        .execute(
            "UPDATE agent_artifacts SET expires_at = '2000-01-01T00:00:00Z' WHERE id = ?1",
            params![expired["artifactId"].as_i64().unwrap()],
        )
        .unwrap();
    let expired_approval = call(
        &app,
        &state,
        run.id,
        &session,
        "expired-promote",
        "artifact.promote",
        json!({"artifactId": expired["artifactId"]}),
    );
    let expired_id = expired_approval["approvalId"].as_i64().unwrap().to_string();
    assert_eq!(
        tools::approve(app.handle(), &state, &expired_id)
            .unwrap_err()
            .code,
        "approval_expired"
    );
    assert_eq!(
        tools::approve(app.handle(), &state, &expired_id)
            .unwrap_err()
            .code,
        "approval_resolved"
    );
    assert_eq!(
        learning::lecture::get(
            &state.learning,
            session.plan_id.as_deref().unwrap(),
            "stage-1",
            None
        )
        .unwrap()
        .version,
        2
    );
    #[cfg(windows)]
    {
        let outside = root.join("outside.json");
        let link = root.join("linked.json");
        std::fs::write(&outside, serde_json::to_vec_pretty(&unit).unwrap()).unwrap();
        if std::os::windows::fs::symlink_file(&outside, &link).is_ok() {
            let rejected = call(
                &app,
                &state,
                run.id,
                &session,
                "symlink-artifact",
                "workspace.write",
                json!({"path": "linked.json", "stageId": "stage-1", "unitIndex": 0, "content": unit, "overwrite": true}),
            );
            assert_eq!(rejected["error"]["code"], "artifact_path_blocked");
        }
    }
}

#[test]
fn promote_version_conflict_closes_the_pending_approval() {
    let (app, state, _server, session) = prepare();
    learning::lecture::generate(
        app.handle(),
        &state.learning,
        session.plan_id.as_deref().unwrap(),
        "stage-1",
        false,
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let original = loop {
        let lecture = learning::lecture::get(
            &state.learning,
            session.plan_id.as_deref().unwrap(),
            "stage-1",
            None,
        )
        .unwrap();
        if !["running", "cancelling"].contains(&lecture.status.as_str()) {
            break lecture;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    };
    let run = deferred_run(&app, &state, &session);
    let unit = serde_json::to_value(original.units[0].content.as_ref().unwrap()).unwrap();
    let written = call(
        &app,
        &state,
        run.id,
        &session,
        "artifact-write",
        "workspace.write",
        json!({"path": "notes/unit.json", "stageId": "stage-1", "unitIndex": 0, "content": unit}),
    );
    assert_eq!(written["status"], "committed");
    let artifact_id = written["artifactId"].as_i64().unwrap();
    let promotion = call(
        &app,
        &state,
        run.id,
        &session,
        "artifact-promote",
        "artifact.promote",
        json!({"artifactId": artifact_id}),
    );
    let approval_id = promotion["approvalId"].as_i64().unwrap();
    // 制造版本冲突：讲义单元被更新时删除 learning_lectures 行，使
    // promote 的版本条件 UPDATE 命中 0 行——等价于基础讲义在版本读取
    // 与提交之间被并发推进
    state
        .store()
        .unwrap()
        .conn
        .execute_batch(
            "CREATE TRIGGER test_promote_version_conflict BEFORE UPDATE ON learning_lecture_units BEGIN DELETE FROM learning_lectures WHERE plan_id = OLD.plan_id AND stage_id = OLD.stage_id; END;",
        )
        .unwrap();
    let error = tools::approve(app.handle(), &state, &approval_id.to_string()).unwrap_err();
    state
        .store()
        .unwrap()
        .conn
        .execute_batch("DROP TRIGGER test_promote_version_conflict;")
        .unwrap();
    assert_eq!(error.code, "lecture_version_conflict");
    // P-076：版本冲突拒绝后审批必须收口，不得停留 pending——原先事务
    // 回滚把 resolve_pending 一并撤销，审批卡永驻且每次批准重复报错
    let approval_status: String = state
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT status FROM agent_approvals WHERE id = ?1",
            params![approval_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(approval_status, "expired");
    // 冲突拒绝不得推进讲义版本，也不得把产物标记为已提升
    assert_eq!(
        learning::lecture::get(
            &state.learning,
            session.plan_id.as_deref().unwrap(),
            "stage-1",
            None
        )
        .unwrap()
        .version,
        1
    );
    let artifact_status: String = state
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT status FROM agent_artifacts WHERE id = ?1",
            params![artifact_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(artifact_status, "committed");
}

#[test]
fn workspace_list_returns_artifact_summaries_without_content() {
    let (app, state, _server, session) = prepare();
    learning::lecture::generate(
        app.handle(),
        &state.learning,
        session.plan_id.as_deref().unwrap(),
        "stage-1",
        false,
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let original = loop {
        let lecture = learning::lecture::get(
            &state.learning,
            session.plan_id.as_deref().unwrap(),
            "stage-1",
            None,
        )
        .unwrap();
        if !["running", "cancelling"].contains(&lecture.status.as_str()) {
            break lecture;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    };
    let run = deferred_run(&app, &state, &session);
    let mut unit = serde_json::to_value(original.units[0].content.as_ref().unwrap()).unwrap();
    // 讲义正文放大到 16KB 以上——清单若仍装入完整 content，模型可见
    // 份额会被截断在产物数组中段，后续产物的 id/path/status 不可见
    let body = "长正文".repeat(2000);
    unit["sections"] = json!([
        {"heading": "扩写章节一", "content": body.clone()},
        {"heading": "扩写章节二", "content": body.clone()},
        {"heading": "扩写章节三", "content": body},
    ]);
    let written = call(
        &app,
        &state,
        run.id,
        &session,
        "artifact-write",
        "workspace.write",
        json!({"path": "notes/unit.json", "stageId": "stage-1", "unitIndex": 0, "content": unit}),
    );
    assert_eq!(written["status"], "committed");
    let artifact_id = written["artifactId"].as_i64().unwrap();
    let listed = call(
        &app,
        &state,
        run.id,
        &session,
        "workspace-list",
        "workspace.list",
        json!({}),
    );
    assert_eq!(listed["status"], "done");
    let artifacts = listed["artifacts"].as_array().unwrap();
    assert_eq!(artifacts.len(), 1);
    let summary = &artifacts[0];
    assert_eq!(summary["id"], artifact_id);
    assert_eq!(summary["path"], "notes/unit.json");
    assert_eq!(summary["stageId"], "stage-1");
    assert_eq!(summary["unitIndex"], 0);
    assert_eq!(summary["status"], "committed");
    assert_eq!(summary["title"], "原生讲义");
    // P-077：摘要不含完整 content——内容由 workspace.read 按需读取
    assert!(summary.get("content").is_none());
    assert!(summary.get("overview").is_none());
    // 清单整体留在模型可见份额（16KB）之内，可被完整解析
    assert!(
        serde_json::to_string(&listed).unwrap().len() < 16 * 1024,
        "产物清单超出模型可见份额，条目会被截断"
    );
    // 完整内容仍可按需读取
    let read = call(
        &app,
        &state,
        run.id,
        &session,
        "workspace-read",
        "workspace.read",
        json!({"reference": format!("artifact:{artifact_id}")}),
    );
    assert_eq!(read["content"]["title"], "原生讲义");
    assert_eq!(
        read["content"]["sections"][0]["content"]
            .as_str()
            .unwrap()
            .len(),
        18_000
    );
}

#[test]
fn workspace_list_trims_artifact_summaries_by_byte_budget() {
    let (app, state, _server, session) = prepare();
    learning::lecture::generate(
        app.handle(),
        &state.learning,
        session.plan_id.as_deref().unwrap(),
        "stage-1",
        false,
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let original = loop {
        let lecture = learning::lecture::get(
            &state.learning,
            session.plan_id.as_deref().unwrap(),
            "stage-1",
            None,
        )
        .unwrap();
        if !["running", "cancelling"].contains(&lecture.status.as_str()) {
            break lecture;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    };
    let run = deferred_run(&app, &state, &session);
    let unit = serde_json::to_value(original.units[0].content.as_ref().unwrap()).unwrap();
    // 60 个产物，每个都带近上限的长标题（讲义标题写入侧限 200 字节）与
    // 近上限的长路径（artifact_path 限 128 字节）——条数封顶（50）之下
    // 摘要总量仍会越过 16KB 模型可见份额
    let long_title = "标".repeat(60);
    let mut newest = 0i64;
    for index in 0..60 {
        let mut content = unit.clone();
        content["title"] = json!(format!("{long_title}-{index}"));
        let path = format!("notes/{}/unit-{index}.json", "d".repeat(100));
        let written = call(
            &app,
            &state,
            run.id,
            &session,
            &format!("artifact-write-{index}"),
            "workspace.write",
            json!({"path": path, "stageId": "stage-1", "unitIndex": 0, "content": content}),
        );
        assert_eq!(written["status"], "committed");
        newest = written["artifactId"].as_i64().unwrap();
    }
    let listed = call(
        &app,
        &state,
        run.id,
        &session,
        "workspace-list",
        "workspace.list",
        json!({}),
    );
    assert_eq!(listed["status"], "done");
    let artifacts = listed["artifacts"].as_array().unwrap();
    // 整段结果仍落在模型可见份额之内，可被完整解析（不被截断成 preview）
    assert!(
        serde_json::to_string(&listed).unwrap().len() <= MODEL_TOOL_CONTENT_LIMIT,
        "产物清单超出模型可见份额，条目会被截断成不可解析的预览串"
    );
    // 字节预算生效：清单被裁剪并如实标记截断
    assert_eq!(listed["artifactsTruncated"], true);
    assert!(artifacts.len() < 60, "清单未被裁剪");
    assert!(artifacts.len() <= 50, "清单未被条数上限裁剪");
    // 最新产物恒在首位——产物 id 是模型继续推进的唯一凭据
    assert_eq!(artifacts[0]["id"], newest);
    // 标题按字节裁剪，摘要仍不含完整 content
    let title = artifacts[0]["title"].as_str().unwrap();
    assert!(title.ends_with('…'), "标题未被裁剪：{title}");
    assert!(title.len() < long_title.len() + 8);
    assert!(artifacts[0].get("content").is_none());
}

#[test]
fn cancelling_a_stream_preserves_partial_output_and_retries_with_a_new_request() {
    let (app, state, _baseline, session) = prepare();
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let server_attempts = Arc::clone(&attempts);
    let agent_server = server(move |request, stream| {
        if !request.contains("\"tools\"") {
            return response(stream, "400 Bad Request", "unexpected plan request");
        }
        if server_attempts.fetch_add(1, Ordering::AcqRel) == 0 {
            super::super::providers::test_support::start_stream(stream);
            std::io::Write::write_all(
                stream,
                "data: {\"choices\":[{\"delta\":{\"content\":\"部分回答\"}}]}\n\n".as_bytes(),
            )
            .unwrap();
            std::io::Write::flush(stream).unwrap();
            // 12#19：取消竞态窗口按 3 倍放宽，慢 CI 不再越界误报“取消未生效”
            std::thread::sleep(Duration::from_millis(900));
            let _ = std::io::Write::write_all(stream, b"data: [DONE]\n\n");
        } else {
            response(stream, "200 OK", "data: {\"choices\":[{\"delta\":{\"content\":\"恢复后回答\"}}]}\n\ndata: {\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":33},\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n");
        }
    });
    let provider_id = configure_provider(&app, &state, &agent_server.url());
    state
        .store()
        .unwrap()
        .conn
        .execute(
            "UPDATE agent_sessions SET provider_id = ?1 WHERE id = ?2",
            params![provider_id, session.id],
        )
        .unwrap();
    let session = get(&state, &session.id.to_string()).unwrap();
    let run = send(
        app.handle(),
        &state,
        &session.id.to_string(),
        "测试真实取消".into(),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let request_id = loop {
        let current = get_run(&state, run.id).unwrap();
        if let Some(request_id) = current.current_request_id {
            if providers::get_chat(&state.providers, &request_id)
                .is_ok_and(|request| request.status == "running")
            {
                break request_id;
            }
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    };
    loop {
        let received: bool = state
            .store()
            .unwrap()
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM events WHERE kind = 'provider.chat_delta' AND json_extract(payload, '$.requestId') = ?1)",
                params![request_id],
                |row| row.get(0),
            )
            .unwrap();
        if received {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    cancel(app.handle(), &state, &run.id.to_string()).unwrap();
    let cancelled = wait_run(&state, &run.id.to_string());
    assert_eq!(cancelled.status, "cancelled");
    assert_eq!(
        providers::get_chat(&state.providers, &request_id)
            .unwrap()
            .output,
        "部分回答"
    );
    resume(app.handle(), &state, &run.id.to_string()).unwrap();
    let completed = wait_run(&state, &run.id.to_string());
    assert_eq!(completed.status, "done");
    assert_ne!(completed.current_request_id.unwrap(), request_id);
    assert_eq!(completed.input_tokens, 12);
    assert_eq!(completed.output_tokens, 33);
    assert_eq!(attempts.load(Ordering::Acquire), 2);
    let messages = get(&state, &session.id.to_string()).unwrap().messages;
    assert!(messages
        .iter()
        .any(|message| message.partial && message.content == "部分回答"));
    assert_eq!(messages.last().unwrap().content, "恢复后回答");
}

#[test]
fn completed_provider_output_is_reused_without_repeating_a_tool_or_request() {
    let (app, state, server, session) = prepare();
    let run = deferred_run(&app, &state, &session);
    let request_id = format!("agent-{}-1-1", run.id);
    let result = providers::stream_chat_with_tools(
        app.handle(),
        &state.providers,
        &request_id,
        &session.provider_id,
        &[ChatMessage {
            role: "user".into(),
            content: "读取当前方案".into(),
            ..Default::default()
        }],
        4096,
        Some(&tools::catalog(&session)),
    )
    .unwrap();
    assert_eq!(result.status, "done");
    let store = state.store().unwrap();
    store
        .conn
        .execute(
            "UPDATE agent_runs SET status = 'interrupted', steps = 1, current_request_id = ?1 WHERE id = ?2",
            params![request_id, run.id],
        )
        .unwrap();
    drop(store);
    state.active.lock().unwrap().clear();
    state.defer.store(false, Ordering::Release);
    resume(app.handle(), &state, &run.id.to_string()).unwrap();
    let completed = wait_run(&state, &run.id.to_string());
    assert_eq!(completed.status, "done");
    assert_eq!(completed.steps, 2);
    assert_eq!(completed.input_tokens, 24);
    assert_eq!(completed.output_tokens, 66);
    assert_eq!(server.request_count(), 5);
    let calls: i64 = state
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT COUNT(*) FROM agent_tool_calls WHERE id = 'call-read' AND status = 'done'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(calls, 1);
}

#[test]
fn token_budget_stops_a_completed_response_before_another_request() {
    let (app, state, _baseline, session) = prepare();
    let agent_server = server(|_request, stream| {
        response(stream, "200 OK", "data: {\"choices\":[{\"delta\":{\"content\":\"预算输出\"}}]}\n\ndata: {\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":1024},\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n");
    });
    configure_provider(&app, &state, &agent_server.url());
    let session = new_session(
        app.handle(),
        &state,
        Some("预算测试".into()),
        session.plan_id,
        Some(1024),
    )
    .unwrap();
    let run = send(
        app.handle(),
        &state,
        &session.id.to_string(),
        "触发预算上限".into(),
    )
    .unwrap();
    let completed = wait_run(&state, &run.id.to_string());
    // 31#41：纯文本最终回复已计费——正常落库置 done，不再 failed 封死会话；
    // 后续 send 仍被入口预算拦截（见下）
    assert_eq!(completed.status, "done");
    assert_eq!(completed.output_tokens, 1024);
    assert_eq!(agent_server.request_count(), 1);
    // 34#6：回填必须在 begin_chat 的 INSERT 之后执行——运行结束即可按
    // agent_session_id 外键聚合该请求；恒 NULL 会让会话预算漏算整次调用
    let backfilled: Option<i64> = state
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT agent_session_id FROM provider_requests WHERE request_id LIKE 'agent-%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(backfilled, Some(session.id));
    assert_eq!(
        get(&state, &session.id.to_string())
            .unwrap()
            .messages
            .last()
            .unwrap()
            .content,
        "预算输出"
    );
    assert_eq!(
        get(&state, &session.id.to_string())
            .unwrap()
            .output_tokens_used,
        1024
    );
    assert_eq!(
        send(
            app.handle(),
            &state,
            &session.id.to_string(),
            "不能绕过会话预算".into(),
        )
        .unwrap_err()
        .code,
        "budget_exceeded"
    );
    assert_eq!(agent_server.request_count(), 1);
    assert_eq!(get(&state, &session.id.to_string()).unwrap().runs.len(), 1);
}

#[test]
fn tool_loop_stops_at_twenty_five_real_model_steps() {
    let (app, state, _baseline, session) = prepare();
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let server_attempts = Arc::clone(&attempts);
    let agent_server = server(move |_request, stream| {
        let step = server_attempts.fetch_add(1, Ordering::AcqRel);
        let event = json!({"choices": [{"delta": {"tool_calls": [{
            "index": 0, "id": format!("history-{step}"), "type": "function",
            "function": {"name": "history.load", "arguments": "{\"limit\":1}"},
        }]}}]});
        response(stream, "200 OK", &format!("data: {event}\n\ndata: {{\"usage\":{{\"prompt_tokens\":12,\"completion_tokens\":33}},\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"tool_calls\"}}]}}\n\ndata: [DONE]\n\n"));
    });
    configure_provider(&app, &state, &agent_server.url());
    let session = new_session(
        app.handle(),
        &state,
        Some("步数测试".into()),
        session.plan_id,
        Some(16_000),
    )
    .unwrap();
    let run = send(
        app.handle(),
        &state,
        &session.id.to_string(),
        "持续读取历史".into(),
    )
    .unwrap();
    let completed = wait_run(&state, &run.id.to_string());
    assert_eq!(completed.status, "failed");
    assert_eq!(completed.error.unwrap().code, "step_limit");
    assert_eq!(completed.steps, 25);
    assert_eq!(agent_server.request_count(), 25);
    let saved = get(&state, &session.id.to_string()).unwrap();
    assert_eq!(saved.messages.len(), 51);
    assert_eq!(completed.input_tokens, 300);
    assert_eq!(completed.output_tokens, 825);
}

#[test]
fn web_tools_use_real_http_persist_results_and_replay_without_another_request() {
    let (app, state, _model, session) = prepare();
    let web_server = server(|request, stream| {
        let (content_type, body) = if request.contains("GET /?q=") {
            ("text/html", "<a class=\"result__a\" href=\"/article\">候选</a><span class=\"result__snippet\">真实摘要</span>")
        } else {
            (
                "text/html",
                "<title>真实网页</title><script>不应进入正文</script><p>实际抓取正文</p>",
            )
        };
        let response = format!("HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        std::io::Write::write_all(stream, response.as_bytes()).unwrap();
    });
    let _search_lock = crate::backend::web::SEARCH_ENDPOINT_LOCK.lock().unwrap();
    let _guard = crate::backend::web::set_search_endpoint_for_tests(Some(web_server.url()));
    let timestamp = now().unwrap();
    let store = state.store().unwrap();
    store.conn.execute("INSERT INTO agent_runs (session_id, status, created_at, updated_at) VALUES (?1, 'running', ?2, ?2)", params![session.id, timestamp]).unwrap();
    let run_id = store.conn.last_insert_rowid();
    let search_call = ToolCall {
        id: "web-search-real".into(),
        name: "web.search".into(),
        arguments: json!({"query":"真实检索","limit":1}).to_string(),
    };
    let result = tools::execute(app.handle(), &state, run_id, &session, &search_call, 0).unwrap();
    assert_eq!(result["status"], "done");
    assert_eq!(result["search"]["results"][0]["title"], "真实网页");
    assert_eq!(result["search"]["results"][0]["snippet"], "真实摘要");
    let fetch_call = ToolCall {
        id: "web-fetch-real".into(),
        name: "web.fetch".into(),
        arguments: json!({"url":format!("{}/article", web_server.url())}).to_string(),
    };
    let page = tools::execute(app.handle(), &state, run_id, &session, &fetch_call, 0).unwrap();
    assert_eq!(page["status"], "done");
    assert_eq!(page["page"]["text"], "实际抓取正文");
    assert_eq!(web_server.request_count(), 3);
    let replayed = tools::execute(app.handle(), &state, run_id, &session, &search_call, 0).unwrap();
    assert_eq!(replayed, result);
    assert_eq!(web_server.request_count(), 3);
    let persisted: i64 = store.conn.query_row("SELECT COUNT(*) FROM agent_tool_calls WHERE id IN ('web-search-real', 'web-fetch-real') AND status = 'done' AND result_json IS NOT NULL", [], |row| row.get(0)).unwrap();
    assert_eq!(persisted, 2);
    let failed_call = ToolCall {
        id: "web-fetch-blocked".into(),
        name: "web.fetch".into(),
        arguments: json!({"url":"file:///tmp/private"}).to_string(),
    };
    let failed = tools::execute(app.handle(), &state, run_id, &session, &failed_call, 0).unwrap();
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["error"]["code"], "invalid_web_url");
}

// P-015 边界：Agent 工具的检索词不由用户输入派生，超长时不做静默截断——
// 检索层返回类型化错误 invalid_search_query，工具执行把它转成失败结果交回
// 模型自行改写（web::truncate_query 只服务学习流水线的目标派生检索词，
// 见 web/mod.rs 的说明）。
#[test]
fn web_search_tool_reports_typed_error_for_an_overlong_query() {
    let (app, state) = setup();
    let store = state.store().unwrap();
    let timestamp = now().unwrap();
    store
        .conn
        .execute(
            "INSERT INTO agent_sessions (title, plan_id, provider_id, budget_tokens, created_at, updated_at) VALUES ('检索词边界会话', 'plan-1', 'p1', 16000, ?1, ?1)",
            params![timestamp],
        )
        .unwrap();
    let session_id = store.conn.last_insert_rowid();
    store
        .conn
        .execute(
            "INSERT INTO agent_runs (session_id, status, created_at, updated_at) VALUES (?1, 'running', ?2, ?2)",
            params![session_id, timestamp],
        )
        .unwrap();
    let run_id = store.conn.last_insert_rowid();
    let session = AgentSession {
        id: session_id,
        title: "检索词边界会话".into(),
        plan_id: Some("plan-1".into()),
        provider_id: "p1".into(),
        budget_tokens: 16000,
        output_tokens_used: 0,
        status: "active".into(),
        messages: vec![],
        runs: vec![],
        artifacts: vec![],
        approvals: vec![],
        memory: vec![],
        updated_at: timestamp.clone(),
    };
    let call = ToolCall {
        id: "web-search-overlong".into(),
        name: "web.search".into(),
        arguments: json!({"query": "长".repeat(200), "limit": 1}).to_string(),
    };
    let result = tools::execute(app.handle(), &state, run_id, &session, &call, 0).unwrap();
    assert_eq!(result["status"], "failed");
    assert_eq!(result["error"]["code"], "invalid_search_query");
    let persisted: String = store
        .conn
        .query_row(
            "SELECT result_json FROM agent_tool_calls WHERE id = 'web-search-overlong'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(persisted.contains("invalid_search_query"));
}

#[test]
fn history_replay_trims_dangling_tool_calls_and_orphan_tool_messages() {
    // 23#9：取消/超限中断的运行会留下"assistant.tool_calls 无完整对应
    // tool 回复"的悬挂历史——OpenAI 系端点对这类请求返回 400，resume 永久
    // 卡死；重放前必须修剪为自洽序列
    let (app, state) = setup();
    let _ = &app;
    // 直接落会话行：本测试只关心消息历史的修剪，不走需要已采用方案的
    // new_session 校验
    let store = state.store().unwrap();
    let timestamp = now().unwrap();
    store
        .conn
        .execute(
            "INSERT INTO agent_sessions (title, plan_id, provider_id, budget_tokens, created_at, updated_at) VALUES ('悬挂历史会话', 'plan-1', 'p1', 16000, ?1, ?1)",
            params![timestamp],
        )
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO agent_runs (session_id, status, steps, created_at, updated_at) VALUES (1, 'cancelled', 1, ?1, ?1)",
            params![timestamp],
        )
        .unwrap();
    let created_id = 1_i64;
    // assistant 声明两个调用，只落了一条 tool 回复（另一个悬挂）；
    // 再补一条孤儿 tool 回复（无对应声明）
    store.conn.execute(
        "INSERT INTO agent_messages (session_id, run_id, step_index, role, content, reasoning, tool_calls_json, tool_call_id, name, partial, created_at)
         VALUES (?1, 1, 1, 'assistant', '正文', '', ?2, NULL, NULL, 0, ?3)",
        params![created_id, r#"[{"id":"call-a","name":"web.search","arguments":"{}"},{"id":"call-b","name":"web.search","arguments":"{}"}]"#, timestamp],
    ).unwrap();
    store.conn.execute(
        "INSERT INTO agent_messages (session_id, run_id, step_index, role, content, reasoning, tool_calls_json, tool_call_id, name, partial, created_at)
         VALUES (?1, 1, 1, 'tool', '调用A结果', '', NULL, 'call-a', 'web.search', 0, ?2)",
        params![created_id, timestamp],
    ).unwrap();
    store.conn.execute(
        "INSERT INTO agent_messages (session_id, run_id, step_index, role, content, reasoning, tool_calls_json, tool_call_id, name, partial, created_at)
         VALUES (?1, 1, 1, 'tool', '孤儿回复', '', NULL, 'call-z', 'web.search', 0, ?2)",
        params![created_id, timestamp],
    ).unwrap();
    let session = get(&state, &created_id.to_string()).unwrap();
    let replay = history(&session).unwrap();
    // 悬挂的 call-b 不声明、孤儿 call-z 不发送、call-a 保持配对
    let assistant = replay
        .iter()
        .find(|message| message.role == "assistant")
        .unwrap();
    let calls = assistant.tool_calls.as_ref().expect("配对完整的调用应保留");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].function.name, "web.search");
    assert_eq!(calls[0].id, "call-a");
    let tools: Vec<_> = replay
        .iter()
        .filter(|message| message.role == "tool")
        .collect();
    assert_eq!(tools.len(), 1, "孤儿 tool 回复必须被修剪");
    assert_eq!(tools[0].tool_call_id.as_deref(), Some("call-a"));
}

#[test]
fn tool_messages_replay_with_preceding_assistant_declaration() {
    // 34#5：严格端点要求 role=tool 消息前置 assistant(tool_calls) 声明；
    // 此前第二次请求只带 tool 消息，被端点 400 拒绝后整个工具循环失效
    let (app, state, _baseline, base_session) = prepare();
    let bodies = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&bodies);
    let agent_server = server(move |request, stream| {
        sink.lock().unwrap().push(request.to_string());
        let event = if request.contains("\"role\":\"tool\"") {
            json!({"choices": [{"delta": {"content": "配对完成"}}]})
        } else {
            json!({"choices": [{"delta": {"tool_calls": [{
                "index": 0, "id": "call-pair", "type": "function",
                "function": {"name": "workspace.read", "arguments": "{\"reference\":\"current\"}"},
            }]}}]})
        };
        response(stream, "200 OK", &format!("data: {event}\n\ndata: {{\"usage\":{{\"prompt_tokens\":12,\"completion_tokens\":33}},\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n"));
    });
    configure_provider(&app, &state, &agent_server.url());
    let session = new_session(
        app.handle(),
        &state,
        Some("配对测试".into()),
        base_session.plan_id,
        Some(16_000),
    )
    .unwrap();
    let run = send(
        app.handle(),
        &state,
        &session.id.to_string(),
        "读取当前方案".into(),
    )
    .unwrap();
    let completed = wait_run(&state, &run.id.to_string());
    assert_eq!(completed.status, "done");
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    let second = bodies.last().unwrap();
    let declared = second.find("\"tool_calls\"").expect("缺少声明");
    let tool = second.find("\"role\":\"tool\"").expect("缺少 tool 消息");
    assert!(
        declared < tool,
        "tool 消息必须后置于 assistant 声明：{second}"
    );
    assert!(second.contains("call-pair"));
}

#[test]
fn long_history_is_capped_and_survives_validate_messages() {
    // 34#8：历史超过 validate_messages 的 64 条上限时，history() 必须裁剪
    // 到上限内（保留最新），否则长会话每次 send 都 invalid_messages 永久失败
    let (app, state) = setup();
    let agent_server = server(move |_request, stream| {
        response(stream, "200 OK", "data: {\"choices\":[{\"delta\":{\"content\":\"长会话回复\"}}]}\n\ndata: {\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":33},\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n");
    });
    configure_provider(&app, &state, &agent_server.url());
    let store = state.store().unwrap();
    let timestamp = now().unwrap();
    store.conn.execute(
        "INSERT INTO agent_sessions (title, plan_id, provider_id, budget_tokens, created_at, updated_at) VALUES ('长会话', 'plan-1', 'p1', 16000, ?1, ?1)",
        params![timestamp],
    )
    .unwrap();
    store.conn.execute(
        "INSERT INTO agent_runs (session_id, status, steps, created_at, updated_at) VALUES (1, 'done', 1, ?1, ?1)",
        params![timestamp],
    )
    .unwrap();
    for index in 0..70 {
        let role = if index % 2 == 0 { "user" } else { "assistant" };
        store.conn.execute(
            "INSERT INTO agent_messages (session_id, run_id, step_index, role, content, reasoning, partial, created_at) VALUES (1, 1, 1, ?1, ?2, '', 0, ?3)",
            params![role, format!("历史第{index}条"), timestamp],
        )
        .unwrap();
    }
    let session = get(&state, "1").unwrap();
    let replay = history(&session).unwrap();
    assert!(
        replay.len() <= 64,
        "重放条数必须落在 validate_messages 上限内：{}",
        replay.len()
    );
    assert!(!replay.iter().any(|message| message.content == "历史第0条"));
    assert!(replay.iter().any(|message| message.content == "历史第69条"));
    let run = send(app.handle(), &state, "1", "继续长会话".into()).unwrap();
    let completed = wait_run(&state, &run.id.to_string());
    assert_eq!(completed.status, "done");
    assert_eq!(
        get(&state, "1").unwrap().messages.last().unwrap().content,
        "长会话回复"
    );
}

#[test]
fn duplicate_pending_approvals_reuse_the_same_row() {
    // 97#3：同 kind+payload 的 pending 审批复用同一行——模型分两步请求同一
    // 操作原先产出两条 pending，先后批准造成同一内容双重执行/版本提升，
    // 取消另一条又把已处理产物状态翻错
    let (app, state, _server, session) = prepare();
    let run = deferred_run(&app, &state, &session);
    let first = call(
        &app,
        &state,
        run.id,
        &session,
        "memory-dup-1",
        "memory.save",
        json!({"key": "dup-key", "value": "同一操作的两次请求"}),
    );
    assert_eq!(first["status"], "approval_required");
    let second = call(
        &app,
        &state,
        run.id,
        &session,
        "memory-dup-2",
        "memory.save",
        json!({"key": "dup-key", "value": "同一操作的两次请求"}),
    );
    assert_eq!(
        second["approvalId"], first["approvalId"],
        "同 kind+payload 必须复用 pending 审批行"
    );
    assert_eq!(second["reused"], json!(true));
    let view = get(&state, &session.id.to_string()).unwrap();
    assert_eq!(view.approvals.len(), 1, "pending 审批只应有一行");
}

#[test]
fn oversized_tool_results_are_capped_before_persisting() {
    // 97#2：工具结果在入库与进事件前统一 64KB 上限——web.fetch 的 256KB
    // 正文原先三级放大（DB 行 → 事件 payload → history.load 再读回再落库）
    let (app, state, _server, session) = prepare();
    let run = deferred_run(&app, &state, &session);
    let store = state.store().unwrap();
    let timestamp = now().unwrap();
    for index in 0..40 {
        store
            .conn
            .execute(
                "INSERT INTO agent_messages (session_id, run_id, step_index, role, content, reasoning, partial, created_at) VALUES (?1, ?4, 1, 'user', ?2, '', 0, ?3)",
                params![session.id, format!("第{index}条：{}", "长内容".repeat(2000)), timestamp, run.id],
            )
            .unwrap();
    }
    drop(store);
    let result = call(
        &app,
        &state,
        run.id,
        &session,
        "history-huge",
        "history.load",
        json!({"limit": 40}),
    );
    // 101#3：cap 预览只落持久层/事件副本——execute 返回原始结果（模型份额
    // 由 run_loop 的 truncate_for_model 统一 16KB 截断），不再带 truncated 标记
    assert!(
        result.get("truncated").is_none(),
        "返回值应为原始结果，截断只作用于持久层副本"
    );
    let store = state.store().unwrap();
    let persisted: i64 = store
        .conn
        .query_row(
            "SELECT LENGTH(result_json) FROM agent_tool_calls WHERE id = 'history-huge'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        persisted <= 64 * 1024 + 512,
        "入库结果必须落在 64KB 上限附近：{persisted}"
    );
}

#[test]
fn multi_step_tool_loop_retrims_the_window_before_each_model_request() {
    // 97#1：34#8 的窗口裁剪只在 run 启动时执行一次；多步工具循环每步追加
    // assistant + tool 消息，贴上限（64 条）的会话第二个模型请求即
    // invalid_messages，run 失败后 resume 重放裁回上限内、再推一步又失败，
    // 每次白付模型费。每次模型请求前必须重裁窗口
    let (app, state) = setup();
    let requests = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&requests);
    let agent_server = server(move |request, stream| {
        sink.lock().unwrap().push(request.to_string());
        // 第一次请求触发工具调用；带 tool 结果的第二次请求返回终答
        let event = if request.contains("\"role\":\"tool\"") {
            json!({"choices": [{"delta": {"content": "循环完成"}}]})
        } else {
            json!({"choices": [{"delta": {"tool_calls": [{
                "index": 0, "id": "call-loop", "type": "function",
                "function": {"name": "workspace.read", "arguments": "{\"reference\":\"current\"}"},
            }]}}]})
        };
        response(stream, "200 OK", &format!("data: {event}\n\ndata: {{\"usage\":{{\"prompt_tokens\":12,\"completion_tokens\":33}},\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n"));
    });
    configure_provider(&app, &state, &agent_server.url());
    let store = state.store().unwrap();
    let timestamp = now().unwrap();
    store.conn.execute(
        "INSERT INTO agent_sessions (title, plan_id, provider_id, budget_tokens, created_at, updated_at) VALUES ('贴上限会话', 'plan-1', 'p1', 16000, ?1, ?1)",
        params![timestamp],
    )
    .unwrap();
    store.conn.execute(
        "INSERT INTO agent_runs (session_id, status, steps, created_at, updated_at) VALUES (1, 'done', 1, ?1, ?1)",
        params![timestamp],
    )
    .unwrap();
    // 62 条重放 + 2 条引导 = 64，恰好在 validate_messages 上限内通过第一个
    // 请求；工具步追加 assistant+tool 后向量 66 条，不重裁必超限
    for index in 0..62 {
        let role = if index % 2 == 0 { "user" } else { "assistant" };
        store.conn.execute(
            "INSERT INTO agent_messages (session_id, run_id, step_index, role, content, reasoning, partial, created_at) VALUES (1, 1, 1, ?1, ?2, '', 0, ?3)",
            params![role, format!("窗口第{index}条"), timestamp],
        )
        .unwrap();
    }
    let run = send(app.handle(), &state, "1", "继续并调用工具".into()).unwrap();
    let completed = wait_run(&state, &run.id.to_string());
    assert_eq!(
        completed.status, "done",
        "第二步模型请求必须重裁窗口而不是 invalid_messages：{:?}",
        completed.error
    );
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert!(
        requests[1].contains("\"role\":\"tool\""),
        "第二个请求应携带工具结果继续循环"
    );
}

#[test]
fn truncated_tool_results_stay_valid_json_with_status() {
    // 122#1：截断说明不得拼进 JSON 体——原先落库内容是「截断前缀+中文
    // 说明」，前端 JSON.parse 恒失败，「运行过程」面板对超长工具结果
    // 永久显示「等待模型完成」；结构化包装后解析成功且 status 保留
    let outcome = json!({"status": "done", "content": "长".repeat(40_000)});
    let wrapped = truncate_for_model(&outcome).unwrap();
    assert!(
        serde_json::to_string(&outcome).unwrap().len() > MODEL_TOOL_CONTENT_LIMIT,
        "前置：原始结果确实超限"
    );
    let parsed: serde_json::Value =
        serde_json::from_str(&wrapped).expect("截断产物必须仍是合法 JSON");
    assert_eq!(parsed["status"], "done");
    assert_eq!(parsed["truncated"], true);
    assert!(parsed["notice"].as_str().unwrap().contains("截断"));
    assert!(!parsed["preview"].as_str().unwrap().is_empty());
    // 转义膨胀时包装整体仍回到预算附近（+1024 容差）
    assert!(wrapped.len() <= MODEL_TOOL_CONTENT_LIMIT + 1024);
    // 未超限原样返回
    let small = json!({"status": "done", "content": "短"});
    assert_eq!(
        truncate_for_model(&small).unwrap(),
        serde_json::to_string(&small).unwrap()
    );
    // 130#10：旧版「前缀+说明」行重放包装标 unknown——原始状态无法还原，
    // 硬编码 done 会对 failed 的长输出语义失真
    let legacy = format!(
        "{}（内容已截断）",
        "长".repeat(MODEL_TOOL_CONTENT_LIMIT + 100)
    );
    let replayed = truncate_replay_for_model(&legacy);
    let parsed: serde_json::Value = serde_json::from_str(&replayed).unwrap();
    assert_eq!(parsed["status"], "unknown");
    assert_eq!(parsed["truncated"], true);
}

#[test]
fn resume_is_gated_by_session_budget_and_step_limit() {
    // 122#2：预算/步数耗尽的终态 run 原先照常恢复——首轮循环顶/
    // begin_step 必再失败，产生必败 run 行与事件对；入口闸与 send 同口径
    let (app, state, _baseline, session) = prepare();
    let agent_server = server(|_request, stream| {
        response(stream, "200 OK", "data: {\"choices\":[{\"delta\":{\"content\":\"预算输出\"}}]}\n\ndata: {\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":1024},\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n");
    });
    configure_provider(&app, &state, &agent_server.url());
    let session = new_session(
        app.handle(),
        &state,
        Some("预算测试".into()),
        session.plan_id,
        Some(1024),
    )
    .unwrap();
    let run = send(
        app.handle(),
        &state,
        &session.id.to_string(),
        "触发预算".into(),
    )
    .unwrap();
    assert_eq!(wait_run(&state, &run.id.to_string()).status, "done");
    assert_eq!(agent_server.request_count(), 1);
    // 模拟「预算耗尽落 failed」的终态（31#41 带 calls 拒绝路径同型）
    state
        .store()
        .unwrap()
        .conn
        .execute(
            "UPDATE agent_runs SET status = 'failed', error_code = 'budget_exceeded', error_message = '已达到本会话 Token 预算' WHERE id = ?1",
            params![run.id],
        )
        .unwrap();
    assert_eq!(
        resume(app.handle(), &state, &run.id.to_string())
            .unwrap_err()
            .code,
        "budget_exceeded"
    );
    // 步数到顶：预算放开后 steps=26（无 assistant@26，next=26）超 25 限
    let store = state.store().unwrap();
    store
        .conn
        .execute(
            "UPDATE agent_sessions SET budget_tokens = 999999 WHERE id = ?1",
            params![session.id],
        )
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE agent_runs SET steps = 26, error_code = 'step_limit' WHERE id = ?1",
            params![run.id],
        )
        .unwrap();
    drop(store);
    assert_eq!(
        resume(app.handle(), &state, &run.id.to_string())
            .unwrap_err()
            .code,
        "step_limit"
    );
    // 两次拒绝都不发起请求、不翻回 running
    assert_eq!(agent_server.request_count(), 1);
    let status: String = state
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT status FROM agent_runs WHERE id = ?1",
            params![run.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(status, "failed");
}

#[test]
fn general_chat_works_without_a_learning_plan_and_hides_workspace_tools() {
    let (app, state) = setup();
    let agent_server = server(|_request, stream| {
        response(stream, "200 OK", "data: {\"choices\":[{\"delta\":{\"content\":\"通用问答可独立使用\"}}]}\n\ndata: {\"usage\":{\"prompt_tokens\":8,\"completion_tokens\":4},\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n");
    });
    configure_provider(&app, &state, &agent_server.url());
    let session = new_session(app.handle(), &state, Some("通用问答".into()), None, None).unwrap();
    assert_eq!(
        serde_json::to_value(&session).unwrap()["planId"],
        Value::Null
    );
    let names = tools::catalog(&session)
        .into_iter()
        .map(|tool| tool.function.name)
        .collect::<Vec<_>>();
    assert!(!names
        .iter()
        .any(|name| name.starts_with("workspace.") || name == "artifact.promote"));
    assert!(names.contains(&"web.search".into()));
    let run = send(
        app.handle(),
        &state,
        &session.id.to_string(),
        "什么是主动回忆？".into(),
    )
    .unwrap();
    assert_eq!(wait_run(&state, &run.id.to_string()).status, "done");
    let saved = get(&state, &session.id.to_string()).unwrap();
    assert!(saved
        .messages
        .iter()
        .any(|message| message.role == "assistant" && message.content == "通用问答可独立使用"));
}

// 32#1：workspace.write 的工具定义必须把 content/overwrite 声明在顶层
// properties，并在顶层声明 required——原先三者被误嵌进 unitIndex 的
// schema 对象，模型收到的契约里全部参数皆可选且 content 无结构提示
#[test]
fn workspace_write_definition_declares_content_and_required_at_the_top_level() {
    let session = AgentSession {
        id: 1,
        title: "工具目录测试".into(),
        plan_id: Some("plan-1".into()),
        provider_id: "test".into(),
        budget_tokens: 16_000,
        output_tokens_used: 0,
        status: "active".into(),
        messages: Vec::new(),
        runs: Vec::new(),
        artifacts: Vec::new(),
        approvals: Vec::new(),
        memory: Vec::new(),
        updated_at: "2026-01-01T00:00:00Z".into(),
    };
    let catalog = tools::catalog(&session);
    let write = catalog
        .iter()
        .find(|tool| tool.function.name == "workspace.write")
        .expect("工具目录应含 workspace.write");
    let parameters = &write.function.parameters;
    let properties = parameters
        .get("properties")
        .and_then(Value::as_object)
        .expect("parameters.properties 应为对象");
    assert!(
        properties.contains_key("content"),
        "content 必须声明在顶层 properties"
    );
    assert!(
        properties.contains_key("overwrite"),
        "overwrite 必须声明在顶层 properties"
    );
    let unit_index = properties
        .get("unitIndex")
        .and_then(Value::as_object)
        .expect("unitIndex 应为对象");
    assert!(
        !unit_index.contains_key("content"),
        "content 不得嵌在 unitIndex 的 schema 内"
    );
    assert!(
        !unit_index.contains_key("overwrite"),
        "overwrite 不得嵌在 unitIndex 的 schema 内"
    );
    let required = parameters
        .get("required")
        .and_then(Value::as_array)
        .expect("顶层应有 required 数组");
    for key in ["stageId", "unitIndex", "content"] {
        assert!(
            required.iter().any(|item| item.as_str() == Some(key)),
            "顶层 required 缺少 {key}"
        );
    }
    let content = properties
        .get("content")
        .and_then(Value::as_object)
        .expect("content 应为对象");
    assert!(content.contains_key("properties"), "content 需要结构提示");
    assert!(content.contains_key("required"), "content 需要声明必填字段");
}

// 75#1：工具参数不是合法 JSON、不是 JSON 对象、标识超限或参数超 64KB 时，
// 整轮运行不再直接失败——错误作为工具结果回给模型，模型据此修正参数重试
#[test]
fn malformed_tool_arguments_are_returned_to_the_model_as_tool_results() {
    let (app, state) = setup();
    let agent_server = server(|_request, stream| {
        response(stream, "200 OK", "data: [DONE]\n\n");
    });
    configure_provider(&app, &state, &agent_server.url());
    let session = new_session(app.handle(), &state, None, None, Some(16_000)).unwrap();
    let run = deferred_run(&app, &state, &session);
    let call = |id: &str, arguments: &str| ToolCall {
        id: id.into(),
        name: "workspace.list".into(),
        arguments: arguments.into(),
    };
    let failed_code = |outcome: &Value| {
        outcome
            .get("error")
            .and_then(|error| error.get("code"))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let invalid_json = tools::execute(
        app.handle(),
        &state,
        run.id,
        &session,
        &call("bad-json", "{不是 JSON"),
        1,
    )
    .expect("坏参数不应让整轮运行失败");
    assert_eq!(
        invalid_json.get("status").and_then(Value::as_str),
        Some("failed")
    );
    assert_eq!(
        failed_code(&invalid_json).as_deref(),
        Some("invalid_tool_arguments")
    );
    let not_object = tools::execute(
        app.handle(),
        &state,
        run.id,
        &session,
        &call("not-object", "[1,2]"),
        1,
    )
    .expect("非对象参数不应让整轮运行失败");
    assert_eq!(
        failed_code(&not_object).as_deref(),
        Some("invalid_tool_arguments")
    );
    let oversized_id = tools::execute(
        app.handle(),
        &state,
        run.id,
        &session,
        &call(&"x".repeat(200), "{}"),
        1,
    )
    .expect("超长标识不应让整轮运行失败");
    assert_eq!(
        failed_code(&oversized_id).as_deref(),
        Some("invalid_tool_call")
    );
    let oversized_arguments = tools::execute(
        app.handle(),
        &state,
        run.id,
        &session,
        &call("too-large", &"a".repeat(64 * 1024 + 1)),
        1,
    )
    .expect("超限参数不应让整轮运行失败");
    assert_eq!(
        failed_code(&oversized_arguments).as_deref(),
        Some("invalid_tool_call")
    );
    // 登记行已收尾为 failed：同 id 重放不会命中 tool_active 被永久拒绝
    let status: String = state
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT status FROM agent_tool_calls WHERE id = 'bad-json'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(status, "failed");
}

// 75#1 返工：非法工具调用 id（空 / 超长）在进入协议序列前换成合成 id——
// 合成 id 非空且不超 128 字节；同一 (run, step, index) 恒定（续接重跑时
// 同 id 命中已登记的 agent_tool_calls 行，不重复产生副作用）；与真实 id
// 及历史已占用的 id 不撞号
#[test]
fn invalid_tool_call_ids_are_repaired_into_unique_synthetic_ids() {
    let calls = vec![
        ToolCall {
            id: String::new(),
            name: "workspace.list".into(),
            arguments: "{}".into(),
        },
        ToolCall {
            id: "x".repeat(200),
            name: "workspace.list".into(),
            arguments: "{}".into(),
        },
        ToolCall {
            id: "call-real".into(),
            name: "workspace.list".into(),
            arguments: "{}".into(),
        },
    ];
    let mut used: HashSet<String> = HashSet::new();
    let repaired = repair_tool_call_ids(&calls, &mut used, 7, 3);
    assert_eq!(repaired.len(), 3);
    assert!(
        valid_tool_call_id(&repaired[0].id),
        "空 id 必须被替换：{}",
        repaired[0].id
    );
    assert!(
        valid_tool_call_id(&repaired[1].id),
        "超长 id 必须被替换：{}",
        repaired[1].id
    );
    assert_eq!(repaired[2].id, "call-real", "合法 id 必须原样保留");
    assert_ne!(
        repaired[0].id, repaired[1].id,
        "同响应的两个非法 id 必须错开"
    );
    // 同一 (run, step, index) 恒定：续接重跑时同 id 命中已登记行
    let mut again: HashSet<String> = HashSet::new();
    let repeated = repair_tool_call_ids(&calls, &mut again, 7, 3);
    assert_eq!(repeated[0].id, repaired[0].id);
    assert_eq!(repeated[1].id, repaired[1].id);
    // 合成 id 已被历史占用时必须加后缀避开——同 id 会让 23#9 的
    // declared/answered 配对错位
    let mut occupied: HashSet<String> = HashSet::new();
    occupied.insert(repaired[0].id.clone());
    let collided = repair_tool_call_ids(&calls, &mut occupied, 7, 3);
    assert_ne!(collided[0].id, repaired[0].id, "已被占用的合成 id 必须避开");
    assert!(valid_tool_call_id(&collided[0].id));
}

// 75#1 返工：历史里残留的空 id / 超长 id 声明与回复不参与配对——修复前
// 入库的数据若原样重放，序列会带出非法 tool_call / tool_call_id，严格
// OpenAI 系端点整体 400
#[test]
fn history_replay_drops_legacy_invalid_tool_call_ids() {
    let (app, state) = setup();
    let _ = &app;
    let store = state.store().unwrap();
    let timestamp = now().unwrap();
    store
        .conn
        .execute(
            "INSERT INTO agent_sessions (title, plan_id, provider_id, budget_tokens, created_at, updated_at) VALUES ('非法标识会话', 'plan-1', 'p1', 16000, ?1, ?1)",
            params![timestamp],
        )
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO agent_runs (session_id, status, steps, created_at, updated_at) VALUES (1, 'cancelled', 1, ?1, ?1)",
            params![timestamp],
        )
        .unwrap();
    let created_id = 1_i64;
    let long_id = "y".repeat(200);
    store.conn.execute(
        "INSERT INTO agent_messages (session_id, run_id, step_index, role, content, reasoning, tool_calls_json, tool_call_id, name, partial, created_at)
         VALUES (?1, 1, 1, 'assistant', '正文', '', ?2, NULL, NULL, 0, ?3)",
        params![created_id, format!(r#"[{{"id":"","name":"web.search","arguments":"{{}}"}},{{"id":"{long_id}","name":"web.search","arguments":"{{}}"}}]"#), timestamp],
    ).unwrap();
    store.conn.execute(
        "INSERT INTO agent_messages (session_id, run_id, step_index, role, content, reasoning, tool_calls_json, tool_call_id, name, partial, created_at)
         VALUES (?1, 1, 1, 'tool', '空标识回复', '', NULL, '', 'web.search', 0, ?2)",
        params![created_id, timestamp],
    ).unwrap();
    store.conn.execute(
        "INSERT INTO agent_messages (session_id, run_id, step_index, role, content, reasoning, tool_calls_json, tool_call_id, name, partial, created_at)
         VALUES (?1, 1, 1, 'tool', '超长标识回复', '', NULL, ?2, 'web.search', 0, ?3)",
        params![created_id, long_id, timestamp],
    ).unwrap();
    let session = get(&state, &created_id.to_string()).unwrap();
    let replay = history(&session).unwrap();
    for message in &replay {
        for call in message.tool_calls.iter().flatten() {
            assert!(
                valid_tool_call_id(&call.id),
                "重放序列不得带出非法 tool_call id：{}",
                call.id
            );
        }
        if let Some(id) = &message.tool_call_id {
            assert!(
                valid_tool_call_id(id),
                "重放序列不得带出非法 tool_call_id：{id}"
            );
        }
    }
    assert!(
        replay.iter().all(|message| message.role != "tool"),
        "非法标识的 tool 回复必须被修剪"
    );
}

// 75#1 返工：供应商返回超长工具调用 id 时，agent 在进入协议序列前换成
// 合成 id——发给端点的第二次请求里 tool_call 与 tool 消息配对且 id 合法，
// 不会再让严格 OpenAI 系端点整体 400
#[test]
fn oversized_provider_tool_call_id_is_repaired_before_the_next_request() {
    let (app, state, _baseline, base_session) = prepare();
    let bodies = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&bodies);
    let long_id = "z".repeat(200);
    let wire_id = long_id.clone();
    let agent_server = server(move |request, stream| {
        sink.lock().unwrap().push(request.to_string());
        let event = if request.contains("\"role\":\"tool\"") {
            json!({"choices": [{"delta": {"content": "修复完成"}}]})
        } else {
            json!({"choices": [{"delta": {"tool_calls": [{
                "index": 0, "id": wire_id, "type": "function",
                "function": {"name": "workspace.read", "arguments": "{\"reference\":\"current\"}"},
            }]}}]})
        };
        response(stream, "200 OK", &format!("data: {event}\n\ndata: {{\"usage\":{{\"prompt_tokens\":12,\"completion_tokens\":33}},\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n"));
    });
    configure_provider(&app, &state, &agent_server.url());
    let session = new_session(
        app.handle(),
        &state,
        Some("超长标识修复".into()),
        base_session.plan_id,
        Some(16_000),
    )
    .unwrap();
    let run = send(
        app.handle(),
        &state,
        &session.id.to_string(),
        "读取当前方案".into(),
    )
    .unwrap();
    let completed = wait_run(&state, &run.id.to_string());
    assert_eq!(completed.status, "done");
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    let second = bodies.last().unwrap();
    assert!(!second.contains(&long_id), "发给端点的序列不得带出超长 id");
    // 测试服务器记录的是原始 HTTP 报文，JSON 体在首部之后
    let payload = second
        .split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .unwrap_or(second.as_str());
    let body: Value = serde_json::from_str(payload).expect("请求体应为 JSON");
    let messages = body["messages"].as_array().expect("messages 应为数组");
    let declared = messages
        .iter()
        .find_map(|message| {
            message
                .get("tool_calls")
                .and_then(|calls| calls.as_array())
                .and_then(|calls| calls.first())
        })
        .expect("第二次请求应带 assistant 的工具调用声明");
    let id = declared["id"].as_str().expect("声明应带 id");
    assert!(valid_tool_call_id(id), "声明 id 必须合法：{id}");
    let tool = messages
        .iter()
        .find(|message| message["role"] == "tool")
        .expect("第二次请求应带 tool 消息");
    assert_eq!(
        tool["tool_call_id"].as_str(),
        Some(id),
        "tool 回复必须与声明同 id"
    );
}

// P-070：Agent 工作区发送按钮按 DESIGN.md 的 44px 触屏下限提至 44px
// （原先 36px）。
#[test]
fn agent_send_button_meets_the_touch_target_floor() {
    let source = include_str!("../../../../src/styles.css");
    let needle = "\n.agent-composer > div > button {";
    let start = source
        .find(needle)
        .unwrap_or_else(|| panic!("样式表缺少 .agent-composer > div > button 规则"));
    let rest = &source[start + 1..];
    let end = rest.find('}').expect("规则未闭合");
    let rule = &rest[..=end];
    assert!(
        rule.contains("width: 44px") && rule.contains("height: 44px"),
        "Agent 发送按钮须不小于 44px（DESIGN.md 触屏路径下限），实际：{rule}"
    );
}

#[test]
fn teacher_tools_read_notes_locate_sources_and_report_real_growth() {
    let (app, state) = setup();
    let material_id = add_material(&app, &state);
    configure_provider(&app, &state, "http://127.0.0.1:17891");
    {
        let store = state.store().unwrap();
        store.conn.execute(
            "INSERT INTO kv (namespace, id, data, updated_at) VALUES ('notes', '1', ?1, ?2)",
            params![json!({"id": 1, "title": "主动回忆", "content": "主动回忆需要真实提取练习。", "tag": "方法", "updated": "2026-01-01T00:00:00Z"}).to_string(), now().unwrap()],
        ).unwrap();
    }
    let session = new_session(app.handle(), &state, Some("方舟老师".into()), None, None).unwrap();
    let run = deferred_run(&app, &state, &session);
    let names = tools::catalog(&session);
    for name in [
        "knowledge.search",
        "knowledge.read",
        "knowledge.locate",
        "growth.read",
    ] {
        assert!(names.iter().any(|tool| tool.function.name == name));
    }
    let found = call(
        &app,
        &state,
        run.id,
        &session,
        "teacher-search",
        "knowledge.search",
        json!({"query": "主动回忆"}),
    );
    assert_eq!(found["status"], "done");
    assert!(found["hits"]
        .as_array()
        .unwrap()
        .iter()
        .any(|hit| hit["kind"] == "note" && hit["noteId"] == 1));
    let note = call(
        &app,
        &state,
        run.id,
        &session,
        "teacher-note",
        "knowledge.read",
        json!({"reference": "note:1"}),
    );
    assert_eq!(
        note["source"]["note"]["content"],
        "主动回忆需要真实提取练习。"
    );
    let material = call(
        &app,
        &state,
        run.id,
        &session,
        "teacher-material",
        "knowledge.read",
        json!({"reference": format!("material:{material_id}")}),
    );
    assert_eq!(material["source"]["detail"]["id"], material_id);
    let citation = call(
        &app,
        &state,
        run.id,
        &session,
        "teacher-locate",
        "knowledge.locate",
        json!({"materialId": material_id, "quote": "条件概率"}),
    );
    assert_eq!(citation["citation"]["quote"], "条件概率");
    assert!(citation["citation"]["line"].as_u64().unwrap() >= 1);
    let invalid = call(
        &app,
        &state,
        run.id,
        &session,
        "teacher-bad-quote",
        "knowledge.locate",
        json!({"materialId": material_id, "quote": "原文不存在"}),
    );
    assert_eq!(invalid["error"]["code"], "citation_mismatch");
    let growth = call(
        &app,
        &state,
        run.id,
        &session,
        "teacher-growth",
        "growth.read",
        json!({}),
    );
    assert_eq!(growth["status"], "done");
    assert_eq!(growth["growth"]["currencies"]["essence"], 0);
    assert_eq!(growth["growth"]["currencies"]["vitality"], 0);
    assert!(!growth["growth"]["pets"].as_array().unwrap().is_empty());
}
