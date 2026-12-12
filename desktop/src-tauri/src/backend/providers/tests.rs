use super::test_support::{response, server, start_stream};
use super::*;
use crate::backend::BackendState;
use std::time::Duration;
use tauri::{Listener, WebviewWindowBuilder};

fn setup() -> (tauri::App<tauri::test::MockRuntime>, ProviderState) {
    let state = ProviderState::for_tests().unwrap();
    // 12#18：filler 与主状态共享同一 database_path（生产同路径装配）
    let path = state.test_database_path().to_path_buf();
    let materials = crate::backend::materials::MaterialState::new(&path).unwrap();
    let learning = crate::backend::learning::LearningState::new(&path, &state, &materials);
    let app = tauri::test::mock_builder()
        .manage(BackendState {
            store: Mutex::new(state.store().unwrap()),
            materials: materials.shared(),
            providers: state.shared(),
            learning: learning.shared(),
            agent: crate::backend::agent::AgentState::new(&path, &state, &learning),
            practice: crate::backend::practice::PracticeState::new(&path, &state, &learning),
            review: crate::backend::review::ReviewState::new(&path, &learning),
            knowledge: crate::backend::knowledge::KnowledgeState::new(&path, &state, &materials),
            community: crate::backend::community::CommunityState::new(&path),
            plugins: crate::backend::plugins::PluginState::new(&path).unwrap(),
            sharing: crate::backend::sharing::SharingState::new(&learning),
        })
        .invoke_handler(tauri::generate_handler![
            crate::backend::commands::reset_application,
            crate::backend::providers::commands::list_provider_profiles,
            crate::backend::providers::commands::get_active_provider,
            crate::backend::providers::commands::upsert_provider_profile,
            crate::backend::providers::commands::set_active_provider,
            crate::backend::providers::commands::delete_provider_profile,
            crate::backend::providers::commands::export_provider_config,
            crate::backend::providers::commands::import_provider_deep_link,
            crate::backend::providers::commands::test_provider,
            crate::backend::providers::commands::cancel_provider_chat,
            crate::backend::providers::commands::get_provider_chat,
            crate::backend::providers::commands::get_routing_settings,
            crate::backend::providers::commands::save_routing_settings,
            crate::backend::providers::commands::list_provider_route_logs,
            crate::backend::providers::commands::list_provider_circuits,
            crate::backend::providers::commands::route_provider_chat,
        ])
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    (app, state)
}

fn input(url: &str) -> ProfileInput {
    ProfileInput {
        id: None,
        name: "本地测试".into(),
        preset: Some("custom".into()),
        kind: "本地模型".into(),
        protocol: "OpenAI Chat".into(),
        base_url: url.into(),
        default_model: "test-model".into(),
        models: vec!["test-model".into()],
        enabled: Some(true),
        note: None,
        api_key: Some("unit-test-token".into()),
    }
}

fn messages(content: &str) -> Vec<ChatMessage> {
    vec![ChatMessage {
        role: "user".into(),
        content: content.into(),
        ..Default::default()
    }]
}

fn wait_for_output(state: &ProviderState, request_id: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let request = match get_chat(state, request_id) {
            Ok(request) => request,
            Err(error) if error.code == "not_found" => {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            Err(error) => panic!("{error}"),
        };
        if !request.output.is_empty() {
            assert_eq!(request.status, "running");
            return;
        }
        assert!(Instant::now() < deadline, "没有收到真实模型增量");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn profiles_events_and_exports_never_contain_credentials() {
    let (app, state) = setup();
    let saved = upsert(app.handle(), &state, input("http://127.0.0.1:8000/v1")).unwrap();
    assert!(saved.has_key);
    assert_eq!(
        state.credentials.get(&saved.id).unwrap().unwrap().as_str(),
        "unit-test-token"
    );
    set_active(app.handle(), &state, &saved.id).unwrap();
    assert_eq!(
        upsert(
            app.handle(),
            &state,
            ProfileInput {
                id: Some(saved.id.clone()),
                enabled: Some(false),
                api_key: None,
                ..input("http://127.0.0.1:8000/v1")
            },
        )
        .unwrap_err()
        .code,
        "provider_in_use"
    );
    let retained = upsert(
        app.handle(),
        &state,
        ProfileInput {
            id: Some(saved.id.clone()),
            api_key: None,
            ..input("http://127.0.0.1:8000/v1")
        },
    )
    .unwrap();
    assert!(retained.has_key);
    let store = state.store().unwrap();
    let events = serde_json::to_string(&store.events_since(0).unwrap()).unwrap();
    for serialized in [
        serde_json::to_string(&list(&state).unwrap()).unwrap(),
        serde_json::to_string(&export_config(&state).unwrap()).unwrap(),
        events,
    ] {
        assert!(!serialized.contains("unit-test-token"));
        assert!(!serialized.contains("api_key"));
        assert!(!serialized.contains("apiKey"));
    }
    let columns = store
        .conn
        .prepare("PRAGMA table_info(provider_profiles)")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(1))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert!(!columns.contains(&"api_key".into()));
    assert!(!columns.contains(&"apiKey".into()));
    let other = upsert(
        app.handle(),
        &state,
        ProfileInput {
            name: "另一个".into(),
            ..input("http://127.0.0.1:8001/v1")
        },
    )
    .unwrap();
    assert_eq!(
        delete(app.handle(), &state, saved.id.trim_start_matches('p'))
            .unwrap_err()
            .code,
        "provider_in_use"
    );
    set_active(app.handle(), &state, &other.id).unwrap();
    delete(app.handle(), &state, &saved.id).unwrap();
    assert!(state.credentials.get(&saved.id).unwrap().is_none());
    let cleared = upsert(
        app.handle(),
        &state,
        ProfileInput {
            id: Some(other.id.clone()),
            api_key: Some(String::new()),
            ..input("http://127.0.0.1:8001/v1")
        },
    )
    .unwrap();
    assert!(!cleared.has_key);
}

#[test]
fn sync_config_import_creates_remote_profiles_missing_locally() {
    // P-003：远端 id 在本地不存在时按新建档案导入——upsert 对带 id 的输入
    // 只执行 UPDATE，空库/新机器（id 序列不复用）恢复原本必然 not_found
    // 中断并整单回滚，灾备与跨设备恢复能力不可用
    let (app, state) = setup();
    let local = upsert(app.handle(), &state, input("http://127.0.0.1:8000/v1")).unwrap();
    let payload = serde_json::to_vec(&json!({
        "version": 1,
        "activeProvider": "p7",
        "routing": {"mode": "direct"},
        "providers": [{
            "id": "p7",
            "name": "远端档案",
            "preset": "custom",
            "kind": "本地模型",
            "protocol": "OpenAI Chat",
            "baseUrl": "http://127.0.0.1:8010/v1",
            "models": ["remote-model"],
            "defaultModel": "remote-model",
            "hasKey": false,
            "health": "unknown",
            "latencyMs": null,
            "enabled": true,
            "note": null
        }],
        "notice": "API keys are never exported."
    }))
    .unwrap();
    let preview = sync_config::import(app.handle(), &state, &payload).unwrap();
    assert_eq!(preview.profiles, 1);
    let profiles = list(&state).unwrap();
    assert_eq!(profiles.len(), 2, "远端档案必须落到本地");
    let imported = profiles
        .iter()
        .find(|profile| profile.name == "远端档案")
        .expect("远端档案已导入");
    assert_ne!(imported.id, "p7", "本地没有对应 id 时必须新建档案");
    assert_ne!(imported.id, local.id);
    assert_eq!(imported.base_url, "http://127.0.0.1:8010/v1");
    // 默认档案引用按 old_id → 新本地 id 映射改写
    assert_eq!(
        active(&state).unwrap().as_deref(),
        Some(imported.id.as_str())
    );
}

#[test]
fn sync_config_import_reports_a_malformed_remote_id_as_a_remote_format_problem() {
    // P-003：远端标识非 pN 形态时（配置被外部改写或来自其他实现），报错必须
    // 指向「远端 id 格式」——原口径「供应商档案标识无效」指向本地档案，
    // 用户无从判断该改远端配置还是本地配置
    let (app, state) = setup();
    let local = upsert(app.handle(), &state, input("http://127.0.0.1:8000/v1")).unwrap();
    let payload = serde_json::to_vec(&json!({
        "version": 1,
        "activeProvider": "远端档案",
        "routing": {"mode": "direct"},
        "providers": [{
            "id": "远端档案",
            "name": "远端档案",
            "preset": "custom",
            "kind": "本地模型",
            "protocol": "OpenAI Chat",
            "baseUrl": "http://127.0.0.1:8010/v1",
            "models": ["remote-model"],
            "defaultModel": "remote-model",
            "hasKey": false,
            "health": "unknown",
            "latencyMs": null,
            "enabled": true,
            "note": null
        }],
        "notice": "API keys are never exported."
    }))
    .unwrap();
    let error = sync_config::import(app.handle(), &state, &payload).unwrap_err();
    assert_eq!(error.code, "invalid_sync_payload");
    assert!(
        error.message.contains("档案标识") && error.message.contains("pN"),
        "报错必须指向远端 id 格式，实际为：{}",
        error.message
    );
    // 预演（dry run）同口径报错，不做半套写入
    let preview_error = sync_config::preview(&payload).unwrap_err();
    assert_eq!(preview_error.code, "invalid_sync_payload");
    // 本地配置未被触碰
    let profiles = list(&state).unwrap();
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].id, local.id);
}

#[test]
fn failed_database_writes_restore_the_previous_credential() {
    let (app, state) = setup();
    let saved = upsert(app.handle(), &state, input("http://127.0.0.1:8000/v1")).unwrap();
    let store = state.store().unwrap();
    store
        .conn
        .execute_batch(
            "CREATE TRIGGER reject_profile_event BEFORE INSERT ON events
             WHEN NEW.kind = 'provider.profile_saved' BEGIN SELECT RAISE(ABORT, 'rejected'); END;",
        )
        .unwrap();
    let error = upsert(
        app.handle(),
        &state,
        ProfileInput {
            id: Some(saved.id.clone()),
            name: "不应提交".into(),
            api_key: Some("replacement-token".into()),
            ..input("http://127.0.0.1:8000/v1")
        },
    )
    .unwrap_err();
    assert_eq!(error.code, "storage_failed");
    assert_eq!(
        state.credentials.get(&saved.id).unwrap().unwrap().as_str(),
        "unit-test-token"
    );
    assert_eq!(get(&state, &saved.id).unwrap().name, "本地测试");
    store
        .conn
        .execute_batch("DROP TRIGGER reject_profile_event")
        .unwrap();
    let other = upsert(
        app.handle(),
        &state,
        ProfileInput {
            name: "备用默认".into(),
            ..input("http://127.0.0.1:8001/v1")
        },
    )
    .unwrap();
    set_active(app.handle(), &state, &other.id).unwrap();
    store
        .conn
        .execute_batch(
            "CREATE TRIGGER reject_delete_event BEFORE INSERT ON events
             WHEN NEW.kind = 'provider.deleted' BEGIN SELECT RAISE(ABORT, 'rejected'); END;",
        )
        .unwrap();
    assert_eq!(
        delete(app.handle(), &state, &saved.id).unwrap_err().code,
        "storage_failed"
    );
    assert_eq!(
        state.credentials.get(&saved.id).unwrap().unwrap().as_str(),
        "unit-test-token"
    );
    assert!(get(&state, &saved.id).is_ok());
    store
        .conn
        .execute("DROP TRIGGER reject_delete_event", [])
        .unwrap();
    delete(app.handle(), &state, &saved.id).unwrap();
    assert!(state.credentials.get(&saved.id).unwrap().is_none());
}

#[test]
fn deep_link_discards_secrets_and_unsupported_protocol_is_explicit() {
    let (app, state) = setup();
    let profile = deep_link(app.handle(), &state, "deeptutor://provider?name=Test&baseUrl=http%3A%2F%2F127.0.0.1%3A8000%2Fv1&model=test-model&api_key=not-imported").unwrap();
    assert!(!profile.has_key);
    assert_eq!(
        deep_link(app.handle(), &state, "https://provider?name=bad")
            .unwrap_err()
            .code,
        "invalid_deep_link"
    );
    assert!(upsert(
        app.handle(),
        &state,
        ProfileInput {
            base_url: "https://127.0.0.1/v1".into(),
            kind: "兼容服务".into(),
            ..input("http://127.0.0.1/v1")
        }
    )
    .is_err());
    let unsupported = upsert(
        app.handle(),
        &state,
        ProfileInput {
            protocol: "Unknown Protocol".into(),
            ..input("http://127.0.0.1:8000")
        },
    )
    .unwrap_err();
    assert_eq!(unsupported.code, "unsupported_protocol");
}

#[test]
fn model_tests_and_sse_chat_use_real_responses_without_duplicate_billing() {
    let (app, state) = setup();
    let server = server(|request, stream| {
        assert!(request
            .to_ascii_lowercase()
            .contains("authorization: bearer unit-test-token"));
        if request.starts_with("GET /models ") {
            std::thread::sleep(Duration::from_millis(20));
            response(stream, "200 OK", r#"{"data":[{"id":"real-model"}]}"#);
        } else if request.contains(r#""stream":false"#) {
            response(
                stream,
                "200 OK",
                r#"{"model":"test-model","choices":[{"message":{"content":"actual answer"},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":1}}"#,
            );
        } else {
            response(stream, "200 OK", "data: {\"model\":\"test-model\",\"choices\":[{\"delta\":{\"reasoning_content\":\"分析\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"先验\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\" 后验\"}}]}\n\ndata: {\"usage\":{\"prompt_tokens\":8,\"completion_tokens\":2},\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n");
        }
    });
    let saved = upsert(app.handle(), &state, input(&server.url())).unwrap();
    let models = test(app.handle(), &state, &saved.id, false).unwrap();
    assert_eq!(models.kind, "models");
    assert_eq!(models.models.unwrap(), vec!["real-model"]);
    assert!(models.latency_ms >= 10);
    let actual = test(app.handle(), &state, &saved.id, true).unwrap();
    assert_eq!(actual.kind, "chat");
    assert_eq!(actual.result.unwrap().text, "actual answer");
    let first = stream_chat(
        app.handle(),
        &state,
        "chat-1",
        &saved.id,
        &messages("hello"),
        8,
    )
    .unwrap();
    assert_eq!(first.status, "done");
    assert_eq!(first.output, "先验 后验");
    assert_eq!(first.reasoning, "分析");
    assert_eq!(first.usage.unwrap().input_tokens, Some(8));
    assert_eq!(first.attempts, 1);
    assert_eq!(server.request_count(), 3);
    let duplicate = stream_chat(
        app.handle(),
        &state,
        "chat-1",
        &saved.id,
        &messages("hello"),
        8,
    )
    .unwrap();
    assert_eq!(duplicate.output, "先验 后验");
    assert_eq!(server.request_count(), 3);
    let events = serde_json::to_string(&state.store().unwrap().events_since(0).unwrap()).unwrap();
    assert!(events.contains("先验"));
    assert!(events.contains(" 后验"));
    assert!(!events.contains("unit-test-token"));
    assert!(!events.contains("apiKey"));
}

#[test]
fn interrupted_stream_preserves_partial_text_and_does_not_retry_output() {
    let (app, state) = setup();
    let server = server(|_, stream| {
        response(
            stream,
            "200 OK",
            "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n",
        );
    });
    let saved = upsert(app.handle(), &state, input(&server.url())).unwrap();
    let request = stream_chat(
        app.handle(),
        &state,
        "chat-partial",
        &saved.id,
        &messages("hello"),
        8,
    )
    .unwrap();
    assert_eq!(request.status, "failed");
    assert_eq!(request.error.unwrap().code, "incomplete_stream");
    assert_eq!(request.output, "partial");
    assert!(request.usage.is_none());
    assert_eq!(request.attempts, 1);
    assert_eq!(server.request_count(), 1);
}

#[test]
fn cancellation_and_concurrent_replays_never_start_another_request() {
    let (app, state) = setup();
    let release = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let server_release = Arc::clone(&release);
    let server = server(move |_, stream| {
        start_stream(stream);
        let _ = std::io::Write::write_all(
            stream,
            b"data: {\"choices\":[{\"delta\":{\"content\":\"observed\"}}]}\n\n",
        );
        let _ = std::io::Write::flush(stream);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !server_release.load(std::sync::atomic::Ordering::Acquire) {
            assert!(Instant::now() < deadline, "测试未收到取消释放信号");
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = std::io::Write::write_all(stream, b"data: [DONE]\n\n");
    });
    let saved = upsert(app.handle(), &state, input(&server.url())).unwrap();
    let worker_app = app.handle().clone();
    let worker_state = state.shared();
    let provider_id = saved.id.clone();
    let worker = std::thread::spawn(move || {
        stream_chat(
            &worker_app,
            &worker_state,
            "chat-cancel",
            &provider_id,
            &messages("hello"),
            8,
        )
    });
    wait_for_output(&state, "chat-cancel");
    assert_eq!(
        stream_chat(
            app.handle(),
            &state,
            "chat-cancel",
            &saved.id,
            &messages("hello"),
            8,
        )
        .unwrap_err()
        .code,
        "request_active"
    );
    cancel_chat(&state, "chat-cancel").unwrap();
    release.store(true, std::sync::atomic::Ordering::Release);
    let request = worker.join().unwrap().unwrap();
    assert_eq!(request.status, "cancelled");
    assert_eq!(request.output, "observed");
    assert!(request.usage.is_none());
    assert_eq!(server.request_count(), 1);
    assert_eq!(
        cancel_chat(&state, "chat-cancel").unwrap_err().code,
        "no_active_request"
    );
}

#[test]
fn recovery_restores_outbox_output_without_calling_the_provider() {
    let (app, state) = setup();
    let server = server(|_, stream| response(stream, "200 OK", "{}"));
    let saved = upsert(app.handle(), &state, input(&server.url())).unwrap();
    let (_, guard) = begin_chat(app.handle(), &state, "chat-recover", &saved.id, None).unwrap();
    let store = state.store().unwrap();
    Store::event(
        &store.conn,
        "provider.chat_delta",
        json!({"requestId": "chat-recover", "text": "已恢复的部分输出", "reasoning": false}),
    )
    .unwrap();
    Store::event(
        &store.conn,
        "provider.chat_delta",
        json!({"requestId": "chat-recover", "text": "独立推理片段", "reasoning": true}),
    )
    .unwrap();
    drop(guard);
    recover_chats(app.handle(), &state).unwrap();
    let recovered = get_chat(&state, "chat-recover").unwrap();
    assert_eq!(recovered.status, "interrupted");
    assert_eq!(recovered.output, "已恢复的部分输出");
    assert_eq!(recovered.reasoning, "独立推理片段");
    assert_eq!(recovered.error.unwrap().code, "request_interrupted");
    let replay = stream_chat(
        app.handle(),
        &state,
        "chat-recover",
        &saved.id,
        &messages("hello"),
        8,
    )
    .unwrap();
    assert_eq!(replay.status, "interrupted");
    assert_eq!(server.request_count(), 0);
}

fn ipc(
    window: &tauri::WebviewWindow<tauri::test::MockRuntime>,
    command: &str,
    arguments: Value,
) -> std::result::Result<Value, Value> {
    tauri::test::get_ipc_response(
        window,
        tauri::webview::InvokeRequest {
            cmd: command.to_string(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: "http://tauri.localhost".parse().unwrap(),
            body: tauri::ipc::InvokeBody::Json(arguments),
            headers: Default::default(),
            invoke_key: tauri::test::INVOKE_KEY.to_string(),
        },
    )
    .map(|body| body.deserialize::<Value>().unwrap())
}

#[test]
fn ipc_provider_commands_emit_real_stream_and_reset_credentials() {
    let (app, state) = setup();
    let window = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let server = server(|request, stream| {
        if request.starts_with("GET /models ") {
            response(stream, "200 OK", r#"{"data":[{"id":"ipc-model"}]}"#);
        } else {
            response(stream, "200 OK", "data: {\"model\":\"ipc-model\",\"choices\":[{\"delta\":{\"content\":\"原生\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\" IPC\"}}]}\n\ndata: {\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":2},\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n");
        }
    });
    let created = ipc(
        &window,
        "upsert_provider_profile",
        json!({"input": {
            "name": "IPC 本地模型", "kind": "本地模型", "protocol": "OpenAI Chat",
            "baseUrl": server.url(), "defaultModel": "test-model", "models": ["test-model"],
            "note": "IPC 个人备注", "apiKey": "ipc-test-token"
        }}),
    )
    .unwrap();
    let provider_id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["hasKey"], json!(true));
    assert!(!serde_json::to_string(&created)
        .unwrap()
        .contains("ipc-test-token"));
    ipc(&window, "set_active_provider", json!({"id": provider_id})).unwrap();
    assert_eq!(
        ipc(&window, "get_active_provider", json!({})).unwrap(),
        json!(provider_id)
    );
    let models = ipc(
        &window,
        "test_provider",
        json!({"id": provider_id, "realRequest": false}),
    )
    .unwrap();
    assert_eq!(models["kind"], json!("models"));
    assert_eq!(models["models"], json!(["ipc-model"]));
    let profiles = ipc(&window, "list_provider_profiles", json!({})).unwrap();
    assert_eq!(profiles[0]["note"], json!("IPC 个人备注"));

    let received = Arc::new(Mutex::new(Vec::new()));
    let listener_events = Arc::clone(&received);
    app.listen("backend://event", move |message| {
        let event: Value = serde_json::from_str(message.payload()).unwrap();
        if event["kind"] == "provider.chat_delta" {
            listener_events.lock().unwrap().push(event);
        }
    });
    let arguments = json!({
        "requestId": "ipc-chat-1", "task": "agent", "profileId": provider_id,
        "model": null, "tools": null,
        "messages": [{"role": "user", "content": "hello"}], "maxTokens": 64
    });
    let completed = ipc(&window, "route_provider_chat", arguments.clone()).unwrap();
    assert_eq!(completed["status"], json!("done"));
    assert_eq!(completed["output"], json!("原生 IPC"));
    assert_eq!(completed["usage"]["inputTokens"], json!(4));
    assert_eq!(completed["attempts"], json!(1));
    let deadline = Instant::now() + Duration::from_secs(5);
    while received.lock().unwrap().len() < 2 {
        assert!(Instant::now() < deadline, "IPC 没有收到两个原生增量");
        std::thread::sleep(Duration::from_millis(5));
    }
    let deltas = received.lock().unwrap();
    assert_eq!(deltas[0]["payload"]["text"], json!("原生"));
    assert_eq!(deltas[1]["payload"]["text"], json!(" IPC"));
    drop(deltas);
    let replay = ipc(&window, "route_provider_chat", arguments).unwrap();
    assert_eq!(replay["output"], json!("原生 IPC"));
    assert_eq!(server.request_count(), 2);
    let exported = ipc(&window, "export_provider_config", json!({})).unwrap();
    let events = state.store().unwrap().events_since(0).unwrap();
    for serialized in [
        serde_json::to_string(&exported).unwrap(),
        serde_json::to_string(&events).unwrap(),
    ] {
        assert!(!serialized.contains("ipc-test-token"));
        assert!(!serialized.contains("apiKey"));
        assert!(!serialized.contains("api_key"));
    }
    ipc(&window, "reset_application", json!({})).unwrap();
    assert_eq!(
        ipc(&window, "list_provider_profiles", json!({})).unwrap(),
        json!([])
    );
    assert!(state.credentials.get(&provider_id).unwrap().is_none());
    assert_eq!(
        ipc(
            &window,
            "get_provider_chat",
            json!({"requestId": "ipc-chat-1"})
        )
        .unwrap_err()["code"],
        json!("not_found")
    );
}

#[test]
fn provider_request_migration_adds_reasoning_without_losing_output() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE provider_requests (
            request_id TEXT PRIMARY KEY,
            provider_id INTEGER NOT NULL,
            model TEXT NOT NULL,
            status TEXT NOT NULL,
            output TEXT NOT NULL DEFAULT '',
            usage_json TEXT,
            finish_reason TEXT,
            error_code TEXT,
            error_message TEXT,
            attempts INTEGER NOT NULL DEFAULT 1,
            latency_ms INTEGER,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        INSERT INTO provider_requests (request_id, provider_id, model, status, output, created_at, updated_at)
        VALUES ('old-request', 1, 'old-model', 'done', '{\"ok\":true}', 'now', 'now');",
    )
    .unwrap();
    migrate(&conn).unwrap();
    let (output, reasoning) = conn
        .query_row(
            "SELECT output, reasoning FROM provider_requests WHERE request_id = 'old-request'",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .unwrap();
    assert_eq!(output, "{\"ok\":true}");
    assert!(reasoning.is_empty());
}

#[test]
fn ipc_tool_calls_are_persisted_and_can_be_read_back() {
    let (app, state) = setup();
    let server = server(|request, stream| {
        assert!(request.contains("\"tools\""));
        // 10#8：请求侧发送消毒名（点号 → 下划线）
        assert!(request.contains("memory_recall"));
        assert!(!request.contains("memory.recall"));
        response(stream, "200 OK", "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call-1\",\"type\":\"function\",\"function\":{\"name\":\"memory_recall\",\"arguments\":\"{\\\"key\\\":\"}}]}}]}\n\ndata: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"topic\\\"}\"}}]}}]}\n\ndata: {\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":3},\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n");
    });
    let profile = upsert(app.handle(), &state, input(&server.url())).unwrap();
    let window = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let result = ipc(
        &window,
        "route_provider_chat",
        json!({
            "requestId": "tool-call-1", "task": "agent", "profileId": profile.id,
            "model": null, "maxTokens": 64,
            "messages": [{"role": "user", "content": "读取学习偏好"}],
            "tools": [{"type": "function", "function": {"name": "memory.recall", "description": "读取已批准记忆", "parameters": {"type": "object"}}}],
        }),
    )
    .unwrap();
    assert_eq!(result["status"], json!("done"));
    assert_eq!(result["output"], json!(""));
    assert_eq!(result["toolCalls"][0]["id"], json!("call-1"));
    assert_eq!(result["toolCalls"][0]["name"], json!("memory.recall"));
    assert_eq!(
        result["toolCalls"][0]["arguments"],
        json!(r#"{"key":"topic"}"#)
    );
    assert_eq!(result["usage"]["inputTokens"], json!(7));
    let stored = ipc(
        &window,
        "get_provider_chat",
        json!({"requestId": "tool-call-1"}),
    )
    .unwrap();
    assert_eq!(stored["toolCalls"], result["toolCalls"]);
    assert_eq!(server.request_count(), 1);
}

fn routed_profile(
    app: &tauri::App<tauri::test::MockRuntime>,
    state: &ProviderState,
    name: &str,
    url: &str,
    default_model: &str,
    models: &[&str],
) -> ProviderProfile {
    upsert(
        app.handle(),
        state,
        ProfileInput {
            name: name.into(),
            default_model: default_model.into(),
            models: models.iter().map(|model| model.to_string()).collect(),
            ..input(url)
        },
    )
    .unwrap()
}

fn settings_with_mode(mode: &str) -> routing::RoutingSettings {
    routing::RoutingSettings {
        mode: mode.into(),
        routes: std::collections::BTreeMap::new(),
        aggregate_provider_ids: vec![],
        aggregate_default: None,
        ..Default::default()
    }
}

#[test]
fn task_routing_uses_actual_models_and_protects_referenced_profiles() {
    let (app, state) = setup();
    let server_a = server(|request, stream| {
        assert!(
            request.contains("\"model\":\"a-model\"")
                || request.contains("\"model\":\"test-model\"")
        );
        response(
            stream,
            "200 OK",
            "data: {\"choices\":[{\"delta\":{\"content\":\"A 真实输出\"}}]}\n\ndata: [DONE]\n\n",
        );
    });
    let server_b = server(|request, stream| {
        assert!(request.contains("\"model\":\"b-model\""));
        response(
            stream,
            "200 OK",
            "data: {\"choices\":[{\"delta\":{\"content\":\"B 真实输出\"}}]}\n\ndata: [DONE]\n\n",
        );
    });
    let a = routed_profile(&app, &state, "A", &server_a.url(), "a-model", &["a-model"]);
    let b = routed_profile(
        &app,
        &state,
        "B",
        &server_b.url(),
        "b-model",
        &["b-model", "shared"],
    );
    set_active(app.handle(), &state, &a.id).unwrap();
    let mut settings = settings_with_mode("routing");
    settings.routes.insert(
        "agent".into(),
        routing::RouteAssignment {
            provider_id: Some(b.id.clone()),
            model: Some("b-model".into()),
        },
    );
    settings.routes.insert(
        "plan".into(),
        routing::RouteAssignment {
            provider_id: Some(a.id.clone()),
            model: Some("a-model".into()),
        },
    );
    routing::save_settings(app.handle(), &state, settings.clone()).unwrap();
    let reopened = ProviderState::for_tests_at(&state.database_path);
    assert_eq!(routing::settings(&reopened).unwrap().mode, "routing");
    assert_eq!(routing::provider_for_task(&state, "agent").unwrap(), b.id);
    let agent = routing::stream_chat(
        app.handle(),
        &state,
        "route-agent-1",
        "agent",
        Some(&a.id),
        &messages("Agent"),
        64,
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(agent.provider_id, b.id);
    assert_eq!(agent.model, "b-model");
    assert_eq!(agent.output, "B 真实输出");
    let replay = routing::stream_chat(
        app.handle(),
        &state,
        "route-agent-1",
        "agent",
        Some(&a.id),
        &messages("Agent"),
        64,
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(replay.output, agent.output);
    assert_eq!(server_b.request_count(), 1);
    let plan = routing::stream_chat(
        app.handle(),
        &state,
        "route-plan-1",
        "plan",
        Some(&b.id),
        &messages("方案"),
        64,
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(plan.provider_id, a.id);
    assert_eq!(plan.model, "a-model");
    assert_eq!(server_a.request_count(), 1);
    let mut invalid = settings.clone();
    invalid.routes.insert(
        "agent".into(),
        routing::RouteAssignment {
            provider_id: Some(b.id.clone()),
            model: Some("missing".into()),
        },
    );
    assert_eq!(
        routing::save_settings(app.handle(), &state, invalid)
            .unwrap_err()
            .code,
        "invalid_route_model"
    );
    assert_eq!(
        upsert(
            app.handle(),
            &state,
            ProfileInput {
                id: Some(b.id.clone()),
                enabled: Some(false),
                api_key: None,
                ..input(&server_b.url())
            },
        )
        .unwrap_err()
        .code,
        "provider_in_use"
    );
    assert_eq!(
        delete(app.handle(), &state, &b.id).unwrap_err().code,
        "provider_in_use"
    );
    routing::save_settings(app.handle(), &state, settings_with_mode("direct")).unwrap();
    let direct = routing::stream_chat(
        app.handle(),
        &state,
        "route-direct-1",
        "agent",
        None,
        &messages("直连"),
        64,
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(direct.provider_id, a.id);
    assert_eq!(direct.model, "a-model");
    assert_eq!(server_a.request_count(), 2);
    let logs = routing::logs(&state).unwrap();
    assert_eq!(logs.len(), 3);
    assert!(logs.iter().any(|log| log.request_id == "route-agent-1"
        && log.provider_id.as_deref() == Some(b.id.as_str())));
    assert_eq!(export_config(&state).unwrap()["routing"]["mode"], "direct");
}

#[test]
fn aggregate_routes_by_model_without_failover() {
    let (app, state) = setup();
    let failing = server(|_request, stream| response(stream, "503 Service Unavailable", "{}"));
    let healthy = server(|request, stream| {
        assert!(request.contains("\"model\":\"b-model\""));
        response(
            stream,
            "200 OK",
            "data: {\"choices\":[{\"delta\":{\"content\":\"聚合 B 输出\"}}]}\n\ndata: [DONE]\n\n",
        );
    });
    let a = routed_profile(
        &app,
        &state,
        "故障 A",
        &failing.url(),
        "shared",
        &["shared"],
    );
    let b = routed_profile(
        &app,
        &state,
        "健康 B",
        &healthy.url(),
        "b-model",
        &["b-model"],
    );
    let mut settings = settings_with_mode("aggregate");
    settings.aggregate_provider_ids = vec![a.id.clone(), b.id.clone()];
    settings.aggregate_default = Some(a.id.clone());
    routing::save_settings(app.handle(), &state, settings).unwrap();
    let selected = routing::stream_chat(
        app.handle(),
        &state,
        "aggregate-b",
        "agent",
        None,
        &messages("选择模型"),
        64,
        Some("b-model"),
        None,
        false,
    )
    .unwrap();
    assert_eq!(selected.provider_id, b.id);
    assert_eq!(selected.output, "聚合 B 输出");
    assert_eq!(healthy.request_count(), 1);
    let failed = routing::stream_chat(
        app.handle(),
        &state,
        "aggregate-default",
        "agent",
        None,
        &messages("默认模型"),
        64,
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(failed.status, "failed");
    assert_eq!(failed.provider_id, a.id);
    assert_eq!(failing.request_count(), 3);
    assert_eq!(healthy.request_count(), 1);
    assert_eq!(
        routing::stream_chat(
            app.handle(),
            &state,
            "aggregate-missing",
            "agent",
            None,
            &messages("未知模型"),
            64,
            Some("missing"),
            None,
            false,
        )
        .unwrap_err()
        .code,
        "aggregate_model_unavailable"
    );
    let mut invalid = settings_with_mode("aggregate");
    invalid.aggregate_provider_ids = vec![a.id.clone(), b.id.clone()];
    assert_eq!(
        routing::save_settings(app.handle(), &state, invalid)
            .unwrap_err()
            .code,
        "aggregate_default_required"
    );
    assert!(routing::provider_in_use(&state, &b.id).unwrap());
    assert_eq!(
        delete(app.handle(), &state, &b.id).unwrap_err().code,
        "provider_in_use"
    );
    assert_eq!(routing::logs(&state).unwrap().len(), 2);
}

#[test]
fn ipc_routing_commands_save_configuration_and_return_real_output() {
    let (app, _state) = setup();
    let server = server(|request, stream| {
        assert!(request.contains("\"model\":\"ipc-route-model\""));
        response(stream, "200 OK", "data: {\"choices\":[{\"delta\":{\"content\":\"路由 IPC 输出\"}}]}\n\ndata: {\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":3},\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n");
    });
    let window = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let created = ipc(
        &window,
        "upsert_provider_profile",
        json!({"input": {"name": "路由 IPC", "kind": "本地模型", "protocol": "OpenAI Chat", "baseUrl": server.url(), "defaultModel": "ipc-route-model", "models": ["ipc-route-model"], "apiKey": "route-ipc-token"}}),
    )
    .unwrap();
    let id = created["id"].as_str().unwrap().to_string();
    ipc(&window, "set_active_provider", json!({"id": id})).unwrap();
    let saved = ipc(
        &window,
        "save_routing_settings",
        json!({"settings": {"mode": "routing", "routes": {"agent": {"providerId": id, "model": "ipc-route-model"}}, "aggregateProviderIds": [], "aggregateDefault": null}}),
    )
    .unwrap();
    assert_eq!(saved["mode"], "routing");
    let received = Arc::new(Mutex::new(Vec::new()));
    let listener_events = Arc::clone(&received);
    app.listen("backend://event", move |message| {
        let event: Value = serde_json::from_str(message.payload()).unwrap();
        if event["kind"] == "provider.route_started" {
            listener_events.lock().unwrap().push(event);
        }
    });
    let result = ipc(
        &window,
        "route_provider_chat",
        json!({"requestId": "ipc-route-1", "task": "agent", "profileId": null, "model": null, "messages": [{"role": "user", "content": "验证真实路由"}], "maxTokens": 64}),
    )
    .unwrap();
    assert_eq!(result["providerId"], id);
    assert_eq!(result["model"], "ipc-route-model");
    assert_eq!(result["output"], "路由 IPC 输出");
    assert_eq!(result["usage"]["outputTokens"], 3);
    let settings = ipc(&window, "get_routing_settings", json!({})).unwrap();
    assert_eq!(settings["routes"]["agent"]["model"], "ipc-route-model");
    let logs = ipc(&window, "list_provider_route_logs", json!({})).unwrap();
    assert_eq!(logs[0]["requestId"], "ipc-route-1");
    assert_eq!(logs[0]["status"], "done");
    let deadline = Instant::now() + Duration::from_secs(5);
    while received.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(received.lock().unwrap()[0]["payload"]["providerId"], id);
    assert!(!serde_json::to_string(&logs)
        .unwrap()
        .contains("route-ipc-token"));
    ipc(&window, "reset_application", json!({})).unwrap();
    assert_eq!(
        ipc(&window, "list_provider_route_logs", json!({})).unwrap(),
        json!([])
    );
    assert_eq!(
        ipc(&window, "get_routing_settings", json!({})).unwrap()["mode"],
        "direct"
    );
}

#[test]
fn route_recovery_preserves_an_already_completed_upstream_result() {
    let (app, state) = setup();
    let server = server(|_request, stream| {
        response(stream, "200 OK", "data: {\"choices\":[{\"delta\":{\"content\":\"已完成的路由输出\"}}]}\n\ndata: [DONE]\n\n");
    });
    let profile = routed_profile(
        &app,
        &state,
        "恢复测试",
        &server.url(),
        "test-model",
        &["test-model"],
    );
    set_active(app.handle(), &state, &profile.id).unwrap();
    let completed = routing::stream_chat(
        app.handle(),
        &state,
        "route-recovery-1",
        "agent",
        None,
        &messages("恢复"),
        64,
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(completed.status, "done");
    let store = state.store().unwrap();
    store
        .conn
        .execute(
            "UPDATE provider_route_runs SET status = 'running' WHERE request_id = 'route-recovery-1'",
            [],
        )
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE provider_route_attempts SET status = 'running' WHERE request_id = 'route-recovery-1'",
            [],
        )
        .unwrap();
    drop(store);
    routing::recover(app.handle(), &state).unwrap();
    let logs = routing::logs(&state).unwrap();
    assert_eq!(logs[0].status, "done");
    assert!(logs[0].error.is_none());
    assert_eq!(server.request_count(), 1);
}

#[test]
fn failover_retries_switches_and_replays_the_actual_upstream() {
    let (app, state) = setup();
    let failing = server(|_request, stream| response(stream, "503 Service Unavailable", "{}"));
    let healthy = server(|request, stream| {
        assert!(request.contains("\"model\":\"backup-model\""));
        response(stream, "200 OK", "data: {\"choices\":[{\"delta\":{\"content\":\"备份上游真实输出\"}}]}\n\ndata: {\"usage\":{\"prompt_tokens\":11,\"completion_tokens\":7},\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n");
    });
    let a = routed_profile(
        &app,
        &state,
        "主上游",
        &failing.url(),
        "shared",
        &["shared"],
    );
    let b = routed_profile(
        &app,
        &state,
        "备份上游",
        &healthy.url(),
        "backup-model",
        &["backup-model"],
    );
    set_active(app.handle(), &state, &a.id).unwrap();
    let mut settings = settings_with_mode("routing");
    settings.routes.insert(
        "agent".into(),
        routing::RouteAssignment {
            provider_id: Some(a.id.clone()),
            model: Some("shared".into()),
        },
    );
    settings.failover = vec![b.id.clone()];
    settings.circuit.retries = 1;
    settings.circuit.timeout = 5;
    routing::save_settings(app.handle(), &state, settings).unwrap();
    let result = routing::stream_chat(
        app.handle(),
        &state,
        "route-failover-1",
        "agent",
        Some(&a.id),
        &messages("测试故障转移"),
        64,
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(result.status, "done");
    assert_eq!(result.provider_id, b.id);
    assert_eq!(result.model, "backup-model");
    assert_eq!(result.output, "备份上游真实输出");
    assert_eq!(result.request_id, "route-failover-1");
    assert_eq!(failing.request_count(), 2);
    assert_eq!(healthy.request_count(), 1);
    let fetched = get_chat(&state, "route-failover-1").unwrap();
    assert_eq!(fetched.provider_id, b.id);
    assert_eq!(fetched.output, "备份上游真实输出");
    assert_eq!(fetched.request_id, "route-failover-1");
    assert_eq!(fetched.usage.unwrap().output_tokens, Some(7));
    let replay = routing::stream_chat(
        app.handle(),
        &state,
        "route-failover-1",
        "agent",
        Some(&a.id),
        &messages("测试故障转移"),
        64,
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(replay.output, "备份上游真实输出");
    assert_eq!(failing.request_count(), 2);
    assert_eq!(healthy.request_count(), 1);
    let logs = routing::logs(&state).unwrap();
    assert_eq!(logs[0].attempts.len(), 2);
    assert_eq!(logs[0].attempts[0].status, "failed");
    assert_eq!(
        logs[0].attempts[0].upstream_request_id.as_deref(),
        Some("route-failover-1")
    );
    assert_eq!(logs[0].attempts[1].status, "done");
    assert_eq!(
        logs[0].attempts[1].upstream_request_id.as_deref(),
        Some("route-failover-1-f1")
    );
    let circuits = routing::circuits(&state).unwrap();
    let primary = circuits
        .iter()
        .find(|circuit| circuit.provider_id == a.id)
        .unwrap();
    assert_eq!(primary.state, "closed");
    assert_eq!(primary.failures, 1);
}

#[test]
fn circuit_skips_open_providers_recovers_half_open_and_reports_no_available_upstream() {
    let (app, state) = setup();
    let failing = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let primary_failing = Arc::clone(&failing);
    let primary_server = server(move |request, stream| {
        assert!(request.contains("shared"));
        if primary_failing.load(std::sync::atomic::Ordering::Acquire) {
            response(stream, "503 Service Unavailable", "{}");
        } else {
            response(stream, "200 OK", "data: {\"choices\":[{\"delta\":{\"content\":\"主上游恢复输出\"}}]}\n\ndata: [DONE]\n\n");
        }
    });
    let backup_server = server(|_request, stream| {
        response(
            stream,
            "200 OK",
            "data: {\"choices\":[{\"delta\":{\"content\":\"备份输出\"}}]}\n\ndata: [DONE]\n\n",
        );
    });
    let a = routed_profile(
        &app,
        &state,
        "主上游",
        &primary_server.url(),
        "shared",
        &["shared"],
    );
    let b = routed_profile(
        &app,
        &state,
        "备份上游",
        &backup_server.url(),
        "backup",
        &["backup"],
    );
    set_active(app.handle(), &state, &a.id).unwrap();
    let mut settings = settings_with_mode("routing");
    settings.failover = vec![b.id.clone()];
    settings.circuit.failures = 1;
    settings.circuit.cooldown = 10;
    settings.circuit.timeout = 5;
    settings.circuit.retries = 0;
    routing::save_settings(app.handle(), &state, settings).unwrap();
    let first = routing::stream_chat(
        app.handle(),
        &state,
        "circuit-first",
        "agent",
        Some(&a.id),
        &messages("第一次失败"),
        64,
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(first.provider_id, b.id);
    assert_eq!(primary_server.request_count(), 1);
    assert_eq!(backup_server.request_count(), 1);
    let second = routing::stream_chat(
        app.handle(),
        &state,
        "circuit-second",
        "agent",
        Some(&a.id),
        &messages("冷却期"),
        64,
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(second.provider_id, b.id);
    assert_eq!(primary_server.request_count(), 1);
    assert_eq!(backup_server.request_count(), 2);
    let logs = routing::logs(&state).unwrap();
    assert_eq!(logs[0].request_id, "circuit-second");
    assert_eq!(logs[0].attempts[0].status, "circuit_open");
    assert!(logs[0].attempts[0].upstream_request_id.is_none());
    let store = state.store().unwrap();
    store
        .conn
        .execute(
            "INSERT INTO provider_circuits (provider_id, state, failures, opened_at) VALUES (?1, 'open', 1, ?2) ON CONFLICT(provider_id) DO UPDATE SET state = 'open', failures = 1, opened_at = excluded.opened_at",
            params![numeric_id(&b.id).unwrap(), now().unwrap()],
        )
        .unwrap();
    drop(store);
    let unavailable = routing::stream_chat(
        app.handle(),
        &state,
        "circuit-all-open",
        "agent",
        Some(&a.id),
        &messages("全部熔断"),
        64,
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(unavailable.status, "failed");
    assert_eq!(unavailable.error.unwrap().code, "all_providers_unavailable");
    assert!(unavailable.provider_id.is_empty());
    assert_eq!(primary_server.request_count(), 1);
    assert_eq!(backup_server.request_count(), 2);
    assert_eq!(
        get_chat(&state, "circuit-all-open")
            .unwrap()
            .error
            .unwrap()
            .code,
        "all_providers_unavailable"
    );
    let store = state.store().unwrap();
    store
        .conn
        .execute(
            "UPDATE provider_circuits SET opened_at = '2000-01-01T00:00:00Z' WHERE provider_id = ?1",
            params![numeric_id(&a.id).unwrap()],
        )
        .unwrap();
    drop(store);
    failing.store(false, std::sync::atomic::Ordering::Release);
    let recovered = routing::stream_chat(
        app.handle(),
        &state,
        "circuit-half-open",
        "agent",
        Some(&a.id),
        &messages("半开恢复"),
        64,
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(recovered.status, "done");
    assert_eq!(recovered.provider_id, a.id);
    assert_eq!(recovered.output, "主上游恢复输出");
    assert_eq!(primary_server.request_count(), 2);
    assert_eq!(backup_server.request_count(), 2);
    let circuits = routing::circuits(&state).unwrap();
    let primary = circuits
        .iter()
        .find(|circuit| circuit.provider_id == a.id)
        .unwrap();
    assert_eq!(primary.state, "closed");
    assert_eq!(primary.failures, 0);
    // 130#2：全候选熔断的缓存失败（终态 failed 且 attempt=1 无上游）在同 id
    // 重试时不再被当幂等结果返回——熔断冷却后同 id 重试真正发起路由。
    // 主上游已随半开成功闭合、备份仍 open，重试应直连主上游拿到真实输出
    let retried = routing::stream_chat(
        app.handle(),
        &state,
        "circuit-all-open",
        "agent",
        Some(&a.id),
        &messages("同 id 冷却后重试"),
        64,
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(retried.status, "done");
    assert_eq!(retried.provider_id, a.id);
    assert_eq!(retried.output, "主上游恢复输出");
    assert_eq!(primary_server.request_count(), 3);
    assert_eq!(backup_server.request_count(), 2);
}

#[test]
fn partial_output_is_not_replayed_and_route_cancellation_does_not_fail_over() {
    let (app, state) = setup();
    let partial = server(|_request, stream| {
        response(
            stream,
            "200 OK",
            "data: {\"choices\":[{\"delta\":{\"content\":\"不能重复的部分输出\"}}]}\n\n",
        );
    });
    let backup = server(|_request, stream| {
        response(
            stream,
            "200 OK",
            "data: {\"choices\":[{\"delta\":{\"content\":\"不应切换\"}}]}\n\ndata: [DONE]\n\n",
        );
    });
    let a = routed_profile(
        &app,
        &state,
        "主上游",
        &partial.url(),
        "shared",
        &["shared"],
    );
    let b = routed_profile(
        &app,
        &state,
        "备份上游",
        &backup.url(),
        "backup",
        &["backup"],
    );
    set_active(app.handle(), &state, &a.id).unwrap();
    let mut settings = settings_with_mode("routing");
    settings.failover = vec![b.id.clone()];
    settings.circuit.failures = 1;
    settings.circuit.retries = 0;
    settings.circuit.timeout = 5;
    routing::save_settings(app.handle(), &state, settings.clone()).unwrap();
    let result = routing::stream_chat(
        app.handle(),
        &state,
        "route-partial",
        "agent",
        Some(&a.id),
        &messages("部分输出"),
        64,
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(result.status, "failed");
    assert_eq!(result.output, "不能重复的部分输出");
    assert_eq!(result.provider_id, a.id);
    assert_eq!(backup.request_count(), 0);
    settings.circuit.retries = 2;
    routing::save_settings(app.handle(), &state, settings).unwrap();
    let reasoning_server = server(|_request, stream| {
        response(
            stream,
            "200 OK",
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"不能重复的推理片段\"}}]}\n\n",
        );
    });
    let reasoning_profile = routed_profile(
        &app,
        &state,
        "推理上游",
        &reasoning_server.url(),
        "shared",
        &["shared"],
    );
    let reasoning = routing::stream_chat(
        app.handle(),
        &state,
        "route-reasoning-only",
        "agent",
        Some(&reasoning_profile.id),
        &messages("推理中断"),
        64,
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(reasoning.status, "failed");
    assert!(reasoning.output.is_empty());
    assert_eq!(reasoning.reasoning, "不能重复的推理片段");
    assert_eq!(reasoning.attempts, 1);
    assert_eq!(reasoning_server.request_count(), 1);
    assert_eq!(backup.request_count(), 0);
    let store = state.store().unwrap();
    store
        .conn
        .execute(
            "UPDATE provider_circuits SET state = 'closed', failures = 0, opened_at = NULL WHERE provider_id = ?1",
            params![numeric_id(&a.id).unwrap()],
        )
        .unwrap();
    drop(store);
    let release = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let server_release = Arc::clone(&release);
    let waiting = server(move |_request, stream| {
        start_stream(stream);
        std::io::Write::write_all(
            stream,
            "data: {\"choices\":[{\"delta\":{\"content\":\"取消前的文本\"}}]}\n\n".as_bytes(),
        )
        .unwrap();
        std::io::Write::flush(stream).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !server_release.load(std::sync::atomic::Ordering::Acquire) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = std::io::Write::write_all(stream, b"data: [DONE]\n\n");
    });
    let cancelling = routed_profile(
        &app,
        &state,
        "可取消上游",
        &waiting.url(),
        "shared",
        &["shared"],
    );
    let worker_app = app.handle().clone();
    let worker_state = state.shared();
    let worker = std::thread::spawn(move || {
        routing::stream_chat(
            &worker_app,
            &worker_state,
            "route-cancel-stream",
            "agent",
            Some(&cancelling.id),
            &messages("取消"),
            64,
            None,
            None,
            false,
        )
    });
    wait_for_output(&state, "route-cancel-stream");
    cancel_chat_with_app(app.handle(), &state, "route-cancel-stream").unwrap();
    release.store(true, std::sync::atomic::Ordering::Release);
    let cancelled = worker.join().unwrap().unwrap();
    assert_eq!(cancelled.status, "cancelled");
    assert_eq!(cancelled.output, "取消前的文本");
    assert_eq!(backup.request_count(), 0);
    let logs = routing::logs(&state).unwrap();
    assert_eq!(logs[0].status, "cancelled");
    assert_eq!(logs[0].attempts[0].status, "cancelled");
    stop_chats(&state).unwrap();
}

#[test]
fn route_attempt_migration_preserves_history_and_allows_circuit_skips() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE provider_route_runs (
            request_id TEXT PRIMARY KEY, task TEXT NOT NULL, mode TEXT NOT NULL, status TEXT NOT NULL,
            provider_id INTEGER, model TEXT, error_code TEXT, error_message TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
        );
        CREATE TABLE provider_route_attempts (
            request_id TEXT NOT NULL REFERENCES provider_route_runs(request_id) ON DELETE CASCADE,
            attempt INTEGER NOT NULL, provider_id INTEGER NOT NULL, model TEXT NOT NULL,
            upstream_request_id TEXT NOT NULL UNIQUE, status TEXT NOT NULL, latency_ms INTEGER,
            error_code TEXT, error_message TEXT, created_at TEXT NOT NULL, PRIMARY KEY(request_id, attempt)
        );
        INSERT INTO provider_route_runs VALUES ('old-route', 'agent', 'direct', 'done', 1, 'model', NULL, NULL, 'now', 'now');
        INSERT INTO provider_route_attempts VALUES ('old-route', 1, 1, 'model', 'old-route', 'done', 1, NULL, NULL, 'now');",
    )
    .unwrap();
    routing::migrate(&conn).unwrap();
    let nullable: bool = conn
        .query_row(
            "SELECT NOT [notnull] FROM pragma_table_info('provider_route_attempts') WHERE name = 'upstream_request_id'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(nullable);
    conn.execute(
        "INSERT INTO provider_route_attempts (request_id, attempt, provider_id, model, upstream_request_id, status, created_at) VALUES ('old-route', 2, 1, 'model', NULL, 'circuit_open', 'now')",
        [],
    )
    .unwrap();
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM provider_route_attempts", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 2);
    let old: String = conn
        .query_row(
            "SELECT upstream_request_id FROM provider_route_attempts WHERE attempt = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(old, "old-route");
}

#[test]
fn ipc_failover_returns_the_backup_result_and_real_circuit_state() {
    let (app, _state) = setup();
    let failing = server(|_request, stream| response(stream, "503 Service Unavailable", "{}"));
    let healthy = server(|request, stream| {
        assert!(request.contains("\"model\":\"backup-model\""));
        response(
            stream,
            "200 OK",
            "data: {\"choices\":[{\"delta\":{\"content\":\"IPC 备份输出\"}}]}\n\ndata: [DONE]\n\n",
        );
    });
    let window = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let create = |name: &str, url: String, model: &str| {
        ipc(
            &window,
            "upsert_provider_profile",
            json!({"input": {"name": name, "kind": "本地模型", "protocol": "OpenAI Chat", "baseUrl": url, "defaultModel": model, "models": [model], "apiKey": "ipc-failover-token"}}),
        )
        .unwrap()
    };
    let primary = create("主上游", failing.url(), "shared");
    let backup = create("备份上游", healthy.url(), "backup-model");
    let primary_id = primary["id"].as_str().unwrap().to_string();
    let backup_id = backup["id"].as_str().unwrap().to_string();
    ipc(&window, "set_active_provider", json!({"id": primary_id})).unwrap();
    let saved = ipc(
        &window,
        "save_routing_settings",
        json!({"settings": {
            "mode": "routing",
            "routes": {"agent": {"providerId": primary_id, "model": "shared"}},
            "aggregateProviderIds": [], "aggregateDefault": null,
            "failover": [backup_id],
            "circuit": {"failures": 1, "cooldown": 60, "timeout": 5, "retries": 0}
        }}),
    )
    .unwrap();
    assert_eq!(saved["circuit"]["retries"], 0);
    let result = ipc(
        &window,
        "route_provider_chat",
        json!({"requestId": "ipc-failover-1", "task": "agent", "profileId": primary_id, "model": null, "messages": [{"role": "user", "content": "真实故障转移"}], "maxTokens": 64}),
    )
    .unwrap();
    assert_eq!(result["requestId"], "ipc-failover-1");
    assert_eq!(result["providerId"], backup_id);
    assert_eq!(result["model"], "backup-model");
    assert_eq!(result["output"], "IPC 备份输出");
    assert_eq!(failing.request_count(), 1);
    assert_eq!(healthy.request_count(), 1);
    let logs = ipc(&window, "list_provider_route_logs", json!({})).unwrap();
    assert_eq!(logs[0]["attempts"].as_array().unwrap().len(), 2);
    assert_eq!(logs[0]["attempts"][0]["status"], "failed");
    assert_eq!(
        logs[0]["attempts"][0]["upstreamRequestId"],
        "ipc-failover-1"
    );
    assert_eq!(logs[0]["attempts"][1]["status"], "done");
    assert_eq!(
        logs[0]["attempts"][1]["upstreamRequestId"],
        "ipc-failover-1-f1"
    );
    let circuits = ipc(&window, "list_provider_circuits", json!({})).unwrap();
    let primary_circuit = circuits
        .as_array()
        .unwrap()
        .iter()
        .find(|circuit| circuit["providerId"] == primary_id)
        .unwrap();
    assert_eq!(primary_circuit["state"], "open");
    assert_eq!(primary_circuit["failures"], 1);
    assert!(!serde_json::to_string(&logs)
        .unwrap()
        .contains("ipc-failover-token"));
}

#[test]
fn credential_backend_failure_aborts_upsert_before_database_commit() {
    // 12#15：系统密钥库真实故障（keyring 写失败）此前零覆盖——
    // 注入失败后档案更新必须在数据库提交前中止，旧凭据保持不变
    let (app, state) = setup();
    let saved = upsert(app.handle(), &state, input("http://127.0.0.1:8000/v1")).unwrap();
    super::MemoryCredentials::fail_next_write();
    let error = upsert(
        app.handle(),
        &state,
        ProfileInput {
            id: Some(saved.id.clone()),
            name: "不应落库".into(),
            api_key: Some("replacement-token".into()),
            ..input("http://127.0.0.1:8000/v1")
        },
    )
    .unwrap_err();
    assert_eq!(error.code, "credential_error");
    assert_eq!(get(&state, &saved.id).unwrap().name, "本地测试");
    assert_eq!(
        state.credentials.get(&saved.id).unwrap().unwrap().as_str(),
        "unit-test-token"
    );
}

/// 系统密钥库探针守卫（12#16）：断言 panic 也在 Drop 里清理，
/// 不在宿主凭据库残留 probe-* 条目。
struct ProbeGuard {
    id: String,
}

impl Drop for ProbeGuard {
    fn drop(&mut self) {
        let _ = SystemCredentials.delete(&self.id);
    }
}

#[test]
fn production_credential_store_persists_across_entries() {
    // Same regression guard as the security module: provider API keys must
    // survive across Entry instances in the real system credential store.
    // 12#16：无密钥库环境（部分 CI 容器）跳过而不是失败。
    let id = format!("probe-{}", crate::backend::random::token("").unwrap());
    let backend = SystemCredentials;
    if backend.set(&id, "probe-value").is_err() {
        eprintln!("skipped: 宿主环境没有可用系统密钥库");
        // 26#1：跳过状态对齐 security 域探针（本域不重复置 RAN）
        crate::backend::security::tests::KEYRING_PROBE_SKIPPED
            .store(true, std::sync::atomic::Ordering::Release);
        return;
    }
    crate::backend::security::tests::KEYRING_PROBE_RAN
        .store(true, std::sync::atomic::Ordering::Release);
    let _guard = ProbeGuard { id: id.clone() };
    assert_eq!(
        backend
            .get(&id)
            .unwrap()
            .as_ref()
            .map(|value| value.as_str()),
        Some("probe-value"),
        "credential store does not persist across entries"
    );
    drop(_guard);
    assert!(backend.get(&id).unwrap().is_none());
}

#[test]
fn ipc_deep_link_import_creates_profile_and_delete_guards_active() {
    let (app, state) = setup();
    let window = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    // 非 deeptutor://provider 的链接在 IPC 参数层直接拒绝
    let bad = ipc(
        &window,
        "import_provider_deep_link",
        json!({"link": "https://example.com/import"}),
    )
    .unwrap_err();
    assert_eq!(bad["code"], "invalid_deep_link");
    let first = ipc(
        &window,
        "import_provider_deep_link",
        json!({"link": "deeptutor://provider?name=DeepLink%E5%AF%BC%E5%85%A5&baseUrl=http://127.0.0.1:9/v1/&protocol=OpenAI%20Chat&model=imported-model"}),
    )
    .unwrap();
    let first_id = first["id"].as_str().unwrap().to_string();
    assert_eq!(first["protocol"], "OpenAI Chat");
    assert_eq!(first["defaultModel"], "imported-model");
    let second = ipc(
        &window,
        "import_provider_deep_link",
        json!({"link": "deeptutor://provider?name=%E5%A4%87%E7%94%A8%E6%A1%A3%E6%A1%88&baseUrl=http://127.0.0.1:10/v1/&model=backup-model"}),
    )
    .unwrap();
    let second_id = second["id"].as_str().unwrap().to_string();
    assert_ne!(first_id, second_id);
    // 活动供应商删除必须被 provider_in_use 拦截
    ipc(&window, "set_active_provider", json!({"id": first_id})).unwrap();
    let guarded = ipc(&window, "delete_provider_profile", json!({"id": first_id})).unwrap_err();
    assert_eq!(guarded["code"], "provider_in_use");
    // 非活动档案删除成功且真实落库
    ipc(&window, "delete_provider_profile", json!({"id": second_id})).unwrap();
    let remaining = ipc(&window, "list_provider_profiles", json!({})).unwrap();
    let ids: Vec<&str> = remaining
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|profile| profile["id"].as_str())
        .collect();
    assert_eq!(ids, vec![first_id.as_str()]);
    let missing = ipc(&window, "delete_provider_profile", json!({"id": second_id})).unwrap_err();
    assert_eq!(missing["code"], "not_found");
    let store = state.store().unwrap();
    let count: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM provider_profiles WHERE id = ?1",
            params![numeric_id(&second_id).unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn cr_only_line_terminators_are_accepted() {
    // 55#6：SSE 规范允许裸 CR 行终止——原先只按 \n 切行，CR-only 代理的
    // 整个 body 滞留 pending，EOF 分支当一行解析必然 JSON 失败
    use std::io::Write as _;
    let (app, state) = setup();
    let server = server(|_, stream| {
        start_stream(stream);
        let _ = stream.write_all(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"cr\"}}]}\r\
              data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\r\
              data: [DONE]\r",
        );
    });
    let saved = upsert(app.handle(), &state, input(&server.url())).unwrap();
    let request = stream_chat(
        app.handle(),
        &state,
        "chat-cr",
        &saved.id,
        &messages("hello"),
        8,
    )
    .unwrap();
    assert_eq!(request.status, "done");
    assert_eq!(request.output, "crok");
}

#[test]
fn newline_flood_hits_idle_byte_budget() {
    // 55#1：换行洪泛不再 O(N²) memmove（游标消化），且累计 1MB 零产出
    // 字节后按类型化错误终止——空行不计入文本上限，旧实现仅能靠取消退出
    use std::io::Write as _;
    let (app, state) = setup();
    let server = server(|_, stream| {
        start_stream(stream);
        let flood = "\n".repeat(1024 * 1024 + 4096);
        let _ = stream.write_all(flood.as_bytes());
    });
    let saved = upsert(app.handle(), &state, input(&server.url())).unwrap();
    let request = stream_chat(
        app.handle(),
        &state,
        "chat-flood",
        &saved.id,
        &messages("hello"),
        8,
    )
    .unwrap();
    assert_eq!(request.status, "failed");
    assert_eq!(request.error.unwrap().code, "invalid_response");
    assert_eq!(request.output, "");
}

#[test]
fn disconnect_before_any_event_is_endpoint_unreachable() {
    // 55#5：零事件即断的首连接毛刺按网络中断归类（可重试/可故障转移），
    // 不再是不重试也不切换上游的 invalid_response
    let (app, state) = setup();
    let server = server(|_, stream| {
        start_stream(stream);
        // 不发送任何事件即关闭连接
    });
    let saved = upsert(app.handle(), &state, input(&server.url())).unwrap();
    let request = stream_chat(
        app.handle(),
        &state,
        "chat-drop",
        &saved.id,
        &messages("hello"),
        8,
    )
    .unwrap();
    assert_eq!(request.status, "failed");
    assert_eq!(request.error.unwrap().code, "endpoint_unreachable");
    assert_eq!(request.output, "");
}

#[test]
fn first_enabled_profile_becomes_active_without_an_extra_setup_step() {
    let (app, state) = setup();
    assert_eq!(active(&state).unwrap(), None);
    let first = upsert(app.handle(), &state, input("http://127.0.0.1:1")).unwrap();
    assert_eq!(active(&state).unwrap().as_deref(), Some(first.id.as_str()));
    let second = upsert(app.handle(), &state, input("http://127.0.0.1:2")).unwrap();
    assert_eq!(active(&state).unwrap().as_deref(), Some(first.id.as_str()));
    assert_ne!(first.id, second.id);
}

#[test]
fn route_cancellation_wins_a_late_success_terminal() {
    let (app, state) = setup();
    let timestamp = now().unwrap();
    let store = state.store().unwrap();
    store.conn.execute(
        "INSERT INTO provider_route_runs (request_id, task, mode, status, provider_id, model, created_at, updated_at) VALUES ('route-late-cancel', 'agent', 'routing', 'cancelling', 1, 'test-model', ?1, ?1)",
        params![timestamp],
    ).unwrap();
    let before = store.latest_event_id().unwrap();
    drop(store);
    let returned = routing::finish(
        app.handle(),
        &state,
        "route-late-cancel",
        &ProviderRequest {
            request_id: "route-late-cancel".into(),
            provider_id: "p1".into(),
            model: "test-model".into(),
            status: "done".into(),
            output: "已产生文本".into(),
            reasoning: String::new(),
            tool_calls: vec![],
            usage: None,
            finish_reason: Some("stop".into()),
            error: None,
            attempts: 1,
            latency_ms: Some(1),
            created_at: timestamp.clone(),
            updated_at: timestamp,
        },
    )
    .unwrap();
    assert_eq!(returned.status, "cancelled");
    let store = state.store().unwrap();
    let status: String = store
        .conn
        .query_row(
            "SELECT status FROM provider_route_runs WHERE request_id = 'route-late-cancel'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(status, "cancelled");
    let events = store.events_since(before).unwrap().events;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, "provider.route_cancelled");
}

/// P-092：取消优先于迟到的失败——路由行已置 cancelling 时，预流阶段的失败
/// （预算超限、凭据缺失、begin_chat 失败）不得把终态覆写为 failed，
/// 否则取消被吞、上层按失败而非取消收尾
#[test]
fn late_failure_after_cancel_request_keeps_the_cancelled_terminal() {
    let (app, state) = setup();
    let timestamp = now().unwrap();
    let store = state.store().unwrap();
    store
        .conn
        .execute(
            "INSERT INTO provider_route_runs (request_id, task, mode, status, provider_id, model, created_at, updated_at) VALUES ('route-cancel-then-fail', 'agent', 'routing', 'cancelling', 1, 'test-model', ?1, ?1)",
            params![timestamp],
        )
        .unwrap();
    let before = store.latest_event_id().unwrap();
    drop(store);
    routing::finish_error(
        app.handle(),
        &state,
        "route-cancel-then-fail",
        &BackendError::new("budget_exceeded", "预算超限"),
    )
    .unwrap();
    let store = state.store().unwrap();
    let (status, code): (String, Option<String>) = store
        .conn
        .query_row(
            "SELECT status, error_code FROM provider_route_runs WHERE request_id = 'route-cancel-then-fail'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(status, "cancelled");
    assert_eq!(code.as_deref(), Some("cancelled"));
    let events = store.events_since(before).unwrap().events;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, "provider.route_cancelled");
}

/// P-019：请求异常路径的终态收尾——provider_requests 与 provider_route_runs
/// 两张表的 running 行一并翻终态。原先只有 panic 路径收尾 provider_requests，
/// 路由行无任何收尾：行永久悬挂（本会话内 get_provider_chat 恒为「运行中」、
/// 同 id 重试被幂等短路），故障转移日志页永远显示「运行中」。
#[test]
fn abnormal_exit_closes_the_request_and_route_rows() {
    let (app, state) = setup();
    let timestamp = now().unwrap();
    let store = state.store().unwrap();
    store
        .conn
        .execute(
            "INSERT INTO provider_requests (request_id, provider_id, model, status, output, attempts, created_at, updated_at) VALUES ('practice-grade-1-1', 1, 'test-model', 'running', '', 1, ?1, ?1)",
            params![timestamp],
        )
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO provider_route_runs (request_id, task, mode, status, provider_id, model, created_at, updated_at) VALUES ('practice-grade-1-1', 'practice', 'routing', 'running', 1, 'test-model', ?1, ?1)",
            params![timestamp],
        )
        .unwrap();
    let before = store.latest_event_id().unwrap();
    drop(store);
    fail_chat_incomplete(
        app.handle(),
        &state,
        "practice-grade-1-1",
        "failed",
        &BackendError::new("provider_error", "上游中断"),
    )
    .unwrap();
    let store = state.store().unwrap();
    let request_status: String = store
        .conn
        .query_row(
            "SELECT status FROM provider_requests WHERE request_id = 'practice-grade-1-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let route_status: String = store
        .conn
        .query_row(
            "SELECT status FROM provider_route_runs WHERE request_id = 'practice-grade-1-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(request_status, "failed", "请求行不得停留在 running");
    assert_eq!(route_status, "failed", "路由行不得停留在 running");
    let events = store.events_since(before).unwrap().events;
    let kinds: Vec<&str> = events.iter().map(|event| event.kind.as_str()).collect();
    assert!(kinds.contains(&"provider.chat_failed"), "{kinds:?}");
    assert!(kinds.contains(&"provider.route_failed"), "{kinds:?}");
    drop(store);
    // 收尾幂等：重复收尾不改写已落终态的行，也不再发事件
    fail_chat_incomplete(
        app.handle(),
        &state,
        "practice-grade-1-1",
        "failed",
        &BackendError::new("provider_error", "上游中断"),
    )
    .unwrap();
    let store = state.store().unwrap();
    let request_status: String = store
        .conn
        .query_row(
            "SELECT status FROM provider_requests WHERE request_id = 'practice-grade-1-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(request_status, "failed");
    let events = store.events_since(before).unwrap().events;
    assert_eq!(events.len(), 2, "重复收尾不得重复发事件：{events:?}");
}

/// P-019：panic 兜底路径同样收尾两张表——原先只翻 provider_requests，
/// 路由行无终态，故障转移日志页永远显示「运行中」。
#[test]
fn panic_fallback_closes_the_request_and_route_rows() {
    let (app, state) = setup();
    let timestamp = now().unwrap();
    let store = state.store().unwrap();
    store
        .conn
        .execute(
            "INSERT INTO provider_requests (request_id, provider_id, model, status, output, attempts, created_at, updated_at) VALUES ('practice-grade-1-2', 1, 'test-model', 'running', '', 1, ?1, ?1)",
            params![timestamp],
        )
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO provider_route_runs (request_id, task, mode, status, provider_id, model, created_at, updated_at) VALUES ('practice-grade-1-2', 'practice', 'routing', 'running', 1, 'test-model', ?1, ?1)",
            params![timestamp],
        )
        .unwrap();
    drop(store);
    fail_chat_panicked(app.handle(), &state, "practice-grade-1-2").unwrap();
    let store = state.store().unwrap();
    let request_status: String = store
        .conn
        .query_row(
            "SELECT status FROM provider_requests WHERE request_id = 'practice-grade-1-2'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let route_status: String = store
        .conn
        .query_row(
            "SELECT status FROM provider_route_runs WHERE request_id = 'practice-grade-1-2'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(request_status, "interrupted");
    assert_eq!(route_status, "interrupted");
}

#[test]
fn frontend_provider_secret_is_cleared_only_after_successful_save() {
    let source = include_str!("../../../../src/pages/ProviderHub.tsx");
    let save = source
        .split("const saveProfile = async")
        .nth(1)
        .unwrap()
        .split("const testProfile = async")
        .next()
        .unwrap();
    let invoked = save.find("await backend.upsertProviderProfile").unwrap();
    assert!(
        !save[..invoked].contains("setForm(current => ({ ...current, key: '' }))"),
        "保存结果未知时不得清空用户刚输入的密钥"
    );
    assert!(save[invoked..].contains("key: ''"));
}

#[test]
fn provider_model_list_over_the_limit_is_rejected_with_a_dedicated_message() {
    // P-033：模型数超限单独报错——原先与空项、不可显示字符、过长混在
    // 一句里，用户看不到真实原因（/models 返回数百个模型的供应商必然命中）
    let (app, state) = setup();
    let mut profile = input("http://127.0.0.1:8000/v1");
    profile.models = (0..201).map(|index| format!("model-{index}")).collect();
    let error = upsert(app.handle(), &state, profile).unwrap_err();
    assert_eq!(error.code, "invalid_model");
    assert!(
        error.message.contains("200") && error.message.contains("上限"),
        "错误文案须指向数量上限：{}",
        error.message
    );
    // 入参 200 项但默认模型不在列表内——落库时会补入默认模型，最终 201
    // 项，原先照样存下，下次保存被自己的上限拒收（写得出、读不回）
    let mut profile = input("http://127.0.0.1:8000/v1");
    profile.models = (0..200).map(|index| format!("model-{index}")).collect();
    let error = upsert(app.handle(), &state, profile).unwrap_err();
    assert_eq!(error.code, "invalid_model");
    // 恰好 200 项（含默认模型）仍可保存，且存回同一份列表
    let mut profile = input("http://127.0.0.1:8000/v1");
    profile.models = (0..199).map(|index| format!("model-{index}")).collect();
    profile.models.push("test-model".into());
    assert_eq!(
        upsert(app.handle(), &state, profile).unwrap().models.len(),
        200
    );
}

// P-067/P-068：供应商档案列表逐档案读一次系统密钥库、路由设置保存同
// 命令内再枚举档案与写事务、路由日志逐行再查 attempts、取消请求要开库
// 写状态，get_provider_chat 更是流式期间每 150ms 一次的 MB 级载荷
// 拉取——原先均为同步命令，命令体在主线程执行。回归守卫盯住命令声明
// 本身（运行时无法从返回值观察执行线程）。
#[test]
fn provider_read_write_commands_are_declared_async() {
    let source = include_str!("commands.rs");
    for name in [
        "list_provider_profiles",
        "save_routing_settings",
        "cancel_provider_chat",
        "list_provider_route_logs",
        "get_provider_chat",
    ] {
        let declaration = source
            .split("#[tauri::command")
            .find(|chunk| chunk.contains(&format!("pub async fn {name}")))
            .unwrap_or_else(|| panic!("未找到 {name} 的命令声明"));
        assert!(
            declaration.starts_with("(async)]"),
            "{name} 必须标注 #[tauri::command(async)]，否则按 Tauri 2 语义在主线程同步执行，实际：{declaration}"
        );
    }
}

#[test]
fn route_terminal_writes_wait_for_concurrent_calibration() {
    for failed in [false, true] {
        let (app, state) = setup();
        let id = if failed {
            "route-race-error"
        } else {
            "route-race-done"
        };
        let store = state.store().unwrap();
        store.conn.execute(
            "INSERT INTO provider_route_runs(request_id,task,mode,status,provider_id,model,created_at,updated_at) VALUES(?1,'practice','direct','running',1,'test-model','now','now')",
            params![id],
        ).unwrap();
        store.conn.execute(
            "INSERT INTO provider_requests(request_id,provider_id,model,status,output,created_at,updated_at) VALUES(?1,1,'test-model','done','真实输出','now','now')",
            params![id],
        ).unwrap();
        let mut result = routing::latest_chat(&state, id).unwrap();
        result.status = if failed {
            "failed".into()
        } else {
            "done".into()
        };
        let (read_tx, read_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel();
        *routing::FINISH_TEST_GATE.lock().unwrap() = Some((read_tx, resume_rx));
        let worker_app = app.handle().clone();
        let worker_state = state.shared();
        let worker_id = id.to_string();
        let worker = std::thread::spawn(move || -> Result<String> {
            if failed {
                routing::finish_error(
                    &worker_app,
                    &worker_state,
                    &worker_id,
                    &BackendError::new("provider_unavailable", "测试收尾失败"),
                )?;
            } else {
                routing::finish(&worker_app, &worker_state, &worker_id, &result)?;
            }
            routing::latest_chat(&worker_state, &worker_id).map(|request| request.status)
        });
        read_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let (writer_done_tx, writer_done_rx) = std::sync::mpsc::channel();
        let writer_store = state.store().unwrap();
        let writer = std::thread::spawn(move || {
            let tx = writer_store.write_transaction().unwrap();
            tx.execute(
                "INSERT INTO meta(key,value) VALUES('test.route_race_writer','done')",
                [],
            )
            .unwrap();
            Store::event(&tx, "plan.proactive_updated", json!({"status":"running"})).unwrap();
            tx.commit().unwrap();
            writer_done_tx.send(()).unwrap();
        });
        let _ = writer_done_rx.recv_timeout(Duration::from_secs(1));
        resume_tx.send(()).unwrap();
        let result = worker.join().unwrap();
        writer.join().unwrap();
        assert_eq!(result.unwrap(), if failed { "failed" } else { "done" });
        assert!(store
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM meta WHERE key='test.route_race_writer')",
                [],
                |row| row.get::<_, bool>(0),
            )
            .unwrap());
    }
}
