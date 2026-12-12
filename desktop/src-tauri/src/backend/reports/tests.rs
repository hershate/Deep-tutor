use super::*;
use crate::backend::BackendState;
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
        .invoke_handler(tauri::generate_handler![
            commands::get_learning_report,
            commands::get_learning_calendar,
            commands::get_focus_overview,
            commands::start_focus_session,
            commands::complete_focus_session,
            commands::pause_focus_session,
            commands::resume_focus_session,
            commands::cancel_focus_session,
            commands::save_study_checkin,
            commands::adopt_report_recommendations,
            commands::export_learning_report,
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
fn paused_focus_can_be_completed_directly_without_leaving_a_ghost_session() {
    let (app, learning) = setup();
    let started = ipc(
        &app,
        "start_focus_session",
        json!({"taskId":null,"plannedSeconds":1500}),
    )
    .unwrap();
    assert_eq!(started["status"], "running");
    let paused = ipc(&app, "pause_focus_session", json!({})).unwrap();
    assert_eq!(paused["status"], "paused");
    // 暂停后直接"结束并保存"必须落库，否则幽灵会话会阻塞新专注
    let completed = ipc(&app, "complete_focus_session", json!({})).unwrap();
    assert_eq!(completed["status"], "completed");
    assert_eq!(completed["actualSeconds"], paused["actualSeconds"]);
    let again = ipc(
        &app,
        "start_focus_session",
        json!({"taskId":null,"plannedSeconds":1500}),
    )
    .unwrap();
    assert_eq!(again["status"], "running");
    // 崩溃恢复：残留 running 会话收尾为 interrupted，时长封顶计划值
    learning
        .store()
        .unwrap()
        .conn
        .execute(
            "UPDATE focus_sessions SET started_at = ?1 WHERE id = ?2",
            params![
                timestamp(now().unwrap() - Duration::seconds(90_000)).unwrap(),
                again["id"].as_i64().unwrap()
            ],
        )
        .unwrap();
    super::recover(app.handle(), &super::ReportState::new(&learning)).unwrap();
    let overview = ipc(&app, "get_focus_overview", json!({})).unwrap();
    assert_eq!(overview["active"], Value::Null);
    let interrupted = ipc(
        &app,
        "start_focus_session",
        json!({"taskId":null,"plannedSeconds":1500}),
    )
    .unwrap();
    assert_eq!(interrupted["status"], "running");
}

#[test]
fn focus_completion_and_empty_report_use_real_time_and_no_fake_metrics() {
    let (app, learning) = setup();
    let empty = ipc(&app, "get_learning_report", json!({"period":"8w"})).unwrap();
    assert_eq!(empty["metrics"]["focusSeconds"], 0);
    assert_eq!(empty["metrics"]["correctPercent"], Value::Null);
    assert_eq!(empty["metrics"]["retentionPercent"], Value::Null);
    assert!(empty["trend"].as_array().unwrap().is_empty());
    assert_eq!(empty["recommendations"][0]["kind"], "focus");
    let started = ipc(
        &app,
        "start_focus_session",
        json!({"taskId":null,"plannedSeconds":1500}),
    )
    .unwrap();
    assert_eq!(started["status"], "running");
    assert_eq!(
        ipc(
            &app,
            "start_focus_session",
            json!({"taskId":null,"plannedSeconds":1500})
        )
        .unwrap_err()["code"],
        "focus_active"
    );
    let old = timestamp(now().unwrap() - Duration::seconds(3700)).unwrap();
    learning
        .store()
        .unwrap()
        .conn
        .execute(
            "UPDATE focus_sessions SET started_at = ?1 WHERE id = 1",
            params![old],
        )
        .unwrap();
    let active = ipc(&app, "get_focus_overview", json!({})).unwrap();
    assert!(active["active"]["actualSeconds"].as_u64().unwrap() >= 3600);
    assert_eq!(active["active"]["remainingSeconds"], 0);
    let paused = ipc(&app, "pause_focus_session", json!({})).unwrap();
    assert_eq!(paused["status"], "paused");
    assert!(paused["actualSeconds"].as_u64().unwrap() >= 3600);
    let resumed = ipc(&app, "resume_focus_session", json!({})).unwrap();
    assert_eq!(resumed["status"], "running");
    assert!(resumed["actualSeconds"].as_u64().unwrap() >= 3600);
    let completed = ipc(&app, "complete_focus_session", json!({})).unwrap();
    assert_eq!(completed["status"], "completed");
    // 56#4：完成落库按 min(planned) 封顶——挂机膨胀的墙钟秒不再计入
    // focus_minutes 报告与日历；进行中/暂停/恢复的展示仍是真实墙钟
    assert_eq!(completed["actualSeconds"].as_u64().unwrap(), 1500);
    assert_eq!(
        ipc(&app, "complete_focus_session", json!({})).unwrap_err()["code"],
        "no_active_focus"
    );
    assert_eq!(
        ipc(&app, "cancel_focus_session", json!({})).unwrap_err()["code"],
        "no_active_focus"
    );
    let report = ipc(&app, "get_learning_report", json!({"period":"8w"})).unwrap();
    // 56#4：完成封顶后报告按 planned 计（1500s），不再计入挂机膨胀墙钟
    assert_eq!(report["metrics"]["focusSeconds"].as_u64().unwrap(), 1500);
    assert!(report["timeComposition"]
        .as_array()
        .unwrap()
        .iter()
        .any(|slice| slice["kind"] == "学习" && slice["seconds"].as_u64().unwrap() >= 1500));
    let calendar = ipc(&app, "get_learning_calendar", json!({})).unwrap();
    assert_eq!(calendar["streak"], 1);
    // 56#4：日历分钟同样按封顶后的 1500s（25 分钟）计
    assert!(
        calendar["days"].as_array().unwrap().last().unwrap()["minutes"]
            .as_u64()
            .unwrap()
            >= 25
    );
}

fn insert_plan(store: &Store) {
    let now = timestamp(now().unwrap()).unwrap();
    let input = json!({"goal":"真实方案","level":"基础","dailyMinutes":30,"deadline":"2099-01-01","materialIds":[]}).to_string();
    let result = json!({
        "goal":"真实方案","level":"基础","deadline":"2099-01-01","milestone":null,"milestoneDate":null,
        "graph":{"nodes":[{"id":"weak","title":"待巩固节点","summary":"真实节点","difficulty":2,"required":true,"estimatedMinutes":20,"citations":[]}],"edges":[]},
        "stages":[{"id":"stage-1","title":"真实阶段","nodeIds":["weak"],"difficulty":2,"minutes":20,"startDate":"2099-01-01","endDate":"2099-01-02"}],
        "schedule":{"startDate":"2099-01-01","endDate":"2099-01-02","totalMinutes":20,"days":2,"withinDeadline":true,"milestoneDate":null,"withinMilestone":null,"entries":[]},
        "resources":{},"validation":{"dependencyClosure":{"status":"pass","details":"真实"},"difficultyStep":{"status":"pass","details":"真实"},"cognitiveLoad":{"status":"pass","details":"真实"},"milestoneFeasibility":{"status":"pass","details":"真实"},"gapAnalysis":{"status":"pass","details":"真实"},"passed":true,"fixes":[]},"warnings":[]
    }).to_string();
    store.conn.execute("INSERT INTO learning_plans (status, provider_id, input_json, result_json, created_at, updated_at) VALUES ('done', 'p1', ?1, ?2, ?3, ?3)", params![input, result, now]).unwrap();
    store.conn.execute("INSERT INTO learning_plan_schedule_tasks (plan_id, task_id, date, stage_id, node_ids_json, minutes) VALUES (1, 1, '2099-01-01', 'stage-1', '[\"weak\"]', 20)", []).unwrap();
    store.conn.execute("INSERT INTO learning_reading_progress (plan_id, stage_id, completed, bookmarked, updated_at) VALUES (1, 'stage-1', 1, 0, ?1)", params![now]).unwrap();
    store.conn.execute("INSERT INTO learning_node_evidence (plan_id, node_id, kind, score, max_score, details_json, created_at) VALUES (1, 'weak', 'practice.objective', 0.25, 1, '{}', ?1)", params![now]).unwrap();
    store.conn.execute("INSERT INTO practice_sets (mode, status, plan_id, provider_id, difficulty, feedback_mode, kinds_json, total_questions, created_at, updated_at) VALUES ('targeted', 'ready', 1, 'p1', 'adaptive', 'immediate', '[]', 0, ?1, ?1)", params![now]).unwrap();
}

#[test]
fn report_links_plan_evidence_checkins_adoption_and_real_csv() {
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    store.replace_collection("tasks", 0, &json!([{"id":1,"title":"真实任务","subject":"测试","duration":20,"done":false,"kind":"学习"}])).unwrap();
    insert_plan(&store);
    ipc(
        &app,
        "start_focus_session",
        json!({"taskId":1,"plannedSeconds":1500}),
    )
    .unwrap();
    store.conn.execute("UPDATE focus_sessions SET status = 'completed', actual_seconds = 1200, ended_at = ?1 WHERE id = 1", params![timestamp(now().unwrap()).unwrap()]).unwrap();
    let report = ipc(&app, "get_learning_report", json!({"period":"8w"})).unwrap();
    assert_eq!(report["plans"][0]["title"], "真实方案");
    assert_eq!(report["plans"][0]["focusSeconds"], 1200);
    assert_eq!(report["plans"][0]["completedStages"], 1);
    assert_eq!(report["plans"][0]["totalStages"], 1);
    assert_eq!(report["weekly"][0]["seconds"], 1200);
    assert_eq!(report["masteries"][0]["title"], "待巩固节点");
    assert_eq!(report["masteries"][0]["mastery"], 0.25);
    let id = report["recommendations"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let adopted = ipc(
        &app,
        "adopt_report_recommendations",
        json!({"ids":[id.clone()]}),
    )
    .unwrap();
    assert_eq!(adopted["added"], 1);
    assert!(store
        .collection("tasks")
        .unwrap()
        .value
        .as_array()
        .unwrap()
        .iter()
        .any(|task| task["title"].as_str().unwrap().contains("待巩固节点")));
    assert_eq!(
        ipc(&app, "adopt_report_recommendations", json!({"ids":[id]})).unwrap()["added"],
        0
    );
    let today = day(OffsetDateTime::now_local().unwrap_or_else(|_| now().unwrap()));
    let calendar = ipc(
        &app,
        "save_study_checkin",
        json!({"input":{"date":today,"minutes":35,"note":"真实复盘"}}),
    )
    .unwrap();
    assert_eq!(
        calendar["days"].as_array().unwrap().last().unwrap()["source"],
        "self_report"
    );
    assert_eq!(
        calendar["days"].as_array().unwrap().last().unwrap()["minutes"],
        35
    );
    let destination = learning
        .workspace_path()
        .parent()
        .unwrap()
        .join("report.csv");
    let downloaded = ipc(
        &app,
        "export_learning_report",
        json!({"destination":destination.to_string_lossy(),"period":"8w"}),
    )
    .unwrap();
    let content = std::fs::read_to_string(&destination).unwrap();
    assert!(content.contains("真实方案") && content.contains("1200"));
    assert_eq!(downloaded["bytes"].as_u64().unwrap(), content.len() as u64);
    assert_eq!(
        downloaded["sha256"],
        format!("{:x}", Sha256::digest(content.as_bytes()))
    );
    assert_eq!(
        ipc(
            &app,
            "save_study_checkin",
            json!({"input":{"date":"2099-01-01","minutes":35,"note":"未来"}})
        )
        .unwrap_err()["code"],
        "future_checkin"
    );
}

#[test]
fn adopt_focus_and_tasks_commit_in_one_transaction() {
    // P-084：专注与任务写入同生共死——任务提交失败时不得留下进行中的专注
    // （原先先启动专注、后提交任务，任务失败会留下界面上不可见的专注）
    let (_app, learning) = setup();
    let store = learning.store().unwrap();
    let recommendations = vec![
        Recommendation {
            id: "focus:new".into(),
            title: "记录一次真实专注".into(),
            detail: "真实建议".into(),
            kind: "focus".into(),
            plan_id: None,
            node_id: None,
        },
        Recommendation {
            id: "node:plan-1:weak".into(),
            title: "补强：待巩固节点".into(),
            detail: "真实建议".into(),
            kind: "practice".into(),
            plan_id: Some("plan-1".into()),
            node_id: Some("weak".into()),
        },
    ];
    let ids = vec!["focus:new".to_string(), "node:plan-1:weak".to_string()];
    // 坏任务行：直接写库绕过校验，使任务提交在校验阶段失败
    store
        .conn
        .execute(
            "INSERT INTO kv (namespace, id, data, updated_at) VALUES ('tasks', '77', ?1, ?2)",
            params![
                json!({"id":77,"title":"坏任务","subject":"测试","duration":20,"done":false,"kind":"非法类型"})
                    .to_string(),
                timestamp(now().unwrap()).unwrap()
            ],
        )
        .unwrap();
    let error = super::adopt_in_tx(&store, &recommendations, &ids).unwrap_err();
    assert_eq!(error.code, "invalid_kind");
    // 任务提交失败：不得留下进行中的专注，也不得写入任何任务
    assert_eq!(running_focuses(&store), 0);
    let tasks = store.collection("tasks").unwrap().value;
    assert_eq!(tasks.as_array().unwrap().len(), 1);
    // 清掉坏行后重新采纳：专注与任务同事务落库
    store
        .conn
        .execute("DELETE FROM kv WHERE namespace = 'tasks' AND id = '77'", [])
        .unwrap();
    let (added, focus_id, events) = super::adopt_in_tx(&store, &recommendations, &ids).unwrap();
    assert_eq!(added, 1);
    assert!(focus_id.is_some());
    assert_eq!(events.len(), 2, "focus.started 与 state.changed 各一条");
    assert_eq!(running_focuses(&store), 1);
    let tasks = store.collection("tasks").unwrap().value;
    assert_eq!(tasks.as_array().unwrap().len(), 1);
    assert_eq!(
        tasks.as_array().unwrap()[0]["title"].as_str(),
        Some("补强：待巩固节点")
    );
}

#[test]
fn repeated_adopt_of_the_same_task_recommendation_is_deduplicated() {
    // P-084：采纳在写事务内串行化后，后到的并发采纳不再收到 revision_conflict，
    // 而是读到最新快照、按标题去重跳过重复建议（不产生第二条同标题任务）
    let (_app, learning) = setup();
    let store = learning.store().unwrap();
    let recommendations = vec![Recommendation {
        id: "node:plan-1:weak".into(),
        title: "补强：待巩固节点".into(),
        detail: "真实建议".into(),
        kind: "practice".into(),
        plan_id: Some("plan-1".into()),
        node_id: Some("weak".into()),
    }];
    let ids = vec!["node:plan-1:weak".to_string()];
    let (added, focus_id, events) = super::adopt_in_tx(&store, &recommendations, &ids).unwrap();
    assert_eq!(added, 1);
    assert!(focus_id.is_none());
    assert_eq!(events.len(), 1);
    let (added_again, focus_id_again, events_again) =
        super::adopt_in_tx(&store, &recommendations, &ids).unwrap();
    assert_eq!(added_again, 0, "同标题建议不重复建任务");
    assert!(focus_id_again.is_none());
    assert!(events_again.is_empty(), "无变更不产生事件");
    let tasks = store.collection("tasks").unwrap().value;
    assert_eq!(tasks.as_array().unwrap().len(), 1);
}

#[test]
fn adopt_focus_recommendation_starts_focus_without_touching_tasks() {
    // P-084：采纳专注类建议只启动专注、不写任务；已有进行中专注时报错且
    // 不产生任何写入（占用检查与插入同在写事务内）
    let (app, learning) = setup();
    let report = ipc(&app, "get_learning_report", json!({"period":"8w"})).unwrap();
    assert_eq!(report["recommendations"][0]["kind"], "focus");
    let id = report["recommendations"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let adopted = ipc(&app, "adopt_report_recommendations", json!({"ids":[id]})).unwrap();
    assert_eq!(adopted["added"], 0);
    assert_eq!(adopted["focus"]["status"], "running");
    let store = learning.store().unwrap();
    assert!(store
        .collection("tasks")
        .unwrap()
        .value
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(
        ipc(
            &app,
            "adopt_report_recommendations",
            json!({"ids":["focus:new"]})
        )
        .unwrap_err()["code"],
        "focus_active"
    );
    assert_eq!(running_focuses(&store), 1);
}

fn running_focuses(store: &Store) -> i64 {
    store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM focus_sessions WHERE status IN ('running', 'paused')",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

#[test]
fn calendar_checkin_rate_denominator_follows_first_active_day() {
    // 15#1：分母 = 自首个活跃日起的天数——今天首活跃分母为 1（不再被固定
    // 84 稀释），83 天前首活跃分母为 84（打卡率不再超过 100%）
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    let today = day(OffsetDateTime::now_local().unwrap_or_else(|_| now().unwrap()));
    // 场景 A：全新工作区，只打卡今天
    let calendar = ipc(
        &app,
        "save_study_checkin",
        json!({"input":{"date":today,"minutes":30,"note":"今天首活跃"}}),
    )
    .unwrap();
    assert_eq!(calendar["checkinRate"], 100, "今天首活跃：1/1 = 100%");
    // 场景 B：83 天前有已完成的专注会话 → 首活跃日 = 83 天前，分母 84
    let old = timestamp(
        OffsetDateTime::now_local()
            .unwrap_or_else(|_| now().unwrap())
            .replace_time(time::Time::MIDNIGHT)
            - Duration::days(83),
    )
    .unwrap();
    store.conn.execute(
        "INSERT INTO focus_sessions (task_id, planned_seconds, status, started_at, ended_at, actual_seconds, created_at, updated_at) VALUES (NULL, 1500, 'completed', ?1, ?1, 1500, ?1, ?1)",
        params![old],
    )
    .unwrap();
    let calendar = ipc(&app, "get_learning_calendar", json!({})).unwrap();
    // 分子只计打卡日（1），分母为首个活跃日（83 天前）以来的 84 天；
    // 修复前分母 = 84-83 = 1，打卡率错误地为 100%
    assert_eq!(
        calendar["checkinRate"],
        (1 * 100 / 84) as u64,
        "分母应为 84：1/84 取整"
    );
}

#[test]
fn report_csv_percentages_output_integer_percent_not_0_or_1() {
    // 15#2：correct_percent 为 [0,1] 小数，CSV 输出须乘 100 取整——
    // 修复前 76.9% 输出 "1"、40% 输出 "0"
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    insert_plan(&store);
    let now = timestamp(now().unwrap()).unwrap();
    store.conn.execute(
        "INSERT INTO practice_sets (mode, status, plan_id, provider_id, difficulty, feedback_mode, kinds_json, total_questions, created_at, updated_at) VALUES ('targeted', 'completed', 1, 'p1', 'adaptive', 'immediate', '[]', 13, ?1, ?1)",
        params![now],
    )
    .unwrap();
    let set_id = store.conn.last_insert_rowid();
    for position in 0..13 {
        store.conn.execute(
            "INSERT INTO practice_questions (set_id, position, kind, prompt, options_json, answer_json, hint, explanation, citations_json, node_ids_json, difficulty) VALUES (?1, ?2, 'choice', '题目', '[]', '0', '', '', '[]', '[]', 1)",
            params![set_id, position],
        )
        .unwrap();
    }
    // 13 题对 10 题：10/13 ≈ 0.769 → CSV 应为 77
    let question_ids: Vec<i64> = store
        .conn
        .prepare("SELECT id FROM practice_questions WHERE set_id = ?1 ORDER BY id")
        .unwrap()
        .query_map(params![set_id], |row| row.get(0))
        .unwrap()
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap();
    for (index, correct) in [true; 10].iter().chain([false; 3].iter()).enumerate() {
        store.conn.execute(
            "INSERT INTO practice_answers (question_id, set_id, response_json, score, max_score, correct, feedback_json, status, created_at) VALUES (?1, ?2, '{}', ?3, 1, ?4, '{}', 'done', ?5)",
            params![question_ids[index], set_id, if *correct { 1.0 } else { 0.0 }, correct, now],
        )
        .unwrap();
    }
    let destination = learning
        .workspace_path()
        .parent()
        .unwrap()
        .join("percent.csv");
    ipc(
        &app,
        "export_learning_report",
        json!({"destination":destination.to_string_lossy(),"period":"8w"}),
    )
    .unwrap();
    let content = std::fs::read_to_string(&destination).unwrap();
    assert!(
        content.contains("\"正确率百分比\",\"77\"") || content.contains("正确率百分比,77"),
        "76.9% 应输出 77，内容为：{content}"
    );
    assert!(
        !content.contains("\"正确率百分比\",\"0\"") && !content.contains("\"正确率百分比\",\"1\""),
        "不得输出 0 或 1"
    );
}

#[test]
fn report_snapshots_are_deduplicated_and_survive_current_taxonomy_changes() {
    let (_app, learning) = setup();
    let store = learning.store().unwrap();
    insert_plan(&store);
    let state = ReportState::new(&learning);
    let first = get_report(&state, Some("8w"), None).unwrap();
    let first_id = first.snapshot_id.unwrap();
    let second = get_report(&state, Some("8w"), None).unwrap();
    assert_eq!(
        second.snapshot_id,
        Some(first_id),
        "相同内容不得重复保存快照"
    );
    let before = serde_json::to_value(&first).unwrap();
    crate::backend::learning::taxonomy::migrate(&store.conn).unwrap();
    store
        .conn
        .execute(
            "UPDATE learning_knowledge_nodes SET title='调整后的标题' WHERE plan_id=1 AND level=3",
            [],
        )
        .unwrap();
    store.conn.execute("INSERT INTO learning_knowledge_adjustments(plan_id,node_key,field,old_value,new_value,actor,adjustment_version,created_at) VALUES(1,'weak','title','旧标题','调整后的标题','user',2,'now')", []).unwrap();
    let recalculated = get_report(&state, Some("8w"), None).unwrap();
    assert!(recalculated.recalculated);
    assert_ne!(recalculated.snapshot_id, Some(first_id));
    let restored = get_report(&state, Some("8w"), Some(first_id)).unwrap();
    assert!(!restored.recalculated);
    assert_eq!(
        serde_json::to_value(&restored.masteries).unwrap(),
        before["masteries"]
    );
    let saved: String = store
        .conn
        .query_row(
            "SELECT payload_json FROM learning_report_snapshots WHERE id=?1",
            [first_id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!saved.contains("snapshots"), "快照不得递归嵌入历史列表");
}
