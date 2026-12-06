use super::*;
use crate::backend::practice::subjective;
use crate::backend::providers::{self, ChatMessage};

fn generate_subjectives(
    app: &tauri::App<tauri::test::MockRuntime>,
    state: &PracticeState,
    plan_id: &str,
    feedback: &str,
) -> PracticeSetDetail {
    let started = generate(
        app.handle(),
        state,
        GenerateInput {
            plan_id: Some(plan_id.into()),
            subject_line: None,
            subject_stage: None,
            dungeon_run_id: None,
            stage_id: None,
            node_id: None,
            count: Some(2),
            difficulty: Some("adaptive".into()),
            feedback_mode: Some(feedback.into()),
            kinds: Some(vec!["short".into(), "essay".into()]),
            mode: None,
            variant_of: None,
            time_limit_minutes: None,
            pass_score_percent: None,
        },
    )
    .unwrap();
    let generated = wait_set(state, started.set.id);
    assert_eq!(generated.set.status, "ready", "{:?}", generated.set.error);
    assert_eq!(generated.questions.len(), 2);
    assert_eq!(generated.questions[0].kind, "short");
    assert_eq!(generated.questions[1].kind, "essay");
    assert_eq!(generated.questions[0].rubric.len(), 2);
    assert_eq!(generated.questions[0].rubric[0].points, 0.6);
    assert_eq!(generated.questions[0].rubric[1].points, 0.4);
    generated
}

fn wait_answer(state: &PracticeState, set_id: i64, question_id: i64) -> AnswerView {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(answer) = detail(state, set_id)
            .unwrap()
            .answers
            .into_iter()
            .find(|answer| answer.question_id == question_id)
        {
            if !["grading", "cancelling"].contains(&answer.status.as_str()) {
                return answer;
            }
        }
        assert!(Instant::now() < deadline, "主观评分未在限时内结束");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn subjective_rubrics_scores_citations_and_evidence_are_real() {
    let (app, state, _server, plan_id) = prepare();
    let generated = generate_subjectives(&app, &state, &plan_id, "immediate");
    assert_eq!(
        generated.questions[1]
            .rubric
            .iter()
            .map(|criterion| criterion.id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "process_analysis",
            "process_method",
            "process_steps",
            "process_verification"
        ]
    );
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let short = &generated.questions[0];
    let pending = ipc(
        &window,
        "submit_practice_answer",
        json!({"setId": generated.set.id, "questionId": short.id, "answer": "先验概率是看到证据前的判断，后验概率由新证据更新。"}),
    )
    .unwrap();
    assert_eq!(pending["answer"]["status"], "grading");
    let answer = wait_answer(&state, generated.set.id, short.id);
    assert_eq!(answer.status, "done");
    assert_eq!(answer.score, Some(0.8));
    assert_eq!(answer.max_score, Some(1.0));
    assert_eq!(answer.correct, Some(true));
    assert_eq!(answer.feedback["criteria"][0]["score"], 0.6);
    assert_eq!(answer.feedback["criteria"][1]["score"], 0.2);
    assert_eq!(answer.feedback["criteria"][0]["maxScore"], 0.6);
    assert_eq!(answer.feedback["citations"][0]["quote"], "先验概率");
    assert_eq!(
        answer.feedback["criteria"][0]["evidence"],
        "学生说明了资料中的核心概念"
    );
    assert_eq!(
        detail(&state, generated.set.id)
            .unwrap()
            .set
            .answered_questions,
        1
    );
    assert_eq!(
        detail(&state, generated.set.id).unwrap().set.score,
        Some(0.8)
    );
    assert_eq!(
        subjective::submit(
            app.handle(),
            &state,
            generated.set.id,
            short.id,
            json!("重复提交")
        )
        .unwrap_err()
        .code,
        "answer_already_graded"
    );

    let essay = &generated.questions[1];
    ipc(
        &window,
        "submit_practice_answer",
        json!({"setId": generated.set.id, "questionId": essay.id, "answer": "不知道"}),
    )
    .unwrap();
    let second = wait_answer(&state, generated.set.id, essay.id);
    assert_eq!(second.score, Some(0.2));
    assert_eq!(second.correct, Some(false));
    let completed = detail(&state, generated.set.id).unwrap();
    assert_eq!(completed.set.status, "completed");
    assert_eq!(completed.set.score, Some(1.0));
    assert_eq!(completed.set.max_score, Some(2.0));
    assert_eq!(completed.answered_question_ids.len(), 2);
    assert_eq!(mistakes(app.handle(), &state).unwrap().len(), 1);
    assert!(mistakes(app.handle(), &state).unwrap()[0]
        .reason
        .contains("未说明先验概率"));
    let store = state.store().unwrap();
    let scores = store
        .conn
        .prepare("SELECT score FROM learning_node_evidence WHERE kind = 'practice' ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get::<_, f64>(0))
        .unwrap()
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(scores, vec![0.8, 0.2]);
    drop(store);
    assert_eq!(
        subjective::submit(
            app.handle(),
            &state,
            generated.set.id,
            short.id,
            json!("重复提交")
        )
        .unwrap_err()
        .code,
        "set_not_ready"
    );
}

/// P-010：主观评分的模型原始终回文本含逐项得分与总体反馈——反馈公开前
/// 经 IPC 回传即等于提前泄题。deferred 练习与模拟考试的自测效度依赖
/// 该遮蔽，判分原文只能在反馈公开（集合完成或 immediate）后回传。
#[test]
fn grading_output_stays_masked_until_feedback_is_public() {
    let (app, state, _server, plan_id) = prepare();
    let generated = generate_subjectives(&app, &state, &plan_id, "deferred");
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let short = &generated.questions[0];
    let pending = ipc(
        &window,
        "submit_practice_answer",
        json!({"setId": generated.set.id, "questionId": short.id, "answer": "先验概率决定证据更新的起点。"}),
    )
    .unwrap();
    let request_id = pending["answer"]["requestId"].as_str().unwrap().to_string();
    assert!(
        request_id.starts_with(providers::GRADED_REQUEST_PREFIX),
        "{request_id}"
    );
    let graded = wait_answer(&state, generated.set.id, short.id);
    assert_eq!(graded.status, "done");
    // 判分已完成但集合尚未完成（deferred 统一反馈）——判分原文不得回传
    assert_eq!(
        detail(&state, generated.set.id).unwrap().set.status,
        "ready"
    );
    let masked = ipc(
        &window,
        "get_provider_chat",
        json!({"requestId": request_id}),
    )
    .unwrap();
    assert_eq!(masked["output"], "", "反馈公开前不得回传判分原文");
    // 第二题判分完成 → 集合完成 → 反馈公开，判分原文方可回传
    let essay = &generated.questions[1];
    ipc(
        &window,
        "submit_practice_answer",
        json!({"setId": generated.set.id, "questionId": essay.id, "answer": "先验概率影响证据更新。"}),
    )
    .unwrap();
    wait_answer(&state, generated.set.id, essay.id);
    assert_eq!(
        detail(&state, generated.set.id).unwrap().set.status,
        "completed"
    );
    let public = ipc(
        &window,
        "get_provider_chat",
        json!({"requestId": request_id}),
    )
    .unwrap();
    assert!(
        public["output"]
            .as_str()
            .unwrap_or_default()
            .contains("overallFeedback"),
        "反馈公开后应可回传判分原文：{public}"
    );
}

#[test]
fn subjective_cancellation_resume_and_reset_wait_for_the_grader() {
    let gate = Arc::new(AtomicBool::new(false));
    let (app, state, server, plan_id) = prepare_with_gate(Some(Arc::clone(&gate)), false);
    gate.store(true, Ordering::Release);
    let generated = generate_subjectives(&app, &state, &plan_id, "immediate");
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let short = &generated.questions[0];
    gate.store(false, Ordering::Release);
    let calls = server.request_count();
    let pending = ipc(
        &window,
        "submit_practice_answer",
        json!({"setId": generated.set.id, "questionId": short.id, "answer": "先验概率决定证据更新的起点。"}),
    )
    .unwrap();
    let answer_id = pending["answer"]["id"].as_i64().unwrap();
    let request_id = pending["answer"]["requestId"].as_str().unwrap().to_string();
    let deadline = Instant::now() + Duration::from_secs(5);
    while server.request_count() < calls + 1
        || providers::get_chat(&state.providers, &request_id)
            .is_err_and(|error| error.code == "not_found")
    {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let cancelling = ipc(
        &window,
        "cancel_practice_answer",
        json!({"answerId": answer_id}),
    )
    .unwrap();
    assert_eq!(cancelling["answers"][0]["status"], "cancelling");
    gate.store(true, Ordering::Release);
    let cancelled = wait_answer(&state, generated.set.id, short.id);
    assert_eq!(cancelled.status, "cancelled");
    assert_eq!(cancelled.score, None);
    assert_eq!(cancelled.response, "先验概率决定证据更新的起点。");
    ipc(
        &window,
        "resume_practice_answer",
        json!({"answerId": answer_id}),
    )
    .unwrap();
    let resumed = wait_answer(&state, generated.set.id, short.id);
    assert_eq!(resumed.status, "done");
    assert_eq!(resumed.score, Some(0.8));
    assert_eq!(resumed.request_id.as_deref(), Some("practice-grade-1-2"));
    assert_eq!(server.request_count(), calls + 2);
    assert_eq!(
        subjective::cancel(app.handle(), &state, answer_id)
            .unwrap_err()
            .code,
        "no_active_grading"
    );

    gate.store(false, Ordering::Release);
    let essay = &generated.questions[1];
    ipc(
        &window,
        "submit_practice_answer",
        json!({"setId": generated.set.id, "questionId": essay.id, "answer": "先验概率与后验概率的论证"}),
    )
    .unwrap();
    let stopping = state.shared();
    let worker = std::thread::spawn(move || stop(&stopping));
    std::thread::sleep(Duration::from_millis(20));
    gate.store(true, Ordering::Release);
    worker.join().unwrap().unwrap();
    state.store().unwrap().reset().unwrap();
    assert_eq!(
        detail(&state, generated.set.id).unwrap_err().code,
        "not_found"
    );
}

#[test]
fn interrupted_grading_reuses_a_completed_request_without_another_upstream_call() {
    let (app, state, server, plan_id) = prepare();
    let generated = generate_subjectives(&app, &state, &plan_id, "immediate");
    let question = &generated.questions[0];
    let store = state.store().unwrap();
    store.conn.execute(
        "INSERT INTO practice_answers (question_id, set_id, response_json, score, max_score, correct, feedback_json, status, grader_request_id, attempt, created_at) VALUES (?1, ?2, ?3, 0, 1, 0, '{\"status\":\"grading\"}', 'grading', 'practice-grade-1-1', 1, 'now')",
        params![question.id, generated.set.id, "\"先验概率是证据更新前的判断\""],
    ).unwrap();
    drop(store);
    let calls = server.request_count();
    let plan = learning::get(&state.learning, &plan_id).unwrap();
    let result = providers::stream_chat(
        app.handle(),
        &state.providers,
        "practice-grade-1-1",
        &plan.provider_id,
        &[ChatMessage {
            role: "system".into(),
            content: subjective::GRADING_SYSTEM.into(),
            ..Default::default()
        }],
        4096,
    )
    .unwrap();
    assert_eq!(result.status, "done");
    assert_eq!(server.request_count(), calls + 1);
    subjective::recover(app.handle(), &state).unwrap();
    assert_eq!(
        detail(&state, generated.set.id).unwrap().answers[0].status,
        "interrupted"
    );
    subjective::resume(app.handle(), &state, 1).unwrap();
    let answer = wait_answer(&state, generated.set.id, question.id);
    assert_eq!(answer.status, "done");
    assert_eq!(answer.score, Some(0.8));
    assert_eq!(answer.request_id.as_deref(), Some("practice-grade-1-1"));
    assert_eq!(server.request_count(), calls + 1);
    assert_eq!(
        subjective::resume(app.handle(), &state, 1).unwrap().answers[0].status,
        "done"
    );
    assert_eq!(server.request_count(), calls + 1);
}

// P-016 竞态：主观评分在模型返回 done 之后、落库之前被取消——二次取消检查
// （subjective.rs:492-497）命中，落库被 status='grading' 守卫拦下，fail() 把
// 评分终态记成 cancelled（不是 interrupted），但上游评分输出与用量已完整落库。
// 恢复必须复用该输出，不得再次调用评分模型（否则重复计费）。
#[test]
fn cancelled_grading_reuses_a_completed_request_without_another_upstream_call() {
    let (app, state, server, plan_id) = prepare();
    let generated = generate_subjectives(&app, &state, &plan_id, "immediate");
    let question = &generated.questions[0];
    let store = state.store().unwrap();
    store.conn.execute(
        "INSERT INTO practice_answers (question_id, set_id, response_json, score, max_score, correct, feedback_json, status, grader_request_id, attempt, error_code, error_message, created_at) VALUES (?1, ?2, ?3, 0, 1, 0, '{\"status\":\"grading\"}', 'cancelled', 'practice-grade-1-1', 1, 'cancelled', '主观评分已取消，未写入模型评分', 'now')",
        params![question.id, generated.set.id, "\"先验概率是证据更新前的判断\""],
    ).unwrap();
    drop(store);
    let calls = server.request_count();
    let plan = learning::get(&state.learning, &plan_id).unwrap();
    // 竞态终态：模型请求已完成并落库，评分结果被取消窗口丢弃
    let result = providers::stream_chat(
        app.handle(),
        &state.providers,
        "practice-grade-1-1",
        &plan.provider_id,
        &[ChatMessage {
            role: "system".into(),
            content: subjective::GRADING_SYSTEM.into(),
            ..Default::default()
        }],
        4096,
    )
    .unwrap();
    assert_eq!(result.status, "done");
    assert_eq!(server.request_count(), calls + 1);
    subjective::resume(app.handle(), &state, 1).unwrap();
    let answer = wait_answer(&state, generated.set.id, question.id);
    assert_eq!(answer.status, "done");
    assert_eq!(answer.score, Some(0.8));
    assert_eq!(answer.request_id.as_deref(), Some("practice-grade-1-1"));
    assert_eq!(
        server.request_count(),
        calls + 1,
        "恢复不得再次调用评分模型"
    );
}

#[test]
fn subjective_schema_migration_preserves_existing_objective_questions() {
    let store = Store::in_memory().unwrap();
    store
        .conn
        .execute("ALTER TABLE practice_questions DROP COLUMN rubric_json", [])
        .unwrap();
    store
        .conn
        .execute("ALTER TABLE practice_answers DROP COLUMN attempt", [])
        .unwrap();
    store
        .conn
        .execute("ALTER TABLE practice_answers DROP COLUMN error_code", [])
        .unwrap();
    store
        .conn
        .execute("ALTER TABLE practice_answers DROP COLUMN error_message", [])
        .unwrap();
    migrate(&store.conn).unwrap();
    store.conn.execute("INSERT INTO learning_plans (id, status, provider_id, input_json, created_at, updated_at) VALUES (1, 'done', 'p1', '{}', 'now', 'now')", []).unwrap();
    store.conn.execute("INSERT INTO practice_sets (mode, status, plan_id, provider_id, difficulty, feedback_mode, total_questions, created_at, updated_at) VALUES ('targeted', 'ready', 1, 'p1', 'adaptive', 'immediate', 1, 'now', 'now')", []).unwrap();
    store.conn.execute("INSERT INTO practice_questions (set_id, position, kind, prompt, options_json, answer_json, hint, explanation, citations_json, node_ids_json, difficulty) VALUES (1, 0, 'choice', '原题', '[]', '0', '', '', '[]', '[\"prob\"]', 1)", []).unwrap();
    store.conn.execute("INSERT INTO practice_answers (question_id, set_id, response_json, score, max_score, correct, feedback_json, status, created_at) VALUES (1, 1, '0', 1, 1, 1, '{}', 'done', 'now')", []).unwrap();
    let rubric: String = store
        .conn
        .query_row(
            "SELECT rubric_json FROM practice_questions WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rubric, "[]");
    let attempt: u32 = store
        .conn
        .query_row(
            "SELECT attempt FROM practice_answers WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(attempt, 1);
}

#[test]
fn invalid_model_scores_never_become_learning_evidence() {
    let (app, state, server, plan_id) = prepare();
    let generated = generate_subjectives(&app, &state, &plan_id, "immediate");
    let question = &generated.questions[0];
    let pending = subjective::submit(
        app.handle(),
        &state,
        generated.set.id,
        question.id,
        json!("评分溢出"),
    )
    .unwrap();
    assert_eq!(pending.answer.status, "grading");
    let failed = wait_answer(&state, generated.set.id, question.id);
    assert_eq!(failed.status, "failed");
    assert_eq!(failed.error.unwrap().code, "invalid_model_output");
    assert_eq!(failed.response, "评分溢出");
    assert_eq!(failed.score, None);
    assert_eq!(
        detail(&state, generated.set.id)
            .unwrap()
            .set
            .answered_questions,
        0
    );
    let store = state.store().unwrap();
    let evidence: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM learning_node_evidence WHERE kind = 'practice'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(evidence, 0);
    drop(store);
    let calls = server.request_count();
    subjective::resume(app.handle(), &state, pending.answer.id).unwrap();
    let failed = wait_answer(&state, generated.set.id, question.id);
    assert_eq!(failed.status, "failed");
    assert_eq!(failed.request_id.as_deref(), Some("practice-grade-1-2"));
    assert_eq!(server.request_count(), calls + 1);
    assert!(mistakes(app.handle(), &state).unwrap().is_empty());
}

#[test]
fn hints_mode_subjective_wrong_answer_stays_out_of_mistakes() {
    // 23#2：hints 模式承诺「只给提示不显示答案」——主观题判低分时总体反馈
    // 文本是答案信号，不得写入错题本（原实现只守卫客观题路径，主观 reason
    // 是完整模型反馈，会经错题本与错题变式提示词两个旁路泄露）
    let (app, state, _server, plan_id) = prepare();
    let generated = generate_subjectives(&app, &state, &plan_id, "hints");
    let question = &generated.questions[0];
    subjective::submit(
        app.handle(),
        &state,
        generated.set.id,
        question.id,
        json!("不知道"),
    )
    .unwrap();
    // hints 模式下 detail() 遮蔽已完成作答（03#2 口径，仅 pending 可见），
    // 等待终态直接查库
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let status: String = state
            .store()
            .unwrap()
            .conn
            .query_row(
                "SELECT status FROM practice_answers WHERE question_id = ?1",
                params![question.id],
                |row| row.get(0),
            )
            .unwrap();
        if status == "done" || status == "failed" {
            assert_eq!(status, "done");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "主观评分未在限时内结束（{status}）"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        mistakes(app.handle(), &state).unwrap().is_empty(),
        "hints 模式主观题错答不得进入错题本"
    );
}

#[test]
fn abandoning_a_failed_grading_closes_the_answer_at_zero() {
    // 123#7：主观评分永久失败缺终局出口——作答不能重答也不能删除，
    // 练习组永远差一题判分；显式放弃按 0 分收尾，feedback 标记 abandoned，
    // 不伪造模型评分
    let (app, state, _server, plan_id) = prepare();
    let generated = generate_subjectives(&app, &state, &plan_id, "immediate");
    let question = &generated.questions[0];
    let pending = subjective::submit(
        app.handle(),
        &state,
        generated.set.id,
        question.id,
        json!("评分溢出"),
    )
    .unwrap();
    let failed = wait_answer(&state, generated.set.id, question.id);
    assert_eq!(failed.status, "failed");
    let abandoned = subjective::abandon(app.handle(), &state, pending.answer.id).unwrap();
    assert_eq!(abandoned.set.answered_questions, 1);
    let view = abandoned
        .answers
        .iter()
        .find(|answer| answer.id == pending.answer.id)
        .unwrap();
    assert_eq!(view.status, "done");
    assert_eq!(view.score, Some(0.0));
    assert_eq!(view.correct, Some(false));
    assert_eq!(view.feedback["abandoned"], true);
    // 与未作答同口径（03#13-27）：无判分依据的 0 分不进错题本
    assert!(mistakes(app.handle(), &state).unwrap().is_empty());
    let store = state.store().unwrap();
    let (score, evidence): (f64, i64) = store
        .conn
        .query_row(
            "SELECT (SELECT COALESCE(SUM(score), 0) FROM practice_answers WHERE set_id = ?1 AND status = 'done'), (SELECT COUNT(*) FROM learning_node_evidence WHERE kind = 'practice' AND details_json LIKE '%\"abandoned\":true%')",
            params![generated.set.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(score, 0.0);
    assert!(evidence >= 1, "放弃的作答按 0 分写入掌握度证据");
    drop(store);
    // 已判分（done）再放弃：类型化拒绝
    assert_eq!(
        subjective::abandon(app.handle(), &state, pending.answer.id)
            .unwrap_err()
            .code,
        "answer_already_graded"
    );
}

#[test]
fn s10_specialized_rubrics_have_stable_dimensions_and_weights() {
    let composition =
        subjective::specialized_rubric("essay", Some("chinese"), "围绕坚持写一篇议论文", "")
            .unwrap();
    assert_eq!(
        composition
            .iter()
            .map(|criterion| criterion.id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "composition_content",
            "composition_structure",
            "composition_language",
            "composition_conventions",
        ]
    );
    assert!(composition[0].description.contains("内容"));
    assert!(composition[1].description.contains("结构"));
    assert!(composition[2].description.contains("语言"));
    assert!(composition[3].description.contains("规范"));
    subjective::validate_rubric(&composition).unwrap();
    let instruction = subjective::rubric_generation_instruction(Some("chinese"), "")
        .unwrap()
        .unwrap();
    assert!(instruction.contains("composition_content"));
    assert!(instruction.contains("composition_conventions"));
    assert!(instruction.contains("0.3"));

    let process =
        subjective::specialized_rubric("essay", Some("math"), "论述解题过程", "").unwrap();
    assert_eq!(
        process
            .iter()
            .map(|criterion| criterion.id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "process_analysis",
            "process_method",
            "process_steps",
            "process_verification",
        ]
    );
    assert!(process[2].description.contains("步骤"));
    assert!(process[3].description.contains("检验"));
    subjective::validate_rubric(&process).unwrap();
    assert_eq!(
        process
            .iter()
            .map(|criterion| criterion.points)
            .sum::<f64>(),
        1.0
    );
    assert!(subjective::specialized_rubric("short", Some("math"), "", "").is_none());
    assert!(subjective::specialized_rubric("essay", Some("history"), "", "").is_none());
}

#[test]
fn s10_composition_rubric_is_persisted_and_used_in_real_grading() {
    let (app, state, _server, plan_id) = prepare();
    {
        let store = state.store().unwrap();
        let input: String = store
            .conn
            .query_row(
                "SELECT input_json FROM learning_plans WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let mut input: Value = serde_json::from_str(&input).unwrap();
        input["goal"] = json!("语文写作：完成一篇中心明确、结构完整的议论文");
        store
            .conn
            .execute(
                "UPDATE learning_plans SET input_json = ?1 WHERE id = 1",
                params![serde_json::to_string(&input).unwrap()],
            )
            .unwrap();
    }
    let generated = generate_subjectives(&app, &state, &plan_id, "immediate");
    let essay = &generated.questions[1];
    assert_eq!(
        essay
            .rubric
            .iter()
            .map(|criterion| criterion.id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "composition_content",
            "composition_structure",
            "composition_language",
            "composition_conventions",
        ]
    );
    subjective::submit(
        app.handle(),
        &state,
        generated.set.id,
        essay.id,
        json!("不知道"),
    )
    .unwrap();
    let answer = wait_answer(&state, generated.set.id, essay.id);
    assert_eq!(answer.status, "done", "{:?}", answer.error);
    assert_eq!(answer.score, Some(0.2));
    assert_eq!(answer.feedback["criteria"].as_array().unwrap().len(), 4);
    assert_eq!(
        answer.feedback["criteria"][3]["id"],
        "composition_conventions"
    );
}

#[test]
fn s10_random_science_essay_scores_without_a_plan() {
    let (app, state, _server, _plan_id) = prepare();
    let started = generate(
        app.handle(),
        &state,
        GenerateInput {
            plan_id: None,
            subject_line: Some("physics".into()),
            subject_stage: Some("senior".into()),
            dungeon_run_id: None,
            stage_id: None,
            node_id: None,
            count: Some(1),
            difficulty: Some("adaptive".into()),
            feedback_mode: Some("immediate".into()),
            kinds: Some(vec!["essay".into()]),
            mode: Some("random".into()),
            variant_of: None,
            time_limit_minutes: None,
            pass_score_percent: None,
        },
    )
    .unwrap();
    let generated = wait_set(&state, started.set.id);
    assert_eq!(generated.set.status, "ready", "{:?}", generated.set.error);
    let question = &generated.questions[0];
    assert_eq!(
        question
            .rubric
            .iter()
            .map(|criterion| criterion.id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "process_analysis",
            "process_method",
            "process_steps",
            "process_verification",
        ]
    );
    subjective::submit(
        app.handle(),
        &state,
        generated.set.id,
        question.id,
        json!("不知道"),
    )
    .unwrap();
    let answer = wait_answer(&state, generated.set.id, question.id);
    assert_eq!(answer.status, "done", "{:?}", answer.error);
    assert_eq!(answer.score, Some(0.2));
    assert_eq!(answer.feedback["criteria"].as_array().unwrap().len(), 4);
    assert_eq!(answer.feedback["citations"], json!([]));
    let evidence: i64 = state
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT COUNT(*) FROM learning_node_evidence WHERE kind = 'practice'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(evidence, 0, "随机题组不得伪造方案掌握度证据");
}
