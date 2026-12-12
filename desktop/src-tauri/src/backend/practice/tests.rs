use super::super::learning::{self, PlanInput};
use super::super::materials;
use super::super::providers::test_support::{response, server, start_stream, TestServer};
use super::super::providers::{self, ChatMessage, ProfileInput};
use super::super::BackendState;
use super::*;
use serde_json::json;
use std::sync::Mutex;
use std::time::Instant;
use tauri::Manager;

mod exam_tests;
mod subjective_tests;
mod variant_tests;

fn setup() -> (tauri::App<tauri::test::MockRuntime>, PracticeState) {
    let state = PracticeState::for_tests().unwrap();
    let learning = state.learning.shared();
    let path = learning.database_path().to_path_buf();
    let app = tauri::test::mock_builder()
        .manage(BackendState {
            store: Mutex::new(state.store().unwrap()),
            materials: learning.material_state(),
            providers: learning.provider_state(),
            learning: learning.shared(),
            agent: crate::backend::agent::AgentState::for_tests().unwrap(),
            practice: state.shared(),
            review: crate::backend::review::ReviewState::new(&path, &learning),
            knowledge: crate::backend::knowledge::KnowledgeState::for_tests().unwrap(),
            community: crate::backend::community::CommunityState::for_tests().unwrap(),
            plugins: crate::backend::plugins::PluginState::for_tests().unwrap(),
            sharing: crate::backend::sharing::SharingState::new(&learning),
        })
        .invoke_handler(tauri::generate_handler![
            super::commands::generate_practice,
            super::commands::get_practice_set,
            super::commands::start_practice_exam_timer,
            super::commands::list_practice_history,
            super::commands::cancel_practice_generation,
            super::commands::resume_practice_generation,
            super::commands::submit_practice_answer,
            super::commands::submit_exam,
            super::commands::list_practice_mistakes,
            super::commands::set_practice_bookmark,
            super::commands::set_practice_mistake_mastered,
            super::commands::cancel_practice_answer,
            super::commands::resume_practice_answer,
            super::commands::abandon_practice_answer,
            super::commands::get_practice_answer_draft,
            super::commands::set_practice_answer_draft,
            super::commands::clear_practice_answer_draft,
            crate::backend::providers::commands::get_provider_chat,
        ])
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    // 注意：不在 setup 里建窗口——既有用例各自建「main」窗口（ipc 前置），
    // 这里重复建会 WebviewLabelAlreadyExists；需要窗口的新用例自行建
    (app, state)
}

fn ipc(
    window: &tauri::WebviewWindow<tauri::test::MockRuntime>,
    command: &str,
    arguments: serde_json::Value,
) -> std::result::Result<serde_json::Value, serde_json::Value> {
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
    .map(|body| body.deserialize::<serde_json::Value>().unwrap())
}

fn input(plan_id: &str, count: u32, kinds: Vec<&str>, feedback: &str) -> GenerateInput {
    GenerateInput {
        plan_id: Some(plan_id.into()),
        subject_line: None,
        subject_stage: None,
        dungeon_run_id: None,
        stage_id: None,
        node_id: None,
        count: Some(count),
        difficulty: Some("adaptive".into()),
        feedback_mode: Some(feedback.into()),
        kinds: Some(kinds.into_iter().map(str::to_owned).collect()),
        mode: None,
        variant_of: None,
        time_limit_minutes: None,
        pass_score_percent: None,
    }
}

fn model_server(
    material_id: i64,
    gate: Option<Arc<AtomicBool>>,
    invalid_citation: bool,
) -> TestServer {
    server(move |request, stream| {
        let body = if request.contains("学习测评评分器") {
            if let Some(gate) = &gate {
                start_stream(stream);
                let gate_deadline = Instant::now() + Duration::from_secs(5);
                while !gate.load(Ordering::Acquire) {
                    assert!(
                        Instant::now() < gate_deadline,
                        "测试门未在 5 秒内释放，可能前置断言已失败"
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            let grasp = if request.contains("评分溢出") {
                1.5
            } else if request.contains("不知道") {
                0.0
            } else {
                1.0
            };
            let specialized_ids = if request.contains("composition_content") {
                Some([
                    "composition_content",
                    "composition_structure",
                    "composition_language",
                    "composition_conventions",
                ])
            } else if request.contains("process_analysis") {
                Some([
                    "process_analysis",
                    "process_method",
                    "process_steps",
                    "process_verification",
                ])
            } else {
                None
            };
            let criteria = if let Some(ids) = specialized_ids {
                ids.into_iter().enumerate().map(|(index, id)| json!({
                    "id": id,
                    "score": if request.contains("不知道") { if index == 3 { 1.0 } else { 0.0 } } else if index == 0 { grasp } else { 0.5 },
                    "evidence": "学生作答中的可定位表现",
                    "feedback": "依据本维度说明已达成内容与下一步改进",
                })).collect::<Vec<_>>()
            } else {
                vec![
                    json!({"id": "concept", "score": grasp, "evidence": if grasp == 1.0 { "学生说明了资料中的核心概念" } else { "学生没有给出核心概念解释" }, "feedback": "检查是否准确解释先验概率"}),
                    json!({"id": "evidence", "score": 0.5, "evidence": "论证联系了部分资料依据", "feedback": "进一步结合原文说明证据如何改变判断"}),
                ]
            };
            json!({
                "criteria": criteria,
                "overallFeedback": if grasp == 1.0 { "概念解释完整，但论证依据还可更具体。" } else { "未说明先验概率与资料依据，需补充核心概念。" },
                "citations": if request.contains("随机理科过程题") { json!([]) } else { json!([{"materialId": material_id, "quote": "先验概率"}]) },
            })
        } else if request.contains("学习测评命题器") {
            if let Some(gate) = &gate {
                start_stream(stream);
                let gate_deadline = Instant::now() + Duration::from_secs(5);
                while !gate.load(Ordering::Acquire) {
                    assert!(
                        Instant::now() < gate_deadline,
                        "测试门未在 5 秒内释放，可能前置断言已失败"
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            if request.contains("学科随机练习题") {
                json!({"questions": [{
                    "kind": "essay", "prompt": "随机理科过程题：说明实验论证过程。", "options": [],
                    "answer": "参考论证过程", "hint": "写出依据与步骤", "explanation": "按过程检查回答",
                    "citations": [], "nodeIds": [], "difficulty": 3,
                    "rubric": [
                        {"id": "concept", "description": "通用概念", "points": 0.6},
                        {"id": "evidence", "description": "通用依据", "points": 0.4},
                    ],
                }]})
            } else if request.contains("变式练习") {
                if request.contains("原题型：short") {
                    json!({"questions": [{
                        "kind": "short", "prompt": "在新情境中说明为什么先验概率会改变证据更新后的判断。", "options": [],
                        "answer": "先验概率决定判断起点，新证据在此基础上更新为后验概率。",
                        "hint": "说明判断起点和更新过程", "explanation": "回答应准确联系先验、证据与后验。",
                        "citations": [{"materialId": material_id, "quote": "先验概率"}], "nodeIds": ["prob"], "difficulty": 2,
                        "rubric": [
                            {"id": "concept", "description": "准确解释资料中的核心概念", "points": 0.6},
                            {"id": "evidence", "description": "结合资料说明判断依据", "points": 0.4},
                        ],
                    }]})
                } else {
                    let nonce = request
                        .split("生成批次标识：")
                        .nth(1)
                        .and_then(|rest| rest.split('\n').next())
                        .unwrap_or("0");
                    let questions = (0..3).map(|index| json!({
                        "kind": "choice", "prompt": format!("变式情境 {}：在证据出现前应先确定什么？（批次 {nonce}）", index + 1),
                        "options": ["先验概率", "与证据无关的信息"], "answer": 0,
                        "hint": "考虑证据出现前的判断", "explanation": "新情境仍然检查先验概率的含义。",
                        "citations": [{"materialId": material_id, "quote": "先验概率"}], "nodeIds": ["prob"], "difficulty": 2,
                    })).collect::<Vec<_>>();
                    json!({"questions": if request.contains("生成 1 道") { vec![questions[0].clone()] } else { questions }})
                }
            } else if request.contains("题目类别：subjective") {
                let rubric = json!([
                    {"id": "concept", "description": "准确解释资料中的核心概念", "points": 0.6},
                    {"id": "evidence", "description": "结合资料说明判断依据", "points": 0.4},
                ]);
                let short = json!({
                    "kind": "short", "prompt": "为什么看到新证据前需要先确定先验概率？", "options": [],
                    "answer": "先验概率是引入新证据前的判断，贝叶斯更新以此为起点。",
                    "hint": "比较引入证据前后的判断", "explanation": "回答应说明先验概率与证据更新的关系。",
                    "citations": [{"materialId": material_id, "quote": "先验概率"}], "nodeIds": ["prob"], "difficulty": 2, "rubric": rubric,
                });
                let essay = json!({
                    "kind": "essay", "prompt": "论述先验概率如何影响新证据后的判断。", "options": [],
                    "answer": "应论述先验概率、证据与后验概率之间的关系，并结合资料说明。",
                    "hint": "从判断的起点和更新过程展开", "explanation": "回答应形成完整论证并联系资料依据。",
                    "citations": [{"materialId": material_id, "quote": "后验概率"}], "nodeIds": ["bayes"], "difficulty": 3, "rubric": rubric,
                });
                let single = if request.contains("Some([\\\"essay\\\"])") {
                    vec![essay.clone()]
                } else {
                    vec![short.clone()]
                };
                json!({"questions": if request.contains("生成 1 道") { single } else { vec![short, essay] }})
            } else {
                let quote = if invalid_citation {
                    "并非资料中的引用"
                } else {
                    "先验概率"
                };
                // 98#2：题干回显批次标识——跨集合查重生效后，确定性 mock 的
                // 重复输出会被判 invalid_model_output，按批次变化题干
                let nonce = request
                    .split("生成批次标识：")
                    .nth(1)
                    .and_then(|rest| rest.split('\n').next())
                    .unwrap_or("0")
                    .to_string();
                let choice = json!({
                    "kind": "choice", "prompt": format!("看到新证据之前的概率称为什么？（批次 {nonce}）"),
                    "options": ["先验概率", "条件概率"], "answer": 0,
                    "hint": "注意证据出现之前的时间点", "explanation": "资料将先验概率与后验概率区分开。",
                    "citations": if material_id > 0 { json!([{"materialId": material_id, "quote": quote}]) } else { json!([]) }, "nodeIds": ["prob"], "difficulty": 2,
                });
                let fill = json!({
                    "kind": "fill", "prompt": format!("结合新证据后更新的概率称为什么？（批次 {nonce}）"), "options": [],
                    "answer": "后验概率", "hint": "它是更新后的判断", "explanation": "资料中的后验概率对应更新后的判断。",
                    "citations": if material_id > 0 { json!([{"materialId": material_id, "quote": "后验概率"}]) } else { json!([]) }, "nodeIds": ["bayes"], "difficulty": 2,
                });
                let single = if request.contains("Some([\\\"fill\\\"])") {
                    vec![fill.clone()]
                } else {
                    vec![choice.clone()]
                };
                json!({"questions": if request.contains("生成 1 道") { single } else { vec![choice, fill] }})
            }
        } else if request.contains("构建知识图谱") {
            json!({"nodes": [
                {"id": "prob", "title": "概率", "summary": "真实概率节点", "difficulty": 1, "required": true, "estimatedMinutes": 15, "citations": if material_id > 0 { json!([{"materialId": material_id, "quote": "概率"}]) } else { json!([]) }},
                {"id": "bayes", "title": "贝叶斯定理", "summary": "真实贝叶斯节点", "difficulty": 2, "required": true, "estimatedMinutes": 15, "citations": if material_id > 0 { json!([{"materialId": material_id, "quote": "贝叶斯定理"}]) } else { json!([]) }},
            ], "edges": [{"from": "prob", "to": "bayes"}]})
        } else if request.contains("设计渐进学习阶段") {
            json!({"stages": [
                {"id": "stage-1", "title": "概率基础", "nodeIds": ["prob"], "difficulty": 1},
                {"id": "stage-2", "title": "贝叶斯更新", "nodeIds": ["bayes"], "difficulty": 2},
            ]})
        } else {
            let check = || json!({"status": "pass", "details": ""});
            json!({"report": {
                "dependency_closure": check(), "difficulty_step": check(), "cognitive_load": check(),
                "milestone_feasibility": check(), "gap_analysis": check(),
            }, "passed": true, "fixes": []})
        };
        let event =
            serde_json::to_string(&json!({"choices": [{"delta": {"content": body.to_string()}}]}))
                .unwrap();
        response(stream, "200 OK", &format!("data: {event}\n\ndata: {{\"usage\":{{\"prompt_tokens\":12,\"completion_tokens\":33}},\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n"));
    })
}

fn prepare_with_gate(
    gate: Option<Arc<AtomicBool>>,
    invalid_citation: bool,
) -> (
    tauri::App<tauri::test::MockRuntime>,
    PracticeState,
    TestServer,
    String,
) {
    let (app, state) = setup();
    let path = state.database_path.parent().unwrap().join("chapter.txt");
    std::fs::write(&path, "概率是可能性的度量。先验概率是在看到证据前的判断，后验概率结合新证据更新。贝叶斯定理连接先验与后验。").unwrap();
    let imported = materials::import_files(
        app.handle(),
        &state.learning.material_state(),
        vec![path.to_string_lossy().into_owned()],
    );
    let material_id = imported[0].material.as_ref().unwrap().id;
    materials::enqueue(app.handle(), &state.learning.material_state(), material_id).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while materials::detail(&state.learning.material_state(), material_id)
        .unwrap()
        .material
        .status
        != "parsed"
    {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let server = model_server(material_id, gate, invalid_citation);
    let profile = providers::upsert(
        app.handle(),
        &state.providers,
        ProfileInput {
            id: None,
            name: "练习测试".into(),
            preset: Some("custom".into()),
            kind: "本地模型".into(),
            protocol: "OpenAI Chat".into(),
            base_url: server.url(),
            default_model: "test-model".into(),
            models: vec!["test-model".into()],
            enabled: Some(true),
            note: None,
            api_key: Some("practice-test-token".into()),
        },
    )
    .unwrap();
    providers::set_active(app.handle(), &state.providers, &profile.id).unwrap();
    let plan = learning::start(
        app.handle(),
        &state.learning,
        PlanInput {
            goal: "掌握概率和贝叶斯定理".into(),
            level: "初学者".into(),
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
        let current = learning::get(&state.learning, &plan.id).unwrap();
        if !["running", "cancelling"].contains(&current.status.as_str()) {
            assert_eq!(current.status, "degraded", "{:?}", current.error);
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    learning::actions::adopt(app.handle(), &state.learning, &plan.id).unwrap();
    (app, state, server, plan.id)
}

fn prepare() -> (
    tauri::App<tauri::test::MockRuntime>,
    PracticeState,
    TestServer,
    String,
) {
    prepare_with_gate(None, false)
}

fn wait_set(state: &PracticeState, id: i64) -> PracticeSetDetail {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let detail = detail(state, id).unwrap();
        if !["generating", "cancelling"].contains(&detail.set.status.as_str()) {
            return detail;
        }
        assert!(Instant::now() < deadline, "练习生成未在限时内结束");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn practice_generation_metrics_are_migrated_and_included_in_backups() {
    let store = Store::in_memory().unwrap();
    let version: String = store
        .conn
        .query_row(
            "SELECT value FROM meta WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(version, "20");
    let table_exists: bool = store.conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'practice_generation_metrics')", [], |row| row.get(0)).unwrap();
    assert!(table_exists);
    assert!(crate::backend::backup::TABLES.contains(&"practice_generation_metrics"));
}

#[test]
fn per_question_generation_exposes_progress_and_retries_only_invalid_question() {
    let (app, state, _server, plan_id) = prepare();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls_in_server = calls.clone();
    let server = server(move |_request, stream| {
        let index = calls_in_server.fetch_add(1, Ordering::SeqCst);
        let body = if index == 0 {
            json!({"questions": [{"kind":"short","prompt":"无效题型","options":[],"answer":"答案","hint":"提示","explanation":"解析","citations":[],"nodeIds":["prob"],"rubric":[]}]})
        } else if index == 1 {
            json!({"questions": [{"kind":"choice","prompt":"首题：先验概率是什么？","options":["先验概率","条件概率"],"answer":0,"hint":"判断起点","explanation":"先验概率定义","citations":[{"materialId":1,"quote":"先验概率"}],"nodeIds":["prob"],"difficulty":2}]})
        } else {
            std::thread::sleep(Duration::from_millis(300));
            json!({"questions": [{"kind":"fill","prompt":"第二题：结合新证据后更新的概率称为什么？","options":[],"answer":"后验概率","hint":"更新后的判断","explanation":"后验概率定义","citations":[{"materialId":1,"quote":"后验概率"}],"nodeIds":["bayes"],"difficulty":2}]})
        };
        let event =
            serde_json::to_string(&json!({"choices": [{"delta": {"content": body.to_string()}}]}))
                .unwrap();
        response(stream, "200 OK", &format!("data: {event}\n\ndata: {{\"usage\":{{\"prompt_tokens\":12,\"completion_tokens\":33}},\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n"));
    });
    let profile = providers::upsert(
        app.handle(),
        &state.providers,
        ProfileInput {
            id: None,
            name: "逐题测试".into(),
            preset: Some("custom".into()),
            kind: "本地模型".into(),
            protocol: "OpenAI Chat".into(),
            base_url: server.url(),
            default_model: "test-model".into(),
            models: vec!["test-model".into()],
            enabled: Some(true),
            note: None,
            api_key: Some("practice-test-token".into()),
        },
    )
    .unwrap();
    providers::set_active(app.handle(), &state.providers, &profile.id).unwrap();
    let started = generate(
        app.handle(),
        &state,
        input(&plan_id, 2, vec!["choice", "fill"], "immediate"),
    )
    .unwrap();
    let partial = loop {
        let current = detail(&state, started.set.id).unwrap();
        if current.questions.len() == 1 || current.set.status != "generating" {
            break current;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(partial.set.status, "generating");
    assert_eq!(partial.questions.len(), 1, "首题校验通过即应可见");
    assert_eq!(partial.questions[0].prompt, "首题：先验概率是什么？");
    let completed = wait_set(&state, started.set.id);
    assert_eq!(completed.set.status, "ready");
    assert_eq!(completed.questions.len(), 2);
    assert_eq!(calls.load(Ordering::SeqCst), 3, "只有无效题重试");
    let store = state.store().unwrap();
    let (model_calls, retries, first_pass, first_at, ready_at): (i64, i64, i64, Option<String>, Option<String>) = store.conn.query_row(
        "SELECT model_calls, retry_count, first_pass_questions, first_question_at, ready_at FROM practice_generation_metrics WHERE set_id = ?1",
        params![started.set.id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
    ).unwrap();
    assert_eq!(model_calls, 3);
    assert_eq!(retries, 1);
    assert_eq!(first_pass, 1);
    assert!(first_at.is_some() && ready_at.is_some());
    let ready_events = store
        .events_since(0)
        .unwrap()
        .events
        .into_iter()
        .filter(|event| event.kind == "practice.question_ready")
        .count();
    assert_eq!(ready_events, 2);
}

#[test]
fn no_material_plan_generates_and_scores_objective_practice() {
    let (app, state) = setup();
    let server = model_server(0, None, false);
    let profile = providers::upsert(
        app.handle(),
        &state.providers,
        ProfileInput {
            id: None,
            name: "无资料练习".into(),
            preset: Some("custom".into()),
            kind: "本地模型".into(),
            protocol: "OpenAI Chat".into(),
            base_url: server.url(),
            default_model: "test-model".into(),
            models: vec!["test-model".into()],
            enabled: Some(true),
            note: None,
            api_key: None,
        },
    )
    .unwrap();
    providers::set_active(app.handle(), &state.providers, &profile.id).unwrap();
    let plan = learning::start(
        app.handle(),
        &state.learning,
        PlanInput {
            goal: "零基础了解概率".into(),
            level: "没有基础".into(),
            daily_minutes: 45,
            deadline: "2099-01-01".into(),
            material_ids: vec![],
            provider_id: None,
            milestone: None,
            milestone_date: None,
            intensity: None,
        },
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let current = learning::get(&state.learning, &plan.id).unwrap();
        if !["running", "cancelling"].contains(&current.status.as_str()) {
            assert!(
                ["done", "degraded"].contains(&current.status.as_str()),
                "{:?}",
                current.error
            );
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    learning::actions::adopt(app.handle(), &state.learning, &plan.id).unwrap();
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let started = ipc(
        &window,
        "generate_practice",
        json!({"input": input(&plan.id, 1, vec!["choice"], "immediate")}),
    )
    .unwrap();
    let id = started["set"]["id"].as_i64().unwrap();
    let generated = wait_set(&state, id);
    assert_eq!(generated.set.status, "ready", "{:?}", generated.set.error);
    assert!(generated.questions[0].citations.is_empty());
    let question = generated.questions[0].id;
    let answered = ipc(
        &window,
        "submit_practice_answer",
        json!({"setId": id, "questionId": question, "answer": 0}),
    )
    .unwrap();
    assert_eq!(answered["answer"]["correct"], true);
}

#[test]
fn objective_questions_use_real_citations_answers_mistakes_and_evidence() {
    let (app, state, server, plan_id) = prepare();
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let calls = server.request_count();
    assert_eq!(
        ipc(
            &window,
            "generate_practice",
            json!({"input": input(&plan_id, 21, vec!["choice"], "immediate")})
        )
        .unwrap_err()["code"],
        "invalid_question_count"
    );
    assert_eq!(
        ipc(
            &window,
            "generate_practice",
            json!({"input": input(&plan_id, 1, vec!["unknown"], "immediate")})
        )
        .unwrap_err()["code"],
        "unsupported_question_kind"
    );
    assert_eq!(
        ipc(
            &window,
            "generate_practice",
            json!({"input": {"planId": plan_id, "mode": "exam", "count": 2}})
        )
        .unwrap_err()["code"],
        "invalid_feedback_mode"
    );
    let started = ipc(
        &window,
        "generate_practice",
        json!({"input": input(&plan_id, 2, vec!["choice", "fill"], "immediate")}),
    )
    .unwrap();
    let id = started["set"]["id"].as_i64().unwrap();
    let generated = wait_set(&state, id);
    assert_eq!(generated.set.status, "ready");
    assert_eq!(generated.set.kinds, vec!["choice", "fill"]);
    assert_eq!(generated.questions.len(), 2);
    assert_eq!(generated.questions[0].options, vec!["先验概率", "条件概率"]);
    assert_eq!(generated.questions[0].hint, "注意证据出现之前的时间点");
    assert_eq!(generated.questions[0].citations[0].quote, "先验概率");
    assert_eq!(generated.questions[1].citations[0].quote, "后验概率");
    assert_eq!(server.request_count(), calls + 2);
    let choice = generated.questions[0].id;
    assert_eq!(
        ipc(
            &window,
            "submit_practice_answer",
            json!({"setId": id, "questionId": choice, "answer": "0"})
        )
        .unwrap_err()["code"],
        "invalid_answer"
    );
    let wrong = ipc(
        &window,
        "submit_practice_answer",
        json!({"setId": id, "questionId": choice, "answer": 1}),
    )
    .unwrap();
    assert_eq!(wrong["answer"]["correct"], false);
    assert_eq!(wrong["answer"]["feedback"]["answer"], 0);
    assert_eq!(wrong["set"]["maxScore"], 2.0);
    assert_eq!(
        ipc(
            &window,
            "submit_practice_answer",
            json!({"setId": id, "questionId": choice, "answer": 1})
        )
        .unwrap_err()["code"],
        "answer_already_graded"
    );
    ipc(
        &window,
        "set_practice_bookmark",
        json!({"questionId": choice, "bookmarked": true}),
    )
    .unwrap();
    assert!(
        ipc(&window, "get_practice_set", json!({"id": id})).unwrap()["questions"][0]["bookmarked"]
            .as_bool()
            .unwrap()
    );
    let right = ipc(
        &window,
        "submit_practice_answer",
        json!({"setId": id, "questionId": generated.questions[1].id, "answer": " 后验概率\n"}),
    )
    .unwrap();
    assert_eq!(right["answer"]["correct"], true);
    assert_eq!(right["set"]["status"], "completed");
    assert_eq!(right["set"]["score"], 1.0);
    assert_eq!(right["set"]["maxScore"], 2.0);
    let store = state.store().unwrap();
    let evidence: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM learning_node_evidence WHERE kind = 'practice'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(evidence, 2);
    drop(store);
    let mistakes = ipc(&window, "list_practice_mistakes", json!({})).unwrap();
    assert_eq!(mistakes.as_array().unwrap().len(), 1);
    assert_eq!(mistakes[0]["questionId"], choice);
    ipc(
        &window,
        "set_practice_mistake_mastered",
        json!({"questionId": choice, "mastered": true}),
    )
    .unwrap();
    let export = super::export_mistakes(app.handle(), &state).unwrap();
    assert_eq!(export["mistakes"][0]["mastered"], true);
    assert_eq!(
        ipc(&window, "list_practice_history", json!({}))
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn deferred_and_hint_feedback_do_not_reveal_answers_early() {
    let (app, state, _server, plan_id) = prepare();
    let deferred = generate(
        app.handle(),
        &state,
        input(&plan_id, 2, vec!["choice", "fill"], "deferred"),
    )
    .unwrap();
    let questions = wait_set(&state, deferred.set.id).questions;
    let pending = submit(
        app.handle(),
        &state,
        deferred.set.id,
        questions[0].id,
        json!(1),
    )
    .unwrap();
    assert_eq!(pending.answer.correct, None);
    assert_eq!(pending.answer.score, None);
    assert_eq!(pending.answer.feedback, json!({"status": "submitted"}));
    // 148#2：deferred 进行中返回考生本人作答原文（不含分数/对错/解析）
    let deferred_view = detail(&state, deferred.set.id).unwrap();
    assert!(!deferred_view.answers.is_empty(), "本人已提交作答应回显");
    // REVIEW：set 级累计分数逐题递增——统一反馈进行期不得公布，否则
    // diff 两次响应即可反推单题对错（123#1「载荷在场即泄露面」同族面）
    assert_eq!(
        deferred_view.set.score, None,
        "统一反馈进行期不得公布 set 级累计分数"
    );
    assert_eq!(
        deferred_view.set.max_score, None,
        "统一反馈进行期不得公布 set 级满分"
    );
    assert_eq!(pending.set.score, None, "提交响应同样不得带出累计分数");
    assert!(
        deferred_view
            .answers
            .iter()
            .all(|answer| answer.score.is_none()
                && answer.correct.is_none()
                && answer.feedback.get("answer").is_none()
                && answer.feedback.get("explanation").is_none()
                && answer.feedback.get("correct").is_none()),
        "遮蔽期内不得泄露判分信息"
    );
    // P-005：遮蔽期的反馈载荷保持对象形态（与 submit 响应的
    // {"status":"submitted"} 同口径）——原为 null，前端按非空对象读取其
    // 属性时抛 TypeError，整页落进错误页
    assert!(
        deferred_view
            .answers
            .iter()
            .all(|answer| answer.feedback.is_object()),
        "遮蔽期反馈载荷必须是对象，不能是 null"
    );
    assert_eq!(
        detail(&state, deferred.set.id)
            .unwrap()
            .answered_question_ids,
        vec![questions[0].id]
    );
    let completed = submit(
        app.handle(),
        &state,
        deferred.set.id,
        questions[1].id,
        json!("后验概率"),
    )
    .unwrap();
    assert_eq!(completed.answer.correct, Some(true));
    assert_eq!(completed.set.score, Some(1.0));
    assert_eq!(detail(&state, deferred.set.id).unwrap().answers.len(), 2);
    let hints = generate(
        app.handle(),
        &state,
        input(&plan_id, 1, vec!["choice"], "hints"),
    )
    .unwrap();
    let question = wait_set(&state, hints.set.id).questions.remove(0);
    let graded = submit(app.handle(), &state, hints.set.id, question.id, json!(0)).unwrap();
    assert_eq!(graded.answer.correct, None);
    assert_eq!(
        graded.answer.feedback,
        json!({"hint": "注意证据出现之前的时间点"})
    );
    let answer = &detail(&state, hints.set.id).unwrap().answers[0];
    assert_eq!(answer.correct, None);
    assert_eq!(answer.feedback.get("answer"), None);
    // 03#2：hints 模式连 set 级总分也不公布（完成页只显示完成题数）
    let masked = detail(&state, hints.set.id).unwrap();
    assert_eq!(masked.set.status, "completed");
    assert_eq!(masked.set.score, None);
    assert_eq!(masked.set.max_score, None);
}

#[test]
fn hints_mode_echoes_the_hint_while_the_set_is_still_running() {
    // P-006：hints 模式进行中 detail 必须回显提示——原先遮蔽分支把已答
    // 记录的 feedback 固定为 null 且不带 hint，提示只在整组完成后才出现，
    // 「只给一点提示」的承诺在作答后至整组完成前不可兑现
    let (app, state, _server, plan_id) = prepare();
    let hints = generate(
        app.handle(),
        &state,
        input(&plan_id, 2, vec!["choice", "fill"], "hints"),
    )
    .unwrap();
    let questions = wait_set(&state, hints.set.id).questions;
    assert_eq!(detail(&state, hints.set.id).unwrap().set.status, "ready");
    let graded = submit(
        app.handle(),
        &state,
        hints.set.id,
        questions[0].id,
        json!(0),
    )
    .unwrap();
    assert_eq!(
        graded.answer.feedback.get("hint"),
        Some(&json!("注意证据出现之前的时间点"))
    );
    // 整组尚未完成：进行中的详情同样带提示
    let view = detail(&state, hints.set.id).unwrap();
    assert_eq!(view.set.status, "ready");
    let answer = view
        .answers
        .iter()
        .find(|answer| answer.question_id == questions[0].id)
        .expect("已答记录必须回显");
    assert_eq!(
        answer.feedback.get("hint"),
        Some(&json!("注意证据出现之前的时间点"))
    );
    assert!(
        answer.feedback.get("answer").is_none(),
        "提示模式不得公布标准答案"
    );
    assert!(
        answer.feedback.get("explanation").is_none(),
        "提示模式不得公布解析"
    );
}

#[test]
fn frontend_practice_feedback_reads_are_null_safe() {
    // P-005：详情载荷的 feedback 允许为 null——渲染代码直接取属性会在
    // deferred/hints 模式下抛 TypeError，整页落进错误页
    let practice = include_str!("../../../../src/pages/Practice.tsx");
    let subjective = include_str!("../../../../src/components/SubjectivePractice.tsx");
    assert!(practice.contains("answer.feedback?.explanation"));
    assert!(practice.contains("answer.feedback?.hint"));
    assert!(practice.contains("answer?.feedback?.answer"));
    assert!(subjective.contains("answer.feedback?.overallFeedback"));
    assert!(subjective.contains("answer.feedback?.criteria?.map"));
    assert!(subjective.contains("answer.feedback?.hint"));
}

#[test]
fn deferred_feedback_masks_mistakes_and_evidence_until_the_set_completes() {
    // 150#8：deferred（非考试）集合承诺「全部完成后统一显示答案与解析」——
    // 进行期错题本/导出/掌握度证据不得泄露对错与解析，集合完成后才可见
    let (app, state, _server, plan_id) = prepare();
    let deferred = generate(
        app.handle(),
        &state,
        input(&plan_id, 2, vec!["choice", "fill"], "deferred"),
    )
    .unwrap();
    let questions = wait_set(&state, deferred.set.id).questions;
    // 答错第一题：错题行落库但集合未完成，不得对外可见
    let pending = submit(
        app.handle(),
        &state,
        deferred.set.id,
        questions[0].id,
        json!(1),
    )
    .unwrap();
    assert_eq!(pending.answer.correct, None, "进行期不得公布对错");
    assert!(
        mistakes(app.handle(), &state).unwrap().is_empty(),
        "deferred 集合进行中错题本不得出现该题与完整解析"
    );
    assert!(
        export_mistakes(app.handle(), &state).unwrap()["mistakes"]
            .as_array()
            .unwrap()
            .is_empty(),
        "deferred 集合进行中导出不得带出错题"
    );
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
    assert_eq!(evidence, 0, "deferred 集合进行中不得写掌握度证据");
    // 集合完成（统一反馈公开）后错题与掌握度证据才可见
    let completed = submit(
        app.handle(),
        &state,
        deferred.set.id,
        questions[1].id,
        json!("后验概率"),
    )
    .unwrap();
    assert_eq!(completed.set.status, "completed");
    assert_eq!(completed.answer.correct, Some(true));
    let listed = mistakes(app.handle(), &state).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].question_id, questions[0].id);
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
    assert_eq!(evidence, 2, "集合完成后按已答行补写掌握度证据");
}

#[test]
fn invalid_citations_roll_back_generation_and_resume_uses_a_new_attempt() {
    let (app, state, server, plan_id) = prepare_with_gate(None, true);
    let calls = server.request_count();
    let started = generate(
        app.handle(),
        &state,
        input(&plan_id, 2, vec!["choice", "fill"], "immediate"),
    )
    .unwrap();
    let failed = wait_set(&state, started.set.id);
    assert_eq!(failed.set.status, "failed");
    assert_eq!(failed.set.error.unwrap().code, "citation_mismatch");
    assert!(failed.questions.is_empty());
    assert_eq!(server.request_count(), calls + 2);
    resume(app.handle(), &state, started.set.id).unwrap();
    let failed = wait_set(&state, started.set.id);
    assert_eq!(failed.set.attempt, 2);
    assert_eq!(
        failed.set.request_id.as_deref(),
        Some(format!("practice-{}-2-q0-r1", started.set.id).as_str())
    );
    assert_eq!(server.request_count(), calls + 4);
}

#[test]
fn cancellation_stops_upstream_resume_and_reset_waits_for_workers() {
    let gate = Arc::new(AtomicBool::new(false));
    let (app, state, server, plan_id) = prepare_with_gate(Some(Arc::clone(&gate)), false);
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let calls = server.request_count();
    let started = generate(
        app.handle(),
        &state,
        input(&plan_id, 2, vec!["choice", "fill"], "immediate"),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let set = detail(&state, started.set.id).unwrap().set;
        if server.request_count() >= calls + 1
            && set.request_id.as_deref().is_some_and(|request| {
                providers::get_chat(&state.providers, request)
                    .is_ok_and(|result| result.status == "running")
            })
        {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let cancelling = ipc(
        &window,
        "cancel_practice_generation",
        json!({"id": started.set.id}),
    )
    .unwrap();
    assert_eq!(cancelling["set"]["status"], "cancelling");
    gate.store(true, Ordering::Release);
    let cancelled = wait_set(&state, started.set.id);
    assert_eq!(cancelled.set.status, "cancelled");
    assert!(cancelled.questions.is_empty());
    ipc(
        &window,
        "resume_practice_generation",
        json!({"id": started.set.id}),
    )
    .unwrap();
    let recovered = wait_set(&state, started.set.id);
    assert_eq!(recovered.set.status, "ready");
    assert_eq!(recovered.set.attempt, 2);
    assert_eq!(server.request_count(), calls + 3);
    gate.store(false, Ordering::Release);
    let another = generate(
        app.handle(),
        &state,
        input(&plan_id, 2, vec!["choice", "fill"], "immediate"),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while detail(&state, another.set.id)
        .unwrap()
        .set
        .request_id
        .is_none()
    {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let stopping = state.shared();
    let worker = std::thread::spawn(move || stop(&stopping));
    std::thread::sleep(Duration::from_millis(20));
    gate.store(true, Ordering::Release);
    worker.join().unwrap().unwrap();
    state.store().unwrap().reset().unwrap();
    assert_eq!(history(&state).unwrap().len(), 0);
    assert_eq!(
        learning::get(&state.learning, &plan_id).unwrap_err().code,
        "not_found"
    );
}

#[test]
fn recovery_reuses_completed_model_output_without_another_provider_call() {
    let (app, state, server, plan_id) = prepare();
    let plan = learning::get(&state.learning, &plan_id).unwrap();
    let timestamp = now().unwrap();
    let store = state.store().unwrap();
    store.conn.execute(
        "INSERT INTO practice_sets (mode, status, plan_id, stage_id, provider_id, difficulty, feedback_mode, kinds_json, total_questions, request_id, created_at, updated_at) VALUES ('targeted', 'generating', 1, NULL, ?1, 'adaptive', 'immediate', ?2, 2, 'practice-1-1', ?3, ?3)",
        params![plan.provider_id, serde_json::to_string(&vec!["choice", "fill"]).unwrap(), timestamp],
    ).unwrap();
    drop(store);
    let calls = server.request_count();
    let result = providers::stream_chat(
        app.handle(),
        &state.providers,
        "practice-1-1",
        &plan.provider_id,
        &[ChatMessage {
            role: "system".into(),
            content: GENERATION_SYSTEM.into(),
            ..Default::default()
        }],
        8192,
    )
    .unwrap();
    assert_eq!(result.status, "done");
    assert_eq!(server.request_count(), calls + 1);
    recover(app.handle(), &state).unwrap();
    assert_eq!(detail(&state, 1).unwrap().set.status, "interrupted");
    resume(app.handle(), &state, 1).unwrap();
    let recovered = wait_set(&state, 1);
    assert_eq!(recovered.set.status, "ready");
    assert_eq!(recovered.set.attempt, 1);
    assert_eq!(recovered.questions.len(), 2);
    assert_eq!(server.request_count(), calls + 1);
    assert_eq!(resume(app.handle(), &state, 1).unwrap().set.status, "ready");
    assert_eq!(server.request_count(), calls + 1);
}

// P-016：取消与模型完成的毫秒竞态——上游输出与用量已完整落库，集合终态
// 却是 cancelled（不是 interrupted）。恢复必须复用已完成的模型输出，不得
// 重新请求上游（否则同一批练习被完整重跑一遍并重复计费）
#[test]
fn cancelled_generation_reuses_the_completed_provider_output() {
    let (app, state, server, plan_id) = prepare();
    let plan = learning::get(&state.learning, &plan_id).unwrap();
    let timestamp = now().unwrap();
    let store = state.store().unwrap();
    store.conn.execute(
        "INSERT INTO practice_sets (mode, status, plan_id, stage_id, provider_id, difficulty, feedback_mode, kinds_json, total_questions, request_id, error_code, error_message, created_at, updated_at) VALUES ('targeted', 'cancelled', 1, NULL, ?1, 'adaptive', 'immediate', ?2, 2, 'practice-1-1', 'cancelled', '练习生成已取消，未写入模型结果', ?3, ?3)",
        params![plan.provider_id, serde_json::to_string(&vec!["choice", "fill"]).unwrap(), timestamp],
    ).unwrap();
    drop(store);
    let calls = server.request_count();
    // 竞态终态：模型请求已完成并落库，题目被取消窗口丢弃
    let result = providers::stream_chat(
        app.handle(),
        &state.providers,
        "practice-1-1",
        &plan.provider_id,
        &[ChatMessage {
            role: "system".into(),
            content: GENERATION_SYSTEM.into(),
            ..Default::default()
        }],
        8192,
    )
    .unwrap();
    assert_eq!(result.status, "done");
    assert_eq!(server.request_count(), calls + 1);
    resume(app.handle(), &state, 1).unwrap();
    let recovered = wait_set(&state, 1);
    assert_eq!(recovered.set.status, "ready");
    assert_eq!(recovered.set.attempt, 1);
    assert_eq!(recovered.set.request_id.as_deref(), Some("practice-1-1"));
    assert_eq!(recovered.questions.len(), 2);
    assert_eq!(server.request_count(), calls + 1, "恢复不得再次请求上游");
}

#[test]
fn stage_scope_is_enforced_against_model_node_ids() {
    let (app, state, _server, plan_id) = prepare();
    let mut scoped = input(&plan_id, 1, vec!["choice"], "immediate");
    scoped.stage_id = Some("stage-1".into());
    let started = generate(app.handle(), &state, scoped.clone()).unwrap();
    assert_eq!(wait_set(&state, started.set.id).set.status, "ready");
    scoped.stage_id = Some("stage-2".into());
    let started = generate(app.handle(), &state, scoped).unwrap();
    let rejected = wait_set(&state, started.set.id);
    assert_eq!(rejected.set.status, "failed");
    assert_eq!(rejected.set.error.unwrap().code, "invalid_model_output");
    assert!(rejected.questions.is_empty());
}

#[test]
fn migration_preserves_the_objective_question_kind_configuration() {
    let store = Store::in_memory().unwrap();
    store
        .conn
        .execute("ALTER TABLE practice_sets DROP COLUMN kinds_json", [])
        .unwrap();
    migrate(&store.conn).unwrap();
    store.conn.execute("INSERT INTO learning_plans (id, status, provider_id, input_json, created_at, updated_at) VALUES (1, 'done', 'p1', '{}', 'now', 'now')", []).unwrap();
    store.conn.execute("INSERT INTO practice_sets (mode, status, plan_id, provider_id, difficulty, feedback_mode, total_questions, created_at, updated_at) VALUES ('targeted', 'ready', 1, 'p1', 'adaptive', 'immediate', 1, 'now', 'now')", []).unwrap();
    let kinds: String = store
        .conn
        .query_row(
            "SELECT kinds_json FROM practice_sets WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Vec<String>>(&kinds).unwrap(),
        vec!["choice", "fill"]
    );
}

#[test]
fn node_scope_is_validated_persisted_and_enforced_in_real_generation() {
    let (app, state, _server, plan_id) = prepare();
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let mut request = input(&plan_id, 1, vec!["choice"], "immediate");
    request.stage_id = Some("stage-1".into());
    request.node_id = Some("prob".into());
    let prompt = generation_prompt(
        &learning::get(&state.learning, &plan_id).unwrap(),
        &[],
        &request,
        &HashSet::from(["prob".to_string()]),
        None,
        &[],
    )
    .unwrap();
    assert!(prompt.contains("\"id\":\"prob\""));
    assert!(!prompt.contains("\"id\":\"cond\""));
    request.node_id = Some("bayes".into());
    let error = ipc(&window, "generate_practice", json!({"input":request})).unwrap_err();
    assert_eq!(error["code"], "invalid_practice_scope");
    request.node_id = Some("prob".into());
    let started = ipc(&window, "generate_practice", json!({"input":request})).unwrap();
    assert_eq!(started["set"]["nodeId"], "prob");
    let generated = wait_set(&state, started["set"]["id"].as_i64().unwrap());
    assert_eq!(generated.set.status, "ready", "{:?}", generated.set.error);
    assert_eq!(generated.set.node_id.as_deref(), Some("prob"));
    assert!(generated
        .questions
        .iter()
        .all(|question| question.node_ids == vec!["prob"]));
    let history = ipc(&window, "list_practice_history", json!({})).unwrap();
    assert!(history
        .as_array()
        .unwrap()
        .iter()
        .any(|set| set["id"] == started["set"]["id"] && set["nodeId"] == "prob"));
}

#[test]
fn frontend_mixed_objective_questions_share_one_index_domain() {
    let source = include_str!("../../../../src/pages/Practice.tsx");
    assert!(!source.contains("const question = detail.questions[index]"));
    assert!(!source.contains("const question = detail?.questions[index]"));
    assert!(
        source.matches("objectiveQuestions[index]").count() >= 3,
        "显示、提交与收藏必须使用同一道过滤后的客观题"
    );
}

#[test]
fn frontend_objective_answers_restore_saved_responses() {
    let source = include_str!("../../../../src/pages/Practice.tsx");
    assert!(source.contains(
        "const selectedValue = selected ?? (typeof answer?.response === 'number' ? answer.response : null)"
    ));
    assert!(source.contains(
        "value={answered && typeof answer?.response === 'string' ? answer.response : textAnswer}"
    ));
}

// P-069：交卷写事务用 BEGIN IMMEDIATE 取写锁——备份导入/VACUUM/重置的
// 长写事务期间，同步命令在主线程上等待 busy_timeout（10 秒），窗口被
// 系统标记「未响应」。回归守卫盯住命令声明本身（运行时无法从返回值
// 观察执行线程）。
#[test]
fn practice_answer_command_is_declared_async() {
    let source = include_str!("commands.rs");
    let declaration = source
        .split("#[tauri::command")
        .find(|chunk| chunk.contains("pub async fn submit_practice_answer"))
        .unwrap_or_else(|| panic!("未找到 submit_practice_answer 的命令声明"));
    assert!(
        declaration.starts_with("(async)]"),
        "submit_practice_answer 必须标注 #[tauri::command(async)]，否则按 Tauri 2 语义在主线程同步执行，实际：{declaration}"
    );
}

// S0-②（B-s14）：随机模式的领域与学段必须落在白名单内——此前只检查
// subject_line 非空，取值原样进入 stage_id 与出题提示词；练习页开放入口后
// 这两项是用户可选入参，后端必须守住（P1 后端守卫优先）
fn random_input(subject_line: Option<&str>, subject_stage: Option<&str>) -> GenerateInput {
    GenerateInput {
        plan_id: None,
        subject_line: subject_line.map(str::to_owned),
        subject_stage: subject_stage.map(str::to_owned),
        stage_id: None,
        dungeon_run_id: None,
        node_id: None,
        count: Some(1),
        difficulty: Some("adaptive".into()),
        feedback_mode: Some("immediate".into()),
        kinds: Some(vec!["choice".into()]),
        mode: Some("random".into()),
        variant_of: None,
        time_limit_minutes: None,
        pass_score_percent: None,
    }
}

#[test]
fn random_mode_rejects_unknown_subject_line_and_stage() {
    let (app, _state) = setup();
    // 本用例需要窗口走 IPC：MockRuntime 不自带窗口，自行建「main」
    tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let window = app.get_webview_window("main").unwrap();
    assert_eq!(
        ipc(
            &window,
            "generate_practice",
            json!({ "input": random_input(Some("klingon"), None) })
        )
        .unwrap_err()["code"],
        "invalid_subject"
    );
    // 缺省学段允许（按 senior），但显式越界值必须拒绝
    assert_eq!(
        ipc(
            &window,
            "generate_practice",
            json!({ "input": random_input(Some("math"), Some("college")) })
        )
        .unwrap_err()["code"],
        "invalid_stage"
    );
    assert_eq!(
        ipc(
            &window,
            "generate_practice",
            json!({ "input": random_input(None, None) })
        )
        .unwrap_err()["code"],
        "invalid_subject"
    );
}

// S0-②（D-13）：随机题组（plan_id 为 NULL）答错后，错题本与导出仍可用。
// 旧实现把 s.plan_id 按非空 i64 读取，NULL 触发 FromSqlError::InvalidType
// → storage_failed，练习页因 Promise.all 整页无数据且永不自愈
#[test]
fn mistakes_survive_random_sets_with_null_plan() {
    let (app, state) = setup();
    // 本用例需要窗口走 IPC：MockRuntime 不自带窗口，自行建「main」
    tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let window = app.get_webview_window("main").unwrap();
    let set_id = {
        let store = state.store().unwrap();
        store
            .conn
            .execute(
                "INSERT INTO practice_sets (mode, status, plan_id, stage_id, provider_id, difficulty, feedback_mode, kinds_json, total_questions, created_at, updated_at) VALUES ('random', 'ready', NULL, 'random:math:senior', 'test-provider', 'adaptive', 'immediate', '[\"choice\"]', 1, '2026-12-06T00:00:00Z', '2026-12-06T00:00:00Z')",
                [],
            )
            .unwrap();
        let set_id = store.conn.last_insert_rowid();
        store
            .conn
            .execute(
                "INSERT INTO practice_questions (set_id, position, kind, prompt, options_json, answer_json, hint, explanation, citations_json, node_ids_json, difficulty) VALUES (?1, 0, 'choice', '1+1=?', '[\"2\",\"3\"]', '0', '', '因为 1+1=2', '[]', '[]', 1)",
                [&set_id],
            )
            .unwrap();
        set_id
    };
    let question_id: i64 = {
        let store = state.store().unwrap();
        store
            .conn
            .query_row(
                "SELECT id FROM practice_questions WHERE set_id = ?1",
                [set_id],
                |row| row.get(0),
            )
            .unwrap()
    };
    let submitted = ipc(
        &window,
        "submit_practice_answer",
        json!({ "setId": set_id, "questionId": question_id, "answer": 1 }),
    )
    .unwrap();
    assert_eq!(submitted["answer"]["correct"], false);
    let mistakes = ipc(&window, "list_practice_mistakes", json!({})).unwrap();
    let list = mistakes.as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["questionId"], question_id);
    // 随机题组无方案锚定：视图层以空串表达（与 set_row 口径一致），不得报错
    assert_eq!(list[0]["planId"], "");
    let export = super::export_mistakes(app.handle(), &state).unwrap();
    assert_eq!(export["mistakes"].as_array().unwrap().len(), 1);
}

// S1-c（D-14）：秘境题组不出现在练习页历史；只在「所属运行正在进行且是
// 当前层」时可作答——运行结束或被顶替后作答返回 dungeon_set_closed
#[test]
fn dungeon_bound_sets_are_isolated_from_practice_page() {
    let (app, state) = setup();
    // 本用例需要窗口走 IPC：自行建「main」（既有用例各自建窗，setup 不建）
    tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let window = app.get_webview_window("main").unwrap();
    let now = "2026-12-06T00:00:00Z";
    let (set_id, question_id, closed_run_id) = {
        let store = state.store().unwrap();
        // 一套「属于已结束秘境」的题组
        store
            .conn
            .execute(
                "INSERT INTO game_dungeon_runs (line, stage, status, current_layer, total_layers, lives, layer_kind, layer_set_id, created_at, updated_at) VALUES ('math', 'senior', 'abandoned', 1, 3, 0, 'normal', NULL, ?1, ?1)",
                params![now],
            )
            .unwrap();
        let closed_run = store.conn.last_insert_rowid();
        store
            .conn
            .execute(
                "INSERT INTO practice_sets (mode, status, plan_id, stage_id, provider_id, difficulty, feedback_mode, kinds_json, total_questions, dungeon_run_id, created_at, updated_at) VALUES ('random', 'ready', NULL, 'random:math:senior', 'test', 'adaptive', 'immediate', '[\"choice\"]', 1, ?1, ?2, ?2)",
                params![closed_run, now],
            )
            .unwrap();
        let set_id = store.conn.last_insert_rowid();
        store
            .conn
            .execute(
                "INSERT INTO practice_questions (set_id, position, kind, prompt, options_json, answer_json, hint, explanation, citations_json, node_ids_json, difficulty) VALUES (?1, 0, 'choice', '2+2=?', '[\"4\",\"5\"]', '0', '', '4', '[]', '[]', 1)",
                params![set_id],
            )
            .unwrap();
        let question_id: i64 = store
            .conn
            .query_row(
                "SELECT id FROM practice_questions WHERE set_id = ?1",
                params![set_id],
                |row| row.get(0),
            )
            .unwrap();
        (set_id, question_id, closed_run)
    };
    // 练习页历史不列秘境题组
    let history = ipc(&window, "list_practice_history", json!({})).unwrap();
    assert!(history
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["id"] != set_id));
    // 已结束运行的题组：作答被拒绝
    let error = ipc(
        &window,
        "submit_practice_answer",
        json!({ "setId": set_id, "questionId": question_id, "answer": 1 }),
    )
    .unwrap_err();
    assert_eq!(error["code"], "dungeon_set_closed");
    // 把运行改回进行中且当前层指向本题组：作答放行
    {
        let store = state.store().unwrap();
        store
            .conn
            .execute(
                "UPDATE game_dungeon_runs SET status = 'active', layer_set_id = ?1 WHERE id = ?2",
                params![set_id, closed_run_id],
            )
            .unwrap();
    }
    let submitted = ipc(
        &window,
        "submit_practice_answer",
        json!({ "setId": set_id, "questionId": question_id, "answer": 0 }),
    )
    .unwrap();
    assert_eq!(submitted["answer"]["correct"], true);
}
