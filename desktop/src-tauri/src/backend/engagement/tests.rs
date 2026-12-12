use super::*;
use crate::backend::providers::test_support::{response, server};
use crate::backend::{security::SecurityState, BackendState};
use serde_json::{json, Value};
use std::sync::Mutex;
use tauri::{
    ipc::{CallbackFn, InvokeBody},
    webview::InvokeRequest,
    Manager,
};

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
            commands::search_workspace,
            commands::get_notifications,
            commands::mark_all_notifications_read,
            commands::mark_notification_read,
            commands::get_learning_profile,
            commands::save_learning_profile,
            commands::restart_learning_diagnostic,
            commands::get_dashboard,
            commands::get_next_action,
            commands::get_proactive_generation_overview,
            commands::run_proactive_generation,
            crate::backend::review::commands::create_review_card,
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

fn profile(name: &str) -> ProfileInput {
    // 114#2：47#4 的「起止相等一律拒绝」禁令已撤销——相等组合合法，
    // enabled + 00:00/00:00 即设置页的「全天不通知」（命中 quiet() 的
    // start==end 全天分支），任何时刻运行都处于免打扰期，不再需要
    // 「当前时刻 ±1 分钟」的窗口技巧
    ProfileInput {
        name: name.into(),
        role: "自学者".into(),
        goal: "真实目标".into(),
        language: "zh-CN".into(),
        weekly_hours: 8,
        learning_style: "案例与练习结合".into(),
        explanation_style: "先追问，再针对讲解".into(),
        quiet_start: "00:00".into(),
        quiet_end: "00:00".into(),
        quiet_enabled: true,
        diagnostic_started_at: None,
    }
}

fn insert_plan(store: &Store) {
    let now = timestamp(now().unwrap()).unwrap();
    let input = json!({"goal":"真实目标","level":"基础","dailyMinutes":30,"deadline":"2099-01-01","materialIds":[]}).to_string();
    let result = json!({
        "goal":"真实目标","level":"基础","deadline":"2099-01-01","milestone":null,"milestoneDate":null,
        "graph":{"nodes":[{"id":"node-1","title":"真实知识节点","summary":"真实摘要","difficulty":1,"required":true,"estimatedMinutes":20,"citations":[]}],"edges":[]},
        "stages":[{"id":"stage-1","title":"真实阶段","nodeIds":["node-1"],"difficulty":1,"minutes":20,"startDate":"2099-01-01","endDate":"2099-01-02"}],
        "schedule":{"startDate":"2099-01-01","endDate":"2099-01-02","totalMinutes":20,"days":2,"withinDeadline":true,"milestoneDate":null,"withinMilestone":null,"entries":[]},
        "resources":{},"validation":{"dependencyClosure":{"status":"pass","details":"真实"},"difficultyStep":{"status":"pass","details":"真实"},"cognitiveLoad":{"status":"pass","details":"真实"},"milestoneFeasibility":{"status":"pass","details":"真实"},"gapAnalysis":{"status":"pass","details":"真实"},"passed":true,"fixes":[]},"warnings":[]
    }).to_string();
    store.conn.execute("INSERT INTO learning_plans (status, provider_id, input_json, result_json, created_at, updated_at) VALUES ('done', 'p1', ?1, ?2, ?3, ?3)", params![input, result, now]).unwrap();
    // 知识节点搜索只返回已采用方案（学习空间仅渲染已采用方案），夹具补一条采用记录
    store.conn.execute("INSERT INTO learning_plan_adoptions (plan_id, project_id, created_at) VALUES (1, 1, ?1)", params![now]).unwrap();
    store.conn.execute("INSERT INTO learning_node_evidence (plan_id, node_id, kind, score, max_score, details_json, created_at) VALUES (1, 'node-1', 'practice.objective', 1, 1, '{}', ?1)", params![now]).unwrap();
}

fn enable_provider(store: &Store) {
    let now = timestamp(now().unwrap()).unwrap();
    store.conn.execute(
        "INSERT INTO provider_profiles (name, preset, kind, protocol, base_url, default_model, models_json, enabled, created_at, updated_at) VALUES ('真实模型', 'custom', 'remote', 'openai_chat', 'https://example.com/v1', 'model', '[\"model\"]', 1, ?1, ?1)",
        params![now],
    ).unwrap();
}

fn insert_today_schedule(store: &Store) {
    store.conn.execute(
        "INSERT INTO learning_plan_schedule_tasks (plan_id, task_id, date, stage_id, node_ids_json, minutes) VALUES (1, 1, ?1, 'stage-1', '[\"node-1\"]', 20)",
        params![crate::backend::store::now_local().date().to_string()],
    ).unwrap();
}

fn configure_proactive_provider(
    app: &tauri::App<tauri::test::MockRuntime>,
    learning: &LearningState,
) -> crate::backend::providers::test_support::TestServer {
    let server = server(|request, stream| {
        let nonce = request
            .split("生成批次标识：")
            .nth(1)
            .and_then(|rest| rest.split('\n').next())
            .unwrap_or("0");
        let body = if request.contains("自学讲义") {
            json!({
                "title": "提前生成讲义", "overview": "真实概述",
                "sections": [{"heading": "真实概念", "content": "真实正文"}],
                "examples": [{"title": "真实例题", "content": "例题与解答"}],
                "checkpoints": [{"question": "检查问题", "answer": "检查答案"}],
                "citations": [],
            })
        } else {
            let (kind, options, answer, rubric) = if request.contains("Some([\\\"fill\\\"])") {
                ("fill", json!([]), json!("后验概率"), json!([]))
            } else if request.contains("Some([\\\"short\\\"])")
                || request.contains("Some([\\\"essay\\\"])")
            {
                let kind = if request.contains("Some([\\\"essay\\\"])") {
                    "essay"
                } else {
                    "short"
                };
                (
                    kind,
                    json!([]),
                    json!("参考答案"),
                    json!([
                        {"id": "concept", "description": "概念", "points": 0.5},
                        {"id": "evidence", "description": "依据", "points": 0.5},
                    ]),
                )
            } else {
                (
                    "choice",
                    json!(["先验概率", "条件概率"]),
                    json!(0),
                    json!([]),
                )
            };
            json!({"questions": [{
                "kind": kind, "prompt": format!("提前生成概率题 {nonce}"),
                "options": options, "answer": answer, "hint": "判断起点",
                "explanation": "真实解析", "citations": [], "nodeIds": ["node-1"], "difficulty": 2,
                "rubric": rubric,
            }]})
        };
        let event =
            serde_json::to_string(&json!({"choices": [{"delta": {"content": body.to_string()}}]}))
                .unwrap();
        response(stream, "200 OK", &format!("data: {event}\n\ndata: {{\"usage\":{{\"prompt_tokens\":12,\"completion_tokens\":33}},\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n"));
    });
    let providers = learning.provider_state();
    let profile = crate::backend::providers::upsert(
        app.handle(),
        &providers,
        crate::backend::providers::ProfileInput {
            id: None,
            name: "提前生成测试".into(),
            preset: Some("custom".into()),
            kind: "本地模型".into(),
            protocol: "OpenAI Chat".into(),
            base_url: server.url(),
            default_model: "test-model".into(),
            models: vec!["test-model".into()],
            enabled: Some(true),
            note: None,
            api_key: Some("proactive-test-token".into()),
        },
    )
    .unwrap();
    crate::backend::providers::set_active(app.handle(), &providers, &profile.id).unwrap();
    server
}

fn enable_proactive(store: &Store) {
    let mut preferences = store.collection("preferences").unwrap().value;
    preferences["proactiveGeneration"] = json!(true);
    store
        .replace_collection("preferences", 0, &preferences)
        .unwrap();
}

#[test]
fn proactive_generation_is_opt_in_by_default() {
    let (app, learning) = setup();
    let overview = ipc(&app, "run_proactive_generation", json!({})).unwrap();
    assert_eq!(overview["enabled"], false);
    assert_eq!(overview["jobs"].as_array().unwrap().len(), 0);
    let count: i64 = learning
        .store()
        .unwrap()
        .conn
        .query_row("SELECT COUNT(*) FROM proactive_jobs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn proactive_generation_completes_real_jobs_once_and_tracks_usage() {
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    insert_plan(&store);
    store
        .conn
        .execute(
            "UPDATE learning_plans SET artifacts_json = '{\"step0\":{\"snapshot\":[]}}'",
            [],
        )
        .unwrap();
    insert_today_schedule(&store);
    let server = configure_proactive_provider(&app, &learning);
    enable_proactive(&store);
    let started = ipc(&app, "run_proactive_generation", json!({})).unwrap();
    assert_eq!(started["enabled"], true);
    assert_eq!(started["jobs"].as_array().unwrap().len(), 2);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let overview = loop {
        let current = ipc(&app, "get_proactive_generation_overview", json!({})).unwrap();
        if current["usedLectureUnits"] == 1
            && current["usedPracticeQuestions"] == 5
            && current["jobs"].as_array().is_some_and(Vec::is_empty)
        {
            break current;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "提前生成未在限时内完成：{current}"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert_eq!(overview["jobs"].as_array().unwrap().len(), 0);
    assert_eq!(server.request_count(), 6);
    let repeated = ipc(&app, "run_proactive_generation", json!({})).unwrap();
    assert_eq!(repeated["usedLectureUnits"], 1);
    assert_eq!(repeated["usedPracticeQuestions"], 5);
    assert_eq!(server.request_count(), 6, "重复调度不得重复生成或计费");
}

#[test]
fn proactive_generation_enforces_daily_limits_before_new_work() {
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    insert_plan(&store);
    store
        .conn
        .execute(
            "UPDATE learning_plans SET artifacts_json = '{\"step0\":{\"snapshot\":[]}}'",
            [],
        )
        .unwrap();
    insert_today_schedule(&store);
    let server = configure_proactive_provider(&app, &learning);
    enable_proactive(&store);
    let now = timestamp(now().unwrap()).unwrap();
    store.conn.execute("INSERT INTO learning_lectures (plan_id, stage_id, version, status, current_unit, updated_at) VALUES (1, 'other', 1, 'done', 6, ?1)", params![now]).unwrap();
    for index in 0..6 {
        store.conn.execute("INSERT INTO learning_lecture_units (plan_id, stage_id, version, unit_index, node_id, status, updated_at) VALUES (1, 'other', 1, ?1, 'node-1', 'done', ?2)", params![index, now]).unwrap();
    }
    store.conn.execute("INSERT INTO proactive_jobs (id, kind, plan_id, stage_id, status, created_at, updated_at) VALUES ('lecture:1:other', 'lecture', 1, 'other', 'done', ?1, ?1)", params![now]).unwrap();
    store.conn.execute("INSERT INTO practice_sets (mode, status, plan_id, stage_id, provider_id, difficulty, feedback_mode, total_questions, created_at, updated_at, completed_at) VALUES ('targeted', 'completed', 1, 'other', 'p1', 'adaptive', 'immediate', 10, ?1, ?1, ?1)", params![now]).unwrap();
    store.conn.execute("INSERT INTO practice_generation_metrics (set_id, started_at, created_at, updated_at) VALUES (1, ?1, ?1, ?1)", params![now]).unwrap();
    for index in 0..10 {
        store.conn.execute("INSERT INTO practice_questions (set_id, position, kind, prompt, options_json, answer_json, hint, explanation, citations_json, node_ids_json, difficulty) VALUES (1, ?1, 'choice', ?2, '[\"甲\",\"乙\"]', '0', '', '解析', '[]', '[\"node-1\"]', 1)", params![index, format!("既有题 {index}")]).unwrap();
    }
    store.conn.execute("INSERT INTO proactive_jobs (id, kind, plan_id, stage_id, status, created_at, updated_at) VALUES ('practice:1:other', 'practice', 1, 'other', 'done', ?1, ?1)", params![now]).unwrap();
    let overview = ipc(&app, "run_proactive_generation", json!({})).unwrap();
    assert_eq!(overview["usedLectureUnits"], 6);
    assert_eq!(overview["usedPracticeQuestions"], 10);
    assert_eq!(overview["limitations"].as_array().unwrap().len(), 2);
    let new_jobs: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM proactive_jobs WHERE stage_id = 'stage-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(new_jobs, 0);
    assert_eq!(server.request_count(), 0, "达到上限后不得发起新模型请求");
}

#[test]
fn proactive_recovery_marks_active_jobs_interrupted_without_rerunning() {
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    insert_plan(&store);
    let now = timestamp(now().unwrap()).unwrap();
    store.conn.execute("INSERT INTO proactive_jobs (id, kind, plan_id, stage_id, status, created_at, updated_at) VALUES ('practice:1:stage-1', 'practice', 1, 'stage-1', 'running', ?1, ?1)", params![now]).unwrap();
    recover_proactive(app.handle(), &EngagementState::new(&learning)).unwrap();
    let status: String = store
        .conn
        .query_row(
            "SELECT status FROM proactive_jobs WHERE id = 'practice:1:stage-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(status, "interrupted");
    assert!(store
        .events_since(0)
        .unwrap()
        .events
        .iter()
        .any(|event| event.kind == "plan.proactive_updated"));
}

#[test]
fn next_action_covers_every_state_and_priority() {
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    let next = || ipc(&app, "get_next_action", json!({})).unwrap();

    assert_eq!(next()["state"], "provider_missing");
    assert_eq!(next()["action"], "configure_provider");

    enable_provider(&store);
    assert_eq!(next()["state"], "plan_missing");
    assert_eq!(next()["target"]["page"], "agent");

    insert_plan(&store);
    assert_eq!(next()["state"], "free");
    insert_today_schedule(&store);
    let now = timestamp(now().unwrap()).unwrap();
    store.conn.execute(
        "INSERT INTO review_cards (front, back, tag, due_at, created_at, updated_at) VALUES ('问题', '答案', '测试', ?1, ?1, ?1)",
        params![now],
    ).unwrap();
    assert_eq!(next()["state"], "review_due");
    assert_eq!(next()["target"]["page"], "review");
    store
        .conn
        .execute("UPDATE review_cards SET suspended = 1", [])
        .unwrap();

    let study = next();
    assert_eq!(study["state"], "scheduled_study");
    assert_eq!(study["target"]["planId"], "plan-1");
    assert_eq!(study["target"]["stageId"], "stage-1");
    assert_eq!(study["target"]["nodeId"], "node-1");

    store.conn.execute(
        "INSERT INTO learning_reading_progress (plan_id, stage_id, completed, bookmarked, updated_at) VALUES (1, 'stage-1', 1, 0, ?1)",
        params![now],
    ).unwrap();
    assert_eq!(next()["state"], "practice_pending");
    store.conn.execute(
        "INSERT INTO practice_sets (mode, status, plan_id, stage_id, provider_id, difficulty, feedback_mode, total_questions, created_at, updated_at, completed_at) VALUES ('targeted', 'completed', 1, 'stage-1', 'p1', 'adaptive', 'immediate', 1, ?1, ?1, ?1)",
        params![now],
    ).unwrap();
    assert_eq!(next()["state"], "free");

    store.conn.execute(
        "INSERT INTO practice_questions (set_id, position, kind, prompt, options_json, answer_json, hint, explanation, citations_json, node_ids_json, difficulty) VALUES (1, 0, 'choice', '真实错题', '[\"甲\",\"乙\"]', '0', '', '解析', '[]', '[\"node-1\"]', 1)",
        [],
    ).unwrap();
    store.conn.execute(
        "INSERT INTO practice_mistakes (question_id, reason, last_wrong_at) VALUES (1, '解析', ?1)",
        params![now],
    ).unwrap();
    let mistake = next();
    assert_eq!(mistake["state"], "mistake_pending");
    assert_eq!(mistake["target"]["setId"], 1);
    assert_eq!(mistake["target"]["questionId"], 1);
    assert_eq!(mistake["target"]["questionKind"], "choice");
    assert_eq!(mistake["target"]["nodeId"], "node-1");
    store
        .conn
        .execute("UPDATE practice_mistakes SET mastered = 1", [])
        .unwrap();
    assert_eq!(next()["state"], "free");

    store.conn.execute(
        "INSERT INTO notifications (id, kind, title, body, page, created_at) VALUES ('stage-report:1:stage-1', 'report', '阶段报告', '报告正文', 'reports', ?1)",
        params![now],
    ).unwrap();
    let report = next();
    assert_eq!(report["state"], "report_unread");
    assert_eq!(report["target"]["page"], "reports");
    assert_eq!(report["target"]["stageId"], "stage-1");
    store
        .conn
        .execute(
            "UPDATE notifications SET read_at = ?1 WHERE id = 'stage-report:1:stage-1'",
            params![now],
        )
        .unwrap();
    assert_eq!(next()["state"], "free");
}

#[test]
fn profile_search_and_dashboard_use_actual_workspace_data() {
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    store.replace_collection("notes", 0, &json!([{"id":1,"title":"贝叶斯真实笔记","excerpt":"真实摘要","content":"真实内容","tag":"概率","updated":"刚刚"}])).unwrap();
    crate::backend::materials::import_text(
        app.handle(),
        &learning.material_state(),
        "真实教材".into(),
        "贝叶斯教材内容".into(),
    )
    .unwrap();
    insert_plan(&store);
    enable_provider(&store);
    insert_today_schedule(&store);
    let saved_profile = ipc(
        &app,
        "save_learning_profile",
        json!({"input":profile("真实学习者")}),
    )
    .unwrap();
    assert_eq!(saved_profile["name"], "真实学习者");
    assert_eq!(saved_profile["weeklyHours"], 8);
    let mut custom_hours = profile("真实学习者");
    custom_hours.weekly_hours = 10;
    let mut custom_saved = ipc(
        &app,
        "save_learning_profile",
        json!({"input": custom_hours}),
    )
    .unwrap();
    assert_eq!(custom_saved["weeklyHours"], 10);
    custom_saved["language"] = json!("en-US");
    let language_saved = ipc(
        &app,
        "save_learning_profile",
        json!({"input": custom_saved}),
    )
    .unwrap();
    assert_eq!(language_saved["weeklyHours"], 10);
    let restarted = ipc(&app, "restart_learning_diagnostic", json!({})).unwrap();
    assert!(restarted["diagnosticStartedAt"].is_string());
    let mut invalid = profile("无效时间");
    invalid.quiet_start = "25:00".into();
    assert_eq!(
        ipc(&app, "save_learning_profile", json!({"input":invalid})).unwrap_err()["code"],
        "invalid_profile"
    );
    let pages = ipc(&app, "search_workspace", json!({"query":""})).unwrap();
    assert!(pages
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["page"] == "reports"));
    let results = ipc(&app, "search_workspace", json!({"query":"真实"})).unwrap();
    assert!(results
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["kind"] == "note" && item["title"] == "贝叶斯真实笔记"));
    assert!(results
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["kind"] == "material" && item["title"] == "真实教材"));
    assert!(results
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["kind"] == "node"
            && item["title"] == "真实知识节点"
            && item["subtitle"].as_str().unwrap().contains("100%")));
    let dashboard = ipc(&app, "get_dashboard", json!({})).unwrap();
    assert_eq!(dashboard["name"], "真实学习者");
    assert_eq!(dashboard["goal"], "真实目标");
    assert_eq!(dashboard["nextTask"]["title"], "真实阶段");
    assert_eq!(dashboard["nextTask"]["minutes"], 20);
}

#[test]
fn due_notifications_are_deduplicated_read_and_quiet() {
    let (app, learning) = setup();
    ipc(
        &app,
        "save_learning_profile",
        json!({"input":profile("真实学习者")}),
    )
    .unwrap();
    ipc(&app, "create_review_card", json!({"input":{"front":"真实问题","back":"真实答案","tag":null,"planId":null,"nodeId":null}})).unwrap();
    let notifications = ipc(&app, "get_notifications", json!({})).unwrap();
    assert!(notifications["unreadCount"].as_u64().unwrap() >= 1);
    assert!(notifications["suppressed"].as_bool().unwrap());
    assert!(notifications["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["kind"] == "review" && item["title"].as_str().unwrap().contains("1 张")));
    let read = ipc(&app, "mark_all_notifications_read", json!({})).unwrap();
    assert_eq!(read["unreadCount"], 0);
    assert_eq!(
        ipc(&app, "get_notifications", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        read["items"].as_array().unwrap().len()
    );
    let id = read["items"][0]["id"].as_str().unwrap();
    assert_eq!(
        ipc(&app, "mark_notification_read", json!({"id":id})).unwrap()["unreadCount"],
        0
    );
    assert_eq!(
        ipc(&app, "mark_notification_read", json!({"id":"missing"})).unwrap_err()["code"],
        "not_found"
    );
    let dashboard = ipc(&app, "get_dashboard", json!({})).unwrap();
    assert_eq!(dashboard["reviewDue"], 1);
    assert_eq!(dashboard["name"], "真实学习者");
    assert!(learning
        .store()
        .unwrap()
        .collection("preferences")
        .unwrap()
        .value["quietEnabled"]
        .as_bool()
        .unwrap());
}

#[test]
fn due_notification_body_tracks_realtime_due_count() {
    // P-082：当日到期通知的数字必须随实时口径更新——同 id 正文冻结在首次
    // 数值时，首页/复习页显示 2 张而通知中心仍写 1 张（89#9 同类口径缺口）
    let (app, _learning) = setup();
    // 114#6 同款拓扑：sync 命令走 thread-local（root 库），async 通知命令
    // 走 session principal（user1 工作区）——测试内统一以 user1 身份执行，
    // 否则卡片写入与通知读取落在两个不同的库
    let call = |command: &str, arguments: Value| {
        crate::backend::security::with_user(1, || ipc(&app, command, arguments))
    };
    call(
        "save_learning_profile",
        json!({"input":profile("真实学习者")}),
    )
    .unwrap();
    call("create_review_card", json!({"input":{"front":"真实问题一","back":"真实答案一","tag":null,"planId":null,"nodeId":null}})).unwrap();
    let first = call("get_notifications", json!({})).unwrap();
    let review = first["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "review")
        .expect("首次到期通知缺失")
        .clone();
    assert!(review["title"].as_str().unwrap().contains("1 张"));
    call("create_review_card", json!({"input":{"front":"真实问题二","back":"真实答案二","tag":null,"planId":null,"nodeId":null}})).unwrap();
    let second = call("get_notifications", json!({})).unwrap();
    let reviews = second["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["kind"] == "review")
        .collect::<Vec<_>>();
    assert_eq!(reviews.len(), 1);
    assert_eq!(reviews[0]["id"], review["id"]);
    assert!(reviews[0]["title"].as_str().unwrap().contains("2 张"));
}

#[test]
fn corrupt_plan_row_and_invalid_room_time_do_not_break_notifications() {
    // P-083：一条损坏的方案 input_json 或非 RFC3339 的预约 start_at 不得让
    // 整个通知中心失败——原先两条路径都直穿上抛，前端 30s 轮询每轮报错，
    // 铃铛角标与免打扰提示一并失效
    let (app, learning) = setup();
    // 114#6 同款拓扑：通知命令按 principal 解析读库（root 库或 user1 工作区），
    // 坏行写进两个库——断言不依赖 principal 解析结果，避免「坏行不在读取库里」
    // 的假阳性
    let stores = [
        learning.store().unwrap(),
        crate::backend::store::Store::at_user(learning.database_path(), 1).unwrap(),
    ];
    let now_text = timestamp(now().unwrap()).unwrap();
    // start_at 缺时区后缀：字典序落在未来 24 小时窗口内，但不是合法 RFC3339
    let broken_start = timestamp(now().unwrap() + Duration::hours(1))
        .unwrap()
        .trim_end_matches('Z')
        .to_string();
    for store in &stores {
        store.conn.execute("INSERT INTO learning_plans (status, provider_id, input_json, result_json, created_at, updated_at) VALUES ('done', 'p1', '{损坏的 json', '{}', ?1, ?1)", params![now_text]).unwrap();
        store.conn.execute("INSERT INTO community_rooms (title, topic, start_at, duration_minutes, status, created_at) VALUES ('真实预约', '真实主题', ?1, 30, 'scheduled', ?2)", params![broken_start, now_text]).unwrap();
        let room_id = store.conn.last_insert_rowid();
        store
            .conn
            .execute(
                "INSERT INTO community_reservations (room_id, reserved_at) VALUES (?1, ?2)",
                params![room_id, now_text],
            )
            .unwrap();
    }
    let notifications = ipc(&app, "get_notifications", json!({})).unwrap();
    assert!(notifications["items"].is_array());
    assert!(notifications["unreadCount"].as_u64().is_some());
}

#[test]
fn equal_quiet_times_save_for_allday_and_disabled() {
    // 114#2：设置页「全天不通知」（enabled+00:00/00:00，命中 quiet() 的
    // start==end 全天分支）与「关闭免打扰」（disabled+00:00/00:00，quiet()
    // 先查 enabled 直接返回 false）——47#4 的无条件相等禁令使两个选项
    // 永远无法保存且砖化存量同型档案；撤销后两种组合都必须落库成功
    let (app, _learning) = setup();
    let mut allday = profile("全天静音");
    allday.quiet_start = "00:00".into();
    allday.quiet_end = "00:00".into();
    allday.quiet_enabled = true;
    let saved = ipc(&app, "save_learning_profile", json!({"input":allday})).unwrap();
    assert_eq!(saved["quietStart"], "00:00");
    assert_eq!(saved["quietEnd"], "00:00");
    assert_eq!(saved["quietEnabled"], true);
    let mut disabled = profile("关闭免打扰");
    disabled.quiet_start = "00:00".into();
    disabled.quiet_end = "00:00".into();
    disabled.quiet_enabled = false;
    let saved = ipc(&app, "save_learning_profile", json!({"input":disabled})).unwrap();
    assert_eq!(saved["quietEnabled"], false);
    // 存量 enabled+00:00/00:00 档案路径：重新诊断全量回传 save 不再被拒
    let mut legacy = profile("存量档案");
    legacy.quiet_start = "00:00".into();
    legacy.quiet_end = "00:00".into();
    legacy.quiet_enabled = true;
    ipc(&app, "save_learning_profile", json!({"input":legacy})).unwrap();
    let restarted = ipc(&app, "restart_learning_diagnostic", json!({})).unwrap();
    assert!(restarted["diagnosticStartedAt"].is_string());
}

#[test]
fn frontend_upcoming_dates_use_compact_day_month_parts() {
    let source = include_str!("../../../../src/pages/Dashboard.tsx");
    assert!(!source.contains("<span className=\"upcoming-date\">{formatDate(item.date)}</span>"));
    assert!(source.contains("<small>{month}</small>"));
}

#[test]
fn frontend_narrow_page_headings_stack_actions() {
    let source = include_str!("../../../../src/styles.css");
    let narrow = source
        .split("@media (max-width: 639px) {\n  .ask-agent")
        .nth(1)
        .unwrap()
        .split(".mobile-bottom-nav")
        .next()
        .unwrap();
    assert!(narrow
        .contains(".page-heading { flex-direction: column; align-items: stretch; gap: 14px; }"));
    assert!(narrow.contains(".page-heading p:not(.date-line) { max-width: none; }"));
}
