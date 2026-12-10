use super::super::providers::test_support::{response, server, start_stream, TestServer};
use super::super::providers::{self, ChatMessage, ProfileInput};
use super::super::BackendState;
use super::*;
use serde_json::json;
use std::time::Duration;

fn setup() -> (tauri::App<tauri::test::MockRuntime>, LearningState) {
    let learning = LearningState::for_tests().unwrap();
    let path = learning.database_path().to_path_buf();
    let providers = learning.provider_state();
    let materials = learning.material_state();
    let app = tauri::test::mock_builder()
        .manage(BackendState {
            store: Mutex::new(learning.store().unwrap()),
            materials: learning.materials.shared(),
            providers: learning.providers.shared(),
            learning: learning.shared(),
            // 12#18：filler 状态与主 LearningState 共用同一 database_path，
            // 对齐生产 assemble 的“全状态同路径”装配
            agent: crate::backend::agent::AgentState::new(&path, &providers, &learning),
            practice: crate::backend::practice::PracticeState::new(&path, &providers, &learning),
            review: crate::backend::review::ReviewState::new(&path, &learning),
            knowledge: crate::backend::knowledge::KnowledgeState::new(
                &path, &providers, &materials,
            ),
            community: crate::backend::community::CommunityState::new(&path),
            plugins: crate::backend::plugins::PluginState::new(&path).unwrap(),
            sharing: crate::backend::sharing::SharingState::new(&learning),
        })
        .invoke_handler(tauri::generate_handler![
            super::commands::start_learning_plan,
            super::commands::list_learning_plans,
            super::commands::get_learning_plan,
            super::commands::cancel_learning_plan,
            super::commands::resume_learning_plan,
            super::commands::adopt_learning_plan,
            super::commands::regenerate_learning_plan,
            super::commands::get_knowledge_overview,
            super::commands::get_knowledge_path,
            super::commands::add_knowledge_task,
            super::commands::get_reading_progress,
            super::commands::set_reading_progress,
            super::commands::get_lecture,
            super::commands::generate_lecture,
            super::commands::cancel_lecture,
            super::commands::save_study_note,
        ])
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    (app, learning)
}

fn input(material_id: i64) -> PlanInput {
    let mut deadline = validate::today();
    for _ in 0..5 {
        deadline = deadline.next_day().unwrap();
    }
    PlanInput {
        goal: "掌握贝叶斯定理并应用于分类".into(),
        level: "了解基础概率，不熟悉贝叶斯应用".into(),
        daily_minutes: 45,
        deadline: deadline.to_string(),
        material_ids: vec![material_id],
        provider_id: None,
        milestone: Some("完成一次分类练习".into()),
        milestone_date: None,
        intensity: None,
    }
}

fn add_material(app: &tauri::App<tauri::test::MockRuntime>, state: &LearningState) -> i64 {
    let path = state._guard.as_ref().unwrap().path().join("chapter.txt");
    std::fs::write(
        &path,
        "概率 条件概率 独立性 贝叶斯定理 先验 似然 后验 分类 模型评估。每个概念都有教材原文。",
    )
    .unwrap();
    let imported = super::super::materials::import_files(
        app.handle(),
        &state.materials,
        vec![path.to_string_lossy().into_owned()],
    );
    let id = imported[0].material.as_ref().unwrap().id;
    super::super::materials::enqueue(app.handle(), &state.materials, id).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let detail = super::super::materials::detail(&state.materials, id).unwrap();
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
    state: &LearningState,
    url: &str,
) -> String {
    let profile = providers::upsert(
        app.handle(),
        &state.providers,
        ProfileInput {
            id: None,
            name: "学习生成测试".into(),
            preset: Some("custom".into()),
            kind: "本地模型".into(),
            protocol: "OpenAI Chat".into(),
            base_url: url.into(),
            default_model: "test-model".into(),
            models: vec!["test-model".into()],
            enabled: Some(true),
            note: None,
            api_key: Some("learning-test-token".into()),
        },
    )
    .unwrap();
    providers::set_active(app.handle(), &state.providers, &profile.id).unwrap();
    profile.id
}

fn model_server(material_id: i64, cyclic: bool) -> TestServer {
    server(move |request, stream| {
        let body = if request.contains("自学讲义") {
            json!({
                "title": "原生讲义",
                "overview": "由真实协议响应返回的概念概述",
                "sections": [{"heading": "真实概念", "content": "依据资料生成的讲义正文"}],
                "examples": [{"title": "真实例题", "content": "例题与解答"}],
                "checkpoints": [{"question": "检查问题", "answer": "检查答案"}],
                "citations": if material_id > 0 { json!([{"materialId": material_id, "quote": "概率"}]) } else { json!([]) },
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
                        "citations": if material_id > 0 { json!([{"materialId": material_id, "quote": title}]) } else { json!([]) },
                    })
                })
                .collect::<Vec<_>>();
            let mut edges = vec![
                ("prob", "bayes"),
                ("cond", "bayes"),
                ("indep", "likelihood"),
                ("bayes", "posterior"),
                ("prior", "classify"),
                ("likelihood", "classify"),
            ];
            if cyclic {
                edges.push(("evaluation", "prob"));
                edges.push(("posterior", "evaluation"));
            }
            json!({
                "nodes": nodes,
                "edges": edges.into_iter().map(|(from, to)| json!({"from": from, "to": to})).collect::<Vec<_>>(),
            })
        } else if request.contains("设计渐进学习阶段") {
            json!({"stages": [
                {"id": "stage-1", "title": "概率基础", "nodeIds": ["prob", "cond", "indep"], "difficulty": 1},
                {"id": "stage-2", "title": "贝叶斯更新", "nodeIds": ["bayes", "prior", "likelihood"], "difficulty": 2},
                {"id": "stage-3", "title": "分类与评估", "nodeIds": ["posterior", "classify", "evaluation"], "difficulty": 3},
            ]})
        } else {
            let check = || json!({"status": "pass", "details": ""});
            json!({
                "report": {
                    "dependency_closure": check(), "difficulty_step": check(), "cognitive_load": check(),
                    "milestone_feasibility": check(), "gap_analysis": check(),
                },
                "passed": true,
                "fixes": [],
            })
        };
        let event =
            serde_json::to_string(&json!({"choices": [{"delta": {"content": body.to_string()}}]}))
                .unwrap();
        response(stream, "200 OK", &format!("data: {event}\n\ndata: {{\"usage\":{{\"prompt_tokens\":12,\"completion_tokens\":33}},\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n"));
    })
}

fn wait_terminal(state: &LearningState, id: &str) -> Plan {
    wait_plan(state, id, true)
}

/// 26#6：成功路径用 wait_terminal——failed 终态立即带根因失败，原先静默
/// 返回会让后续断言在错误前提下间接失败，诊断离根因更远；
/// expect_failure 供依赖环等"以 failed 为正确结局"的用例取回终态自行断言
fn wait_plan(state: &LearningState, id: &str, expect_failure: bool) -> Plan {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let plan = get(state, id).unwrap();
        if !["running", "cancelling"].contains(&plan.status.as_str()) {
            if plan.status == "failed" && !expect_failure {
                panic!(
                    "学习生成 failed（{}：{}）",
                    plan.error
                        .as_ref()
                        .map(|error| error.code.as_str())
                        .unwrap_or("?"),
                    plan.error
                        .as_ref()
                        .map(|error| error.message.as_str())
                        .unwrap_or("?")
                );
            }
            return plan;
        }
        assert!(Instant::now() < deadline, "学习生成未在限时内结束");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn eight_steps_use_real_model_results_and_actual_usage() {
    let (app, state) = setup();
    let material_id = add_material(&app, &state);
    let server = model_server(material_id, false);
    configure_provider(&app, &state, &server.url());
    let started = start(app.handle(), &state, input(material_id)).unwrap();
    let plan = wait_terminal(&state, &started.id);
    assert_eq!(plan.status, "degraded", "{:?}", plan.error);
    assert_eq!(plan.progress, 100);
    assert!(plan.steps.iter().all(|step| step.status == "done"));
    assert_eq!(server.request_count(), 3, "{:?}", plan.error);
    let result = plan.result.unwrap();
    assert_eq!(result.graph.nodes.len(), 9);
    assert_eq!(result.stages.len(), 3);
    assert_eq!(result.schedule.total_minutes, 135);
    assert!(result
        .schedule
        .entries
        .iter()
        .all(|entry| entry.minutes <= 45));
    assert!(result.validation.passed);
    assert!(result
        .warnings
        .iter()
        .any(|warning| warning.contains("外部资源检索")));
    assert_eq!(result.resources["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        result.resources["items"][0]["materialId"],
        json!(material_id)
    );
    for step in plan.steps.iter().filter(|step| step.request_id.is_some()) {
        assert_eq!(step.usage.as_ref().unwrap().output_tokens, Some(33));
        assert_eq!(step.upstream_attempts, Some(1));
    }
    assert_eq!(plan.steps[2].request_id.as_deref(), Some("plan-1-3-1"));
    assert_eq!(plan.steps[3].request_id.as_deref(), Some("plan-1-4-1"));
    assert_eq!(plan.steps[6].request_id.as_deref(), Some("plan-1-7-1"));
    let resumed = resume(app.handle(), &state, &started.id).unwrap();
    assert_eq!(resumed.status, "degraded");
    assert_eq!(server.request_count(), 3);
    let events = state.store().unwrap().events_since(0).unwrap();
    for index in 0..STEP_NAMES.len() {
        for kind in ["plan.step_started", "plan.step_completed"] {
            assert!(
                events.events.iter().any(|event| {
                    event.kind == kind && event.payload["stepIndex"] == json!(index)
                }),
                "缺少 {kind} / step {index}"
            );
        }
    }
    assert_eq!(events.events.last().unwrap().kind, "plan.degraded");
    assert_eq!(
        super::super::materials::delete(app.handle(), &state.materials, material_id)
            .unwrap_err()
            .code,
        "material_in_use"
    );
}

#[test]
fn no_material_plan_runs_through_adoption_and_lecture_generation() {
    let (app, state) = setup();
    let server = model_server(0, false);
    configure_provider(&app, &state, &server.url());
    let mut input = input(0);
    input.material_ids.clear();
    let started = start(app.handle(), &state, input).unwrap();
    let plan = wait_terminal(&state, &started.id);
    assert!(
        ["done", "degraded"].contains(&plan.status.as_str()),
        "{:?}",
        plan.error
    );
    let result = plan.result.as_ref().unwrap();
    assert!(result.resources["items"].as_array().unwrap().is_empty());
    assert!(result
        .graph
        .nodes
        .iter()
        .all(|node| node.citations.is_empty()));
    actions::adopt(app.handle(), &state, &plan.id).unwrap();
    let stage_id = result.stages[0].id.clone();
    lecture::generate(app.handle(), &state, &plan.id, &stage_id, false).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let lecture = lecture::get(&state, &plan.id, &stage_id, None).unwrap();
        if lecture.status == "done" {
            assert_eq!(lecture.completed_units, lecture.total_units);
            assert!(lecture.units.iter().all(|unit| unit
                .content
                .as_ref()
                .unwrap()
                .citations
                .is_empty()));
            break;
        }
        assert_ne!(lecture.status, "failed", "{:?}", lecture.error);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
}

// 31#5：complete_step(7) 已落盘但 result_json 未写的断点窗口——resume 从
// 步骤产物 $.step7 还原 result 直接补写终态，不再重走 begin_step(7) 撞
// step_completed 使方案永久 failed
#[test]
fn resume_heals_step7_done_without_result_json_from_artifacts() {
    let (app, state) = setup();
    let material_id = add_material(&app, &state);
    let server = model_server(material_id, false);
    configure_provider(&app, &state, &server.url());
    let started = start(app.handle(), &state, input(material_id)).unwrap();
    let plan = wait_terminal(&state, &started.id);
    assert_eq!(plan.status, "degraded");
    let calls_after_generation = server.request_count();
    // 模拟断点窗口：step7 保持 done，抹掉 result_json 并置可恢复状态
    state
        .store()
        .unwrap()
        .conn
        .execute(
            "UPDATE learning_plans SET result_json = NULL, status = 'interrupted' WHERE id = 1",
            [],
        )
        .unwrap();
    resume(app.handle(), &state, &started.id).unwrap();
    let healed = wait_terminal(&state, &started.id);
    assert_eq!(healed.status, "degraded");
    assert!(healed.result.as_ref().unwrap().graph.nodes.len() == 9);
    // 自愈路径不发起新模型请求
    assert_eq!(server.request_count(), calls_after_generation);
    // 再抹一次并重复自愈：幂等
    state
        .store()
        .unwrap()
        .conn
        .execute(
            "UPDATE learning_plans SET result_json = NULL, status = 'interrupted' WHERE id = 1",
            [],
        )
        .unwrap();
    resume(app.handle(), &state, &started.id).unwrap();
    let again = wait_terminal(&state, &started.id);
    assert_eq!(again.status, "degraded");
    assert_eq!(server.request_count(), calls_after_generation);
}

#[test]
fn dependency_cycles_fail_instead_of_fabricating_a_valid_plan() {
    let (app, state) = setup();
    let material_id = add_material(&app, &state);
    let server = model_server(material_id, true);
    configure_provider(&app, &state, &server.url());
    let started = start(app.handle(), &state, input(material_id)).unwrap();
    let plan = wait_plan(&state, &started.id, true);
    assert_eq!(plan.status, "failed");
    assert_eq!(
        plan.error.as_ref().unwrap().code,
        "dependency_cycle",
        "{:?}",
        plan.steps[2].error
    );
    assert!(plan.result.is_none());
    assert_eq!(plan.steps[2].status, "failed");
    assert_eq!(plan.steps[3].status, "pending");
    assert_eq!(server.request_count(), 2);
}

#[test]
fn deterministic_validation_reports_real_load_and_deadline_problems() {
    let graph: Graph = serde_json::from_value(json!({
        "nodes": [{"id": "prob", "title": "概率", "summary": "基础", "difficulty": 1, "required": true, "estimatedMinutes": 45, "citations": []}],
        "edges": [],
    }))
    .unwrap();
    let stages = vec![Stage {
        id: "stage-1".into(),
        title: "超负荷阶段".into(),
        node_ids: vec!["prob".into()],
        difficulty: 1,
    }];
    let deadline = validate::today();
    let (schedule, _) = validate::schedule(&graph, &stages, 10, deadline, deadline, None).unwrap();
    let model = validate::unavailable_model();
    let report = validate::validation_report(&graph, &stages, &schedule, &model);
    assert!(!schedule.within_deadline);
    assert_eq!(report.cognitive_load.status, "fail");
    assert_eq!(report.milestone_feasibility.status, "warn");
    assert_eq!(report.gap_analysis.status, "warn");
    assert!(!report.passed);
    let (hard, _) =
        validate::schedule(&graph, &stages, 10, deadline, deadline, Some(deadline)).unwrap();
    let hard_report = validate::validation_report(&graph, &stages, &hard, &model);
    assert_eq!(hard.within_milestone, Some(false));
    assert_eq!(hard_report.milestone_feasibility.status, "fail");
    assert!(hard_report
        .milestone_feasibility
        .details
        .contains("硬里程碑"));
}

#[test]
fn graph_cycles_and_stage_dependencies_are_checked_independently() {
    let source = Source {
        id: 1,
        title: "资料".into(),
        sha256: "hash".into(),
        text: "概率 贝叶斯 后验".into(),
        warning: None,
    };
    let node = |id: &str| KnowledgeNode {
        id: id.into(),
        title: id.into(),
        summary: id.into(),
        difficulty: 1,
        required: true,
        estimated_minutes: 15,
        citations: vec![Citation {
            material_id: 1,
            quote: match id {
                "prob" => "概率".into(),
                "bayes" => "贝叶斯".into(),
                "posterior" => "后验".into(),
                _ => unreachable!(),
            },
        }],
    };
    let cyclic = Graph {
        nodes: vec![node("prob"), node("bayes")],
        edges: vec![
            KnowledgeEdge {
                from: "prob".into(),
                to: "bayes".into(),
            },
            KnowledgeEdge {
                from: "bayes".into(),
                to: "prob".into(),
            },
        ],
    };
    assert_eq!(
        validate::validate_graph(&cyclic, &[source.clone()])
            .unwrap_err()
            .code,
        "dependency_cycle"
    );
    let valid = Graph {
        nodes: vec![node("prob"), node("bayes"), node("posterior")],
        edges: vec![
            KnowledgeEdge {
                from: "prob".into(),
                to: "bayes".into(),
            },
            KnowledgeEdge {
                from: "bayes".into(),
                to: "posterior".into(),
            },
        ],
    };
    validate::validate_graph(&valid, &[source]).unwrap();
    let stages = vec![
        Stage {
            id: "one".into(),
            title: "一".into(),
            node_ids: vec!["prob".into()],
            difficulty: 1,
        },
        Stage {
            id: "two".into(),
            title: "二".into(),
            node_ids: vec!["bayes".into()],
            difficulty: 2,
        },
        Stage {
            id: "three".into(),
            title: "三".into(),
            node_ids: vec!["posterior".into()],
            difficulty: 3,
        },
    ];
    validate::validate_stages(&valid, &stages).unwrap();
}

#[test]
fn cancellation_stops_the_pipeline_and_keeps_the_actual_partial_request() {
    let (app, state) = setup();
    let material_id = add_material(&app, &state);
    let server = server(|_, stream| {
        start_stream(stream);
        let event =
            serde_json::to_string(&json!({"choices": [{"delta": {"content": "{\"nodes\":"}}]}))
                .unwrap();
        let _ = std::io::Write::write_all(stream, format!("data: {event}\n\n").as_bytes());
        let _ = std::io::Write::flush(stream);
        // 12#19：取消竞态窗口按 3 倍放宽
        std::thread::sleep(Duration::from_millis(1500));
    });
    configure_provider(&app, &state, &server.url());
    let started = start(app.handle(), &state, input(material_id)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if providers::get_chat(&state.providers, "plan-1-3-1")
            .map(|request| request.output.contains("nodes"))
            .unwrap_or(false)
        {
            break;
        }
        assert!(Instant::now() < deadline, "图谱请求没有产生部分输出");
        std::thread::sleep(Duration::from_millis(5));
    }
    cancel(app.handle(), &state, &started.id).unwrap();
    let plan = wait_terminal(&state, &started.id);
    assert_eq!(plan.status, "cancelled");
    assert_eq!(plan.steps[2].status, "cancelled");
    assert_eq!(plan.steps[3].status, "pending");
    let request = providers::get_chat(&state.providers, "plan-1-3-1").unwrap();
    assert_eq!(request.status, "cancelled");
    assert!(request.output.contains("nodes"));
    assert!(request.usage.is_none());
    assert_eq!(server.request_count(), 1);
    stop(&state).unwrap();
}

#[test]
fn recovery_reuses_a_completed_graph_without_another_upstream_call() {
    let (app, state) = setup();
    state.defer.store(true, Ordering::Release);
    let material_id = add_material(&app, &state);
    let server = model_server(material_id, false);
    configure_provider(&app, &state, &server.url());
    let started = start(app.handle(), &state, input(material_id)).unwrap();
    let detail = super::super::materials::detail(&state.materials, material_id).unwrap();
    let source = Source {
        id: detail.material.id,
        title: detail.material.title,
        sha256: detail.material.sha256,
        text: detail.text.unwrap(),
        warning: detail.material.warning,
    };
    complete_step(app.handle(), &state, 1, 0, json!({"snapshot": [source]})).unwrap();
    let persisted_input = super::input(&state, 1).unwrap();
    complete_step(
        app.handle(),
        &state,
        1,
        1,
        json!({"input": persisted_input}),
    )
    .unwrap();
    let (_, request_id) = begin_step(app.handle(), &state, 1, 2).unwrap();
    let request_id = request_id.unwrap();
    let graph = providers::stream_chat(
        app.handle(),
        &state.providers,
        &request_id,
        &started.provider_id,
        &[ChatMessage {
            role: "user".into(),
            content: "构建知识图谱".into(),
            ..Default::default()
        }],
        8192,
    )
    .unwrap();
    assert_eq!(graph.status, "done");
    assert_eq!(server.request_count(), 1);
    state.active.lock().unwrap().clear();
    recover(app.handle(), &state).unwrap();
    let interrupted = get(&state, &started.id).unwrap();
    assert_eq!(interrupted.status, "interrupted");
    assert_eq!(interrupted.steps[2].status, "interrupted");
    assert_eq!(server.request_count(), 1);
    state.defer.store(false, Ordering::Release);
    resume(app.handle(), &state, &started.id).unwrap();
    let recovered = wait_terminal(&state, &started.id);
    assert_eq!(recovered.status, "degraded");
    assert_eq!(recovered.steps[2].status, "done");
    assert_eq!(recovered.steps[2].attempt, 1);
    assert_eq!(
        recovered.steps[2].request_id.as_deref(),
        Some(request_id.as_str())
    );
    assert_eq!(recovered.result.unwrap().graph.nodes.len(), 9);
    assert_eq!(server.request_count(), 3);
    assert_eq!(list(&state).unwrap().len(), 1);
}

// P-016：取消与模型完成的毫秒竞态——上游输出已完整落库，方案与步骤终态
// 却是 cancelled（不是 interrupted）。恢复必须复用已完成的模型输出，不得
// 重新请求上游（否则整条流水线重跑并重复计费）
#[test]
fn cancelled_graph_reuses_a_completed_output_without_another_upstream_call() {
    let (app, state) = setup();
    state.defer.store(true, Ordering::Release);
    let material_id = add_material(&app, &state);
    let server = model_server(material_id, false);
    configure_provider(&app, &state, &server.url());
    let started = start(app.handle(), &state, input(material_id)).unwrap();
    let detail = super::super::materials::detail(&state.materials, material_id).unwrap();
    let source = Source {
        id: detail.material.id,
        title: detail.material.title,
        sha256: detail.material.sha256,
        text: detail.text.unwrap(),
        warning: detail.material.warning,
    };
    complete_step(app.handle(), &state, 1, 0, json!({"snapshot": [source]})).unwrap();
    let persisted_input = super::input(&state, 1).unwrap();
    complete_step(
        app.handle(),
        &state,
        1,
        1,
        json!({"input": persisted_input}),
    )
    .unwrap();
    let (_, request_id) = begin_step(app.handle(), &state, 1, 2).unwrap();
    let request_id = request_id.unwrap();
    let graph = providers::stream_chat(
        app.handle(),
        &state.providers,
        &request_id,
        &started.provider_id,
        &[ChatMessage {
            role: "user".into(),
            content: "构建知识图谱".into(),
            ..Default::default()
        }],
        8192,
    )
    .unwrap();
    assert_eq!(graph.status, "done");
    assert_eq!(server.request_count(), 1);
    state.active.lock().unwrap().clear();
    // 竞态终态：模型输出已落库，方案与步骤终态是 cancelled
    {
        let store = state.store().unwrap();
        store.conn.execute(
            "UPDATE learning_plans SET status = 'cancelled', error_code = 'cancelled', error_message = '学习方案生成已取消' WHERE id = 1",
            [],
        ).unwrap();
        store.conn.execute(
            "UPDATE learning_plan_steps SET status = 'cancelled', error_code = 'cancelled', error_message = '学习方案生成已取消' WHERE plan_id = 1 AND step_index = 2",
            [],
        ).unwrap();
    }
    state.defer.store(false, Ordering::Release);
    resume(app.handle(), &state, &started.id).unwrap();
    let recovered = wait_terminal(&state, &started.id);
    assert_eq!(recovered.status, "degraded");
    assert_eq!(recovered.steps[2].status, "done");
    assert_eq!(recovered.steps[2].attempt, 1);
    assert_eq!(
        recovered.steps[2].request_id.as_deref(),
        Some(request_id.as_str())
    );
    assert_eq!(server.request_count(), 3, "恢复不得再次请求上游");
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

#[test]
fn ipc_commands_start_read_and_resume_a_real_plan() {
    let (app, state) = setup();
    let material_id = add_material(&app, &state);
    let server = model_server(material_id, false);
    configure_provider(&app, &state, &server.url());
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let started = ipc(
        &window,
        "start_learning_plan",
        json!({"input": input(material_id)}),
    )
    .unwrap();
    let id = started["id"].as_str().unwrap();
    let completed = wait_terminal(&state, id);
    assert_eq!(completed.status, "degraded");
    assert_eq!(completed.steps.len(), STEP_NAMES.len());
    assert_eq!(server.request_count(), 3);
    let fetched = ipc(&window, "get_learning_plan", json!({"id": id})).unwrap();
    assert_eq!(
        fetched["result"]["graph"]["nodes"]
            .as_array()
            .unwrap()
            .len(),
        9
    );
    assert_eq!(fetched["result"]["schedule"]["totalMinutes"], json!(135));
    assert!(fetched["result"]["resources"]["externalSearch"]["reason"]
        .as_str()
        .unwrap()
        .contains("未采用未验证的外部链接"));
    let plans = ipc(&window, "list_learning_plans", json!({})).unwrap();
    assert_eq!(plans.as_array().unwrap().len(), 1);
    let resumed = ipc(&window, "resume_learning_plan", json!({"id": id})).unwrap();
    assert_eq!(resumed["status"], json!("degraded"));
    assert_eq!(server.request_count(), 3);
    let regenerated = ipc(
        &window,
        "regenerate_learning_plan",
        json!({"id": id, "scope": 3}),
    )
    .unwrap();
    assert!(["running", "degraded"].contains(&regenerated["status"].as_str().unwrap()));
    assert_eq!(wait_terminal(&state, id).version, 2);
    assert_eq!(server.request_count(), 5);
    let adopted = ipc(&window, "adopt_learning_plan", json!({"id": id})).unwrap();
    assert_eq!(adopted["tasks"].as_array().unwrap().len(), 3);
    assert_eq!(adopted["projects"].as_array().unwrap().len(), 1);
    let adopted_again = ipc(&window, "adopt_learning_plan", json!({"id": id})).unwrap();
    assert_eq!(adopted, adopted_again);
    assert_eq!(
        ipc(
            &window,
            "regenerate_learning_plan",
            json!({"id": id, "scope": 3})
        )
        .unwrap_err()["code"],
        json!("plan_adopted")
    );
    let error = ipc(&window, "get_learning_plan", json!({"id": "plan-999"})).unwrap_err();
    assert_eq!(error["code"], json!("not_found"));
}

#[test]
fn regeneration_preserves_history_and_adoption_is_atomic_and_idempotent() {
    let (app, state) = setup();
    let material_id = add_material(&app, &state);
    let server = model_server(material_id, false);
    configure_provider(&app, &state, &server.url());
    let started = start(app.handle(), &state, input(material_id)).unwrap();
    let _ = wait_terminal(&state, &started.id);
    assert_eq!(server.request_count(), 3);
    actions::regenerate(app.handle(), &state, &started.id, 3).unwrap();
    let second = wait_terminal(&state, &started.id);
    assert_eq!(second.version, 2);
    assert_eq!(second.steps[2].attempt, 1);
    assert_eq!(second.steps[3].attempt, 2);
    assert_eq!(second.steps[6].attempt, 2);
    assert_eq!(server.request_count(), 5);
    actions::regenerate(app.handle(), &state, &started.id, 3).unwrap();
    let third = wait_terminal(&state, &started.id);
    assert_eq!(third.version, 3);
    assert_eq!(server.request_count(), 7);
    assert_eq!(
        actions::regenerate(app.handle(), &state, &started.id, 3)
            .unwrap_err()
            .code,
        "regeneration_limit"
    );
    providers::usage::save_settings(
        app.handle(),
        &state.providers,
        providers::usage::UsageSettings {
            session_usd: 1.0,
            daily_usd: 10.0,
            regeneration_limit: 3,
        },
    )
    .unwrap();
    actions::regenerate(app.handle(), &state, &started.id, 3).unwrap();
    let fourth = wait_terminal(&state, &started.id);
    assert_eq!(fourth.version, 4);
    assert_eq!(server.request_count(), 9);
    let snapshot = actions::adopt(app.handle(), &state, &started.id).unwrap();
    assert_eq!(snapshot["tasks"].as_array().unwrap().len(), 3);
    assert_eq!(snapshot["projects"].as_array().unwrap().len(), 1);
    assert_eq!(
        snapshot["projects"][0]["milestones"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert!(snapshot["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .all(|task| task["duration"] == json!(45)));
    let repeated = actions::adopt(app.handle(), &state, &started.id).unwrap();
    assert_eq!(snapshot, repeated);
    let adopted = get(&state, &started.id).unwrap();
    assert!(adopted.adopted_project_id.is_some());
    assert_eq!(
        actions::regenerate(app.handle(), &state, &started.id, 3)
            .unwrap_err()
            .code,
        "plan_adopted"
    );
    let store = state.store().unwrap();
    let versions: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM learning_plan_versions WHERE plan_id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(versions, 3);
    let scheduled: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM learning_plan_schedule_tasks WHERE plan_id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(scheduled, 3);
}

#[test]
fn knowledge_map_uses_real_paths_tasks_reading_and_evidence() {
    let (app, state) = setup();
    let material_id = add_material(&app, &state);
    let server = model_server(material_id, false);
    configure_provider(&app, &state, &server.url());
    let started = start(app.handle(), &state, input(material_id)).unwrap();
    let _ = wait_terminal(&state, &started.id);
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let path = ipc(
        &window,
        "get_knowledge_path",
        json!({"id": started.id, "from": "prob", "to": "posterior"}),
    )
    .unwrap();
    assert_eq!(path, json!(["prob", "bayes", "posterior"]));
    assert_eq!(
        knowledge::shortest_path(&state, &started.id, "prob", "posterior").unwrap(),
        vec!["prob", "bayes", "posterior"]
    );
    assert_eq!(
        knowledge::shortest_path(&state, &started.id, "posterior", "prob")
            .unwrap_err()
            .code,
        "path_not_found"
    );
    let initial = knowledge::progress(&state, &started.id).unwrap();
    assert_eq!(initial.overall_mastery, None);
    assert_eq!(initial.evaluated_nodes, 0);
    assert_eq!(initial.missing_evidence, 9);
    let first = knowledge::add_task(app.handle(), &state, &started.id, "prob").unwrap();
    assert_eq!(first["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(first["tasks"][0]["title"], json!("补学 · 概率"));
    assert_eq!(
        knowledge::add_task(app.handle(), &state, &started.id, "prob").unwrap(),
        first
    );
    let from_ipc = ipc(
        &window,
        "add_knowledge_task",
        json!({"id": started.id, "nodeId": "prob"}),
    )
    .unwrap();
    assert_eq!(from_ipc, first);
    let reading = knowledge::set_reading(
        app.handle(),
        &state,
        &started.id,
        "stage-1",
        true,
        Some(true),
    )
    .unwrap();
    assert!(reading.completed && reading.bookmarked);
    let store = state.store().unwrap();
    let report_unread: bool = store.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM notifications WHERE id = 'stage-report:1:stage-1' AND kind = 'report' AND read_at IS NULL)",
        [],
        |row| row.get(0),
    ).unwrap();
    assert!(report_unread);
    store.conn.execute("INSERT INTO learning_node_evidence (plan_id, node_id, kind, score, max_score, details_json, created_at) VALUES (1, 'prob', 'quiz', 8, 10, '{}', 'now')", []).unwrap();
    store.conn.execute("INSERT INTO learning_node_evidence (plan_id, node_id, kind, score, max_score, details_json, created_at) VALUES (1, 'prob', 'review', 4, 5, '{}', 'now')", []).unwrap();
    let overview = knowledge::progress(&state, &started.id).unwrap();
    assert_eq!(overview.overall_mastery, Some(80));
    assert_eq!(overview.evaluated_nodes, 1);
    assert_eq!(overview.missing_evidence, 8);
    let node = overview
        .nodes
        .iter()
        .find(|node| node.node_id == "prob")
        .unwrap();
    assert_eq!(node.mastery, Some(80));
    assert_eq!(node.evidence_count, 2);
    assert!(node.reading_completed);
    assert!(node.evidence.contains("12/15"));
    let reading =
        knowledge::set_reading(app.handle(), &state, &started.id, "stage-1", false, None).unwrap();
    assert!(!reading.completed && reading.bookmarked);
    let progress = knowledge::reading(&state, &started.id, "stage-1").unwrap();
    assert!(!progress.completed && progress.bookmarked);
}

fn wait_lecture(state: &LearningState, id: &str, stage_id: &str) -> lecture::Lecture {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let lecture = lecture::get(state, id, stage_id, None).unwrap();
        if !["running", "cancelling"].contains(&lecture.status.as_str()) {
            return lecture;
        }
        assert!(Instant::now() < deadline, "讲义生成未在限时内结束");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn lecture_generation_uses_real_units_and_preserves_versions() {
    let (app, state) = setup();
    let material_id = add_material(&app, &state);
    let server = model_server(material_id, false);
    configure_provider(&app, &state, &server.url());
    let started = start(app.handle(), &state, input(material_id)).unwrap();
    let _ = wait_terminal(&state, &started.id);
    let initial_calls = server.request_count();
    actions::adopt(app.handle(), &state, &started.id).unwrap();
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    ipc(
        &window,
        "generate_lecture",
        json!({"id": started.id, "stageId": "stage-1", "force": false}),
    )
    .unwrap();
    let lecture = wait_lecture(&state, &started.id, "stage-1");
    assert_eq!(lecture.status, "done");
    assert_eq!(lecture.version, 1);
    assert_eq!(lecture.completed_units, 3);
    assert_eq!(lecture.units.len(), 3);
    assert_eq!(server.request_count(), initial_calls + 3);
    assert_eq!(
        lecture.units[0].content.as_ref().unwrap().sections[0].content,
        "依据资料生成的讲义正文"
    );
    assert_eq!(
        lecture.units[0].content.as_ref().unwrap().citations[0].quote,
        "概率"
    );
    assert_eq!(
        lecture.units[0].usage.as_ref().unwrap().output_tokens,
        Some(33)
    );
    let fetched = ipc(
        &window,
        "get_lecture",
        json!({"id": started.id, "stageId": "stage-1"}),
    )
    .unwrap();
    assert_eq!(fetched["completedUnits"], json!(3));
    ipc(
        &window,
        "generate_lecture",
        json!({"id": started.id, "stageId": "stage-1", "force": false}),
    )
    .unwrap();
    assert_eq!(server.request_count(), initial_calls + 3);
    ipc(
        &window,
        "generate_lecture",
        json!({"id": started.id, "stageId": "stage-1", "force": true}),
    )
    .unwrap();
    let second = wait_lecture(&state, &started.id, "stage-1");
    assert_eq!(second.version, 2);
    assert_eq!(second.previous_version, Some(1));
    assert_eq!(server.request_count(), initial_calls + 6);
    let old = lecture::get(&state, &started.id, "stage-1", Some(1)).unwrap();
    assert_eq!(old.status, "done");
    assert_eq!(old.units.len(), 3);
    // P-025：读历史版本时响应仍须回传当前版本号与状态——前端据此给出
    // 「返回当前版本」入口，并按当前状态判定生成中（取消入口消失、force
    // 误判重复生成与计费）
    assert_eq!(old.version, 1);
    assert_eq!(old.current_version, 2);
    assert_eq!(old.current_status, "done");
    let current = lecture::get(&state, &started.id, "stage-1", None).unwrap();
    assert_eq!(current.current_version, 2);
    assert_eq!(current.current_status, "done");
    // 当前版本生成中时读旧版本——仍须报出「正在生成」，否则前端按旧版的
    // done 判定，取消入口消失、弹窗可关
    state
        .store()
        .unwrap()
        .conn
        .execute(
            "UPDATE learning_lectures SET version = 3, status = 'running' WHERE plan_id = ?1 AND stage_id = ?2",
            params![1i64, "stage-1"],
        )
        .unwrap();
    let old_while_running = lecture::get(&state, &started.id, "stage-1", Some(1)).unwrap();
    assert_eq!(old_while_running.version, 1);
    assert_eq!(old_while_running.current_version, 3);
    assert_eq!(old_while_running.current_status, "running");
    let versions: i64 = state
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT COUNT(*) FROM learning_lecture_versions WHERE plan_id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(versions, 2);
}

#[test]
fn lecture_cancellation_stops_before_the_next_unit() {
    let (app, state) = setup();
    let material_id = add_material(&app, &state);
    let plan_server = model_server(material_id, false);
    configure_provider(&app, &state, &plan_server.url());
    let started = start(app.handle(), &state, input(material_id)).unwrap();
    let _ = wait_terminal(&state, &started.id);
    actions::adopt(app.handle(), &state, &started.id).unwrap();
    let server = server(|_, stream| {
        start_stream(stream);
        let event =
            serde_json::to_string(&json!({"choices": [{"delta": {"content": "{\"title\":"}}]}))
                .unwrap();
        let _ = std::io::Write::write_all(stream, format!("data: {event}\n\n").as_bytes());
        let _ = std::io::Write::flush(stream);
        // 12#19：取消竞态窗口按 3 倍放宽
        std::thread::sleep(Duration::from_millis(1200));
    });
    let profile = providers::get(&state.providers, &started.provider_id).unwrap();
    providers::upsert(
        app.handle(),
        &state.providers,
        ProfileInput {
            id: Some(profile.id),
            name: profile.name,
            preset: Some(profile.preset),
            kind: profile.kind,
            protocol: profile.protocol,
            base_url: server.url(),
            default_model: profile.default_model,
            models: profile.models,
            enabled: Some(true),
            note: profile.note,
            api_key: None,
        },
    )
    .unwrap();
    lecture::generate(app.handle(), &state, &started.id, "stage-1", false).unwrap();
    let request_id = lecture::request_id(1, "stage-1", 1, 0, 1);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if providers::get_chat(&state.providers, &request_id)
            .map(|request| request.output.contains("title"))
            .unwrap_or(false)
        {
            break;
        }
        assert!(Instant::now() < deadline, "讲义没有产生可取消的部分输出");
        std::thread::sleep(Duration::from_millis(5));
    }
    lecture::cancel(app.handle(), &state, &started.id, "stage-1").unwrap();
    let lecture = wait_lecture(&state, &started.id, "stage-1");
    assert_eq!(lecture.status, "cancelled");
    assert_eq!(lecture.units[0].status, "cancelled");
    assert_eq!(lecture.units[1].status, "pending");
    assert_eq!(server.request_count(), 1);
    stop(&state).unwrap();
}

#[test]
fn lecture_recovery_reuses_completed_unit_output() {
    let (app, state) = setup();
    let material_id = add_material(&app, &state);
    let server = model_server(material_id, false);
    configure_provider(&app, &state, &server.url());
    let started = start(app.handle(), &state, input(material_id)).unwrap();
    let _ = wait_terminal(&state, &started.id);
    let initial_calls = server.request_count();
    actions::adopt(app.handle(), &state, &started.id).unwrap();
    state.defer.store(true, Ordering::Release);
    lecture::generate(app.handle(), &state, &started.id, "stage-1", false).unwrap();
    let (_, request_id) = lecture::begin_unit(app.handle(), &state, 1, "stage-1", 1, 0).unwrap();
    let request = providers::stream_chat(
        app.handle(),
        &state.providers,
        &request_id,
        &started.provider_id,
        &[ChatMessage {
            role: "user".into(),
            content: "自学讲义".into(),
            ..Default::default()
        }],
        8192,
    )
    .unwrap();
    assert_eq!(request.status, "done");
    assert_eq!(server.request_count(), initial_calls + 1);
    state.lecture_active.lock().unwrap().clear();
    recover(app.handle(), &state).unwrap();
    let interrupted = lecture::get(&state, &started.id, "stage-1", None).unwrap();
    assert_eq!(interrupted.status, "interrupted");
    assert_eq!(interrupted.units[0].status, "interrupted");
    state.defer.store(false, Ordering::Release);
    lecture::generate(app.handle(), &state, &started.id, "stage-1", false).unwrap();
    let recovered = wait_lecture(&state, &started.id, "stage-1");
    assert_eq!(recovered.status, "done");
    assert_eq!(recovered.units[0].attempt, 1);
    assert_eq!(recovered.completed_units, 3);
    assert_eq!(server.request_count(), initial_calls + 3);
}

// P-016 竞态：讲义单元在模型返回 done 之后、落库之前被取消——fail_unit 把
// 单元终态记成 cancelled（不是 interrupted），但上游输出与用量已完整落库。
// 重新生成必须复用该输出，不得再次请求上游（否则重复计费）。
#[test]
fn lecture_regeneration_reuses_a_cancelled_unit_output() {
    let (app, state) = setup();
    let material_id = add_material(&app, &state);
    let server = model_server(material_id, false);
    configure_provider(&app, &state, &server.url());
    let started = start(app.handle(), &state, input(material_id)).unwrap();
    let _ = wait_terminal(&state, &started.id);
    let initial_calls = server.request_count();
    actions::adopt(app.handle(), &state, &started.id).unwrap();
    state.defer.store(true, Ordering::Release);
    lecture::generate(app.handle(), &state, &started.id, "stage-1", false).unwrap();
    let (_, request_id) = lecture::begin_unit(app.handle(), &state, 1, "stage-1", 1, 0).unwrap();
    let request = providers::stream_chat(
        app.handle(),
        &state.providers,
        &request_id,
        &started.provider_id,
        &[ChatMessage {
            role: "user".into(),
            content: "自学讲义".into(),
            ..Default::default()
        }],
        8192,
    )
    .unwrap();
    assert_eq!(request.status, "done");
    assert_eq!(server.request_count(), initial_calls + 1);
    state.lecture_active.lock().unwrap().clear();
    // 竞态终态：模型输出已落库，讲义与单元终态是 cancelled（fail_unit 口径）
    {
        let store = state.store().unwrap();
        store.conn.execute(
            "UPDATE learning_lectures SET status = 'cancelled', error_code = 'cancelled', error_message = '讲义生成已取消' WHERE plan_id = 1 AND stage_id = 'stage-1'",
            [],
        ).unwrap();
        store.conn.execute(
            "UPDATE learning_lecture_units SET status = 'cancelled', error_code = 'cancelled', error_message = '讲义生成已取消' WHERE plan_id = 1 AND stage_id = 'stage-1' AND version = 1 AND unit_index = 0",
            [],
        ).unwrap();
    }
    state.defer.store(false, Ordering::Release);
    lecture::generate(app.handle(), &state, &started.id, "stage-1", false).unwrap();
    let recovered = wait_lecture(&state, &started.id, "stage-1");
    assert_eq!(recovered.status, "done");
    assert_eq!(recovered.units[0].status, "done");
    assert_eq!(recovered.units[0].attempt, 1);
    assert_eq!(
        recovered.units[0].request_id.as_deref(),
        Some(request_id.as_str())
    );
    assert_eq!(recovered.completed_units, 3);
    assert_eq!(
        server.request_count(),
        initial_calls + 3,
        "恢复不得再次请求上游"
    );
}

#[test]
fn lecture_rejects_citations_outside_the_original_text() {
    let sources = vec![Source {
        id: 1,
        title: "资料".into(),
        sha256: "hash".into(),
        text: "真实原文".into(),
        warning: None,
    }];
    let content = lecture::LectureContent {
        title: "标题".into(),
        overview: "概述".into(),
        sections: vec![lecture::LectureSection {
            heading: "概念".into(),
            content: "正文".into(),
        }],
        examples: vec![],
        checkpoints: vec![lecture::LectureCheckpoint {
            question: "问题".into(),
            answer: "答案".into(),
        }],
        citations: vec![Citation {
            material_id: 1,
            quote: "不存在的原文".into(),
        }],
    };
    assert_eq!(
        lecture::validate_content(&content, &sources)
            .unwrap_err()
            .code,
        "citation_mismatch"
    );
}

#[test]
fn study_notes_are_persisted_with_the_actual_stage() {
    let (app, state) = setup();
    let material_id = add_material(&app, &state);
    let server = model_server(material_id, false);
    configure_provider(&app, &state, &server.url());
    let started = start(app.handle(), &state, input(material_id)).unwrap();
    let _ = wait_terminal(&state, &started.id);
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let snapshot = ipc(
        &window,
        "save_study_note",
        json!({"id": started.id, "stageId": "stage-1", "content": "记录真实学习批注"}),
    )
    .unwrap();
    assert_eq!(snapshot["notes"].as_array().unwrap().len(), 1);
    assert_eq!(snapshot["notes"][0]["title"], json!("概率基础 · 学习批注"));
    assert_eq!(snapshot["notes"][0]["content"], json!("记录真实学习批注"));
    let count: i64 = state
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT COUNT(*) FROM learning_annotations WHERE plan_id = 1 AND stage_id = 'stage-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn resource_pipeline_uses_verified_web_results_and_reports_real_failures() {
    let server = server(|request, stream| {
        let body = if request.contains("GET /?q=") {
            "<a class=\"result__a\" href=\"/verified\">真实候选</a><span class=\"result__snippet\">真实摘要</span>"
        } else {
            "<title>真实资源</title><p>实际网页正文</p>"
        };
        let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        std::io::Write::write_all(stream, response.as_bytes()).unwrap();
    });
    // C-8：learning 域是第三个设置检索端点的调用点——与 web/agent 两域
    // 并行时会互相劫持端点，同样先持有互斥
    let _search_lock = crate::backend::web::SEARCH_ENDPOINT_LOCK.lock().unwrap();
    let guard = crate::backend::web::set_search_endpoint_for_tests(Some(server.url()));
    let result = pipeline::resources(&input(1), &[]);
    assert_eq!(result["externalSearch"]["status"], "done");
    assert_eq!(
        result["externalSearch"]["results"][0]["url"],
        format!("{}/verified", server.url())
    );
    assert_eq!(result["externalSearch"]["results"][0]["title"], "真实资源");
    assert_eq!(result["externalSearch"]["results"][0]["verified"], true);
    assert!(result["items"].as_array().unwrap().is_empty());
    drop(guard);
    let unavailable = pipeline::resources(&input(1), &[]);
    assert_eq!(unavailable["externalSearch"]["status"], "unavailable");
    assert!(unavailable["externalSearch"]["results"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(unavailable["externalSearch"]["reason"]
        .as_str()
        .unwrap()
        .contains("web_network_error"));
}

/// P-015：学习目标允许 1000 字节，外部检索的检索词上限 300 字节——
/// 原样传入必然被拒（invalid_search_query），方案永久降级且警告不指向
/// 真实原因。检索词按字符边界截断后照常检索，截断事实随理由回传。
#[test]
fn resource_pipeline_truncates_overlong_goal_before_external_search() {
    let server = server(|request, stream| {
        let body = if request.contains("GET /?q=") {
            "<a class=\"result__a\" href=\"/verified\">真实候选</a><span class=\"result__snippet\">真实摘要</span>"
        } else {
            "<title>真实资源</title><p>实际网页正文</p>"
        };
        let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        std::io::Write::write_all(stream, response.as_bytes()).unwrap();
    });
    let _search_lock = crate::backend::web::SEARCH_ENDPOINT_LOCK.lock().unwrap();
    let _guard = crate::backend::web::set_search_endpoint_for_tests(Some(server.url()));
    let mut overlong = input(1);
    overlong.goal = "超长学习目标".repeat(60);
    assert!(overlong.goal.len() > 300, "测试前提：目标超过检索词上限");
    let result = pipeline::resources(&overlong, &[]);
    assert_eq!(result["externalSearch"]["status"], "done", "{result}");
    assert_eq!(
        result["externalSearch"]["results"][0]["url"],
        format!("{}/verified", server.url())
    );
    let reason = result["externalSearch"]["reason"].as_str().unwrap();
    assert!(reason.contains("截断"), "{reason}");
    assert!(!reason.contains("invalid_search_query"), "{reason}");
    // 实际发出的检索词已截断到上限内
    let queries = result["externalSearch"]["queries"].as_array().unwrap();
    assert_eq!(queries.len(), 1);
    assert!(queries[0].as_str().unwrap().len() <= 300);
}

#[test]
fn parse_model_json_recovers_bare_json_with_fenced_string_content() {
    // B-2：裸 JSON 的字符串值内含 ```（讲义正文为 Markdown 天然可能）时，
    // 围栏提取会截出损坏片段——提取物解析失败必须回退整体解析
    let bare = r#"{"title":"单元","sections":[{"heading":"示例","content":"代码：\n```rust\nfn main() {}\n```"}]}"#;
    let parsed: serde_json::Value = pipeline::parse_model_json(bare).unwrap();
    assert_eq!(parsed["sections"][0]["heading"], "示例");
    // 无围栏但带前缀说明文字的常规形态仍然成立
    let fenced = "说明文字\n```json\n{\"a\":1}\n```";
    let parsed: serde_json::Value = pipeline::parse_model_json(fenced).unwrap();
    assert_eq!(parsed["a"], 1);
}

#[test]
fn lecture_terminal_respects_late_cancellation() {
    // 119#2：最后一个单元完成后、终态提交前的取消不得被覆写为 done——
    // finish_lecture 的 done UPDATE 带 status='running' 守卫，cancelling
    // 行落终态 cancelled、不插版本行、不发 lecture.completed
    let (app, state) = setup();
    let store = state.store().unwrap();
    let timestamp = now().unwrap();
    store.conn.execute(
        "INSERT INTO learning_plans (status, provider_id, input_json, result_json, created_at, updated_at) VALUES ('done', 'p1', '{}', '{}', ?1, ?1)",
        params![timestamp],
    ).unwrap();
    let plan_id = store.conn.last_insert_rowid();
    let seed = |status: &str| {
        store.conn.execute(
            "INSERT OR REPLACE INTO learning_lectures (plan_id, stage_id, version, status, current_unit, updated_at) VALUES (?1, 'stage-1', 1, ?2, 2, ?3)",
            params![plan_id, status, timestamp],
        ).unwrap();
        store
            .conn
            .execute(
                "DELETE FROM learning_lecture_versions WHERE plan_id = ?1 AND stage_id = 'stage-1'",
                params![plan_id],
            )
            .unwrap();
        store.conn.execute(
            "DELETE FROM events WHERE kind LIKE 'lecture.%' AND json_extract(payload, '$.planId') = ?1",
            params![format!("plan-{plan_id}")],
        ).unwrap();
    };
    // 控制组：running → done + 版本行 + completed 事件
    seed("running");
    lecture::finish_lecture(app.handle(), &state, plan_id, "stage-1", 1, 3).unwrap();
    let (status, versions, completed): (String, i64, i64) = store.conn.query_row(
        "SELECT (SELECT status FROM learning_lectures WHERE plan_id = ?1), (SELECT COUNT(*) FROM learning_lecture_versions WHERE plan_id = ?1 AND stage_id = 'stage-1'), (SELECT COUNT(*) FROM events WHERE kind = 'lecture.completed' AND json_extract(payload, '$.planId') = ?2)",
        params![plan_id, format!("plan-{plan_id}")],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).unwrap();
    assert_eq!((status.as_str(), versions, completed), ("done", 1, 1));
    // 实验组：cancelling（取消已提交）→ 终态 cancelled，无版本行，无 completed
    seed("cancelling");
    lecture::finish_lecture(app.handle(), &state, plan_id, "stage-1", 1, 3).unwrap();
    let (status, versions, completed, cancelled_rows): (String, i64, i64, i64) = store.conn.query_row(
        "SELECT (SELECT status FROM learning_lectures WHERE plan_id = ?1), (SELECT COUNT(*) FROM learning_lecture_versions WHERE plan_id = ?1 AND stage_id = 'stage-1'), (SELECT COUNT(*) FROM events WHERE kind = 'lecture.completed' AND json_extract(payload, '$.planId') = ?2), (SELECT COUNT(*) FROM events WHERE kind = 'lecture.cancelled' AND json_extract(payload, '$.planId') = ?2)",
        params![plan_id, format!("plan-{plan_id}")],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    ).unwrap();
    assert_eq!(
        (status.as_str(), versions, completed),
        ("cancelled", 0, 0),
        "取消不得被覆写为 done"
    );
    assert_eq!(cancelled_rows, 1, "取消终态应有 cancelled 事件");
}

// 129#1/#2/#3：三个热路径索引必须被查询计划命中，死索引必须已清理——
// 索引缺失时这些查询全表扫且无任何行为信号（EXPLAIN QUERY PLAN 是唯一
// 可断言面）；死索引残留则每次写入白付 B-tree 维护成本
#[test]
fn hot_path_indexes_are_used_and_dead_indexes_removed() {
    let learning = LearningState::for_tests().unwrap();
    let store = learning.store().unwrap();
    let plan = |sql: &str| -> String {
        store
            .conn
            .query_row(&format!("EXPLAIN QUERY PLAN {sql}"), [], |row| {
                row.get::<_, String>(3)
            })
            .unwrap()
    };
    // 知识总览（GROUP BY）与全局搜索（逐节点 AVG）——130#1 起由 UNIQUE
    // 索引 learning_evidence_key 的最左前缀覆盖（显式前缀索引已按重复删除）
    let evidence = plan(
        "SELECT node_id, COUNT(*) FROM learning_node_evidence WHERE plan_id = 1 GROUP BY node_id",
    );
    assert!(
        evidence.contains("learning_evidence_key"),
        "证据表 plan_id 查询必须走 UNIQUE 索引前缀：{evidence}"
    );
    // 通知概览 30s 轮询的日期窗口
    let schedule = plan(
        "SELECT task_id FROM learning_plan_schedule_tasks WHERE date <= '2026-01-01' AND date >= '2025-12-01'",
    );
    assert!(
        schedule.contains("learning_plan_schedule_tasks_date"),
        "排期日期窗口查询必须走新索引：{schedule}"
    );
    // 插件投递日志全量分支（overview 恒走 plugin_id IS NULL）
    let deliveries = plan(
        "SELECT plugin_id, event_id FROM plugin_deliveries WHERE plugin_id IS NULL ORDER BY event_id DESC LIMIT 100",
    );
    assert!(
        deliveries.contains("plugin_deliveries_event"),
        "投递日志倒序列表必须走新索引：{deliveries}"
    );
    // 死索引清理（129#4 + 130#1）：五名不得再存在于 schema
    for name in [
        "learning_plan_steps_requests",
        "project_versions_requests",
        "project_versions_project",
        "sync_jobs_created",
        "learning_node_evidence_plan",
    ] {
        let exists: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
                params![name],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(exists, 0, "死索引 {name} 必须已被迁移清理");
    }
}

fn terminal_fixture() -> (tauri::App<tauri::test::MockRuntime>, LearningState, i64) {
    let (app, state) = setup();
    let store = state.store().unwrap();
    let timestamp = now().unwrap();
    store.conn.execute(
        "INSERT INTO learning_plans (status, provider_id, input_json, created_at, updated_at) VALUES ('done', 'p1', ?1, ?2, ?2)",
        params![serde_json::to_string(&input(0)).unwrap(), timestamp],
    ).unwrap();
    let id = store.conn.last_insert_rowid();
    store.conn.execute(
        "INSERT INTO learning_plan_steps (plan_id, step_index, status, created_at, updated_at) VALUES (?1, 0, 'done', ?2, ?2)",
        params![id, timestamp],
    ).unwrap();
    store.conn.execute(
        "INSERT INTO learning_lectures (plan_id, stage_id, version, status, current_unit, updated_at) VALUES (?1, 'stage-1', 1, 'done', 1, ?2)",
        params![id, timestamp],
    ).unwrap();
    store.conn.execute(
        "INSERT INTO learning_lecture_units (plan_id, stage_id, version, unit_index, node_id, status, updated_at) VALUES (?1, 'stage-1', 1, 0, 'prob', 'done', ?2)",
        params![id, timestamp],
    ).unwrap();
    (app, state, id)
}

#[test]
fn terminal_plan_ignores_late_failure_without_a_new_event() {
    let (app, state, id) = terminal_fixture();
    let before = state.store().unwrap().latest_event_id().unwrap();
    fail_plan(
        app.handle(),
        &state,
        id,
        BackendError::new("late_failure", "迟到失败"),
    )
    .unwrap();
    assert_eq!(get(&state, &format!("plan-{id}")).unwrap().status, "done");
    assert_eq!(state.store().unwrap().latest_event_id().unwrap(), before);
}

#[test]
fn terminal_lecture_ignores_late_failure_without_a_new_event() {
    let (app, state, id) = terminal_fixture();
    let before = state.store().unwrap().latest_event_id().unwrap();
    lecture::fail_lecture(
        app.handle(),
        &state,
        id,
        "stage-1",
        BackendError::new("late_failure", "迟到失败"),
    )
    .unwrap();
    let status: String = state
        .store()
        .unwrap()
        .conn
        .query_row(
            "SELECT status FROM learning_lectures WHERE plan_id = ?1 AND stage_id = 'stage-1'",
            params![id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(status, "done");
    assert_eq!(state.store().unwrap().latest_event_id().unwrap(), before);
}

#[test]
fn terminal_children_ignore_late_failures_without_new_events() {
    let (app, state, id) = terminal_fixture();
    let before = state.store().unwrap().latest_event_id().unwrap();
    fail_step(
        app.handle(),
        &state,
        id,
        0,
        &BackendError::new("late_failure", "迟到失败"),
    )
    .unwrap();
    lecture::fail_unit(
        app.handle(),
        &state,
        id,
        "stage-1",
        1,
        0,
        &BackendError::new("late_failure", "迟到失败"),
    )
    .unwrap();
    let store = state.store().unwrap();
    let step: String = store
        .conn
        .query_row(
            "SELECT status FROM learning_plan_steps WHERE plan_id = ?1 AND step_index = 0",
            params![id],
            |row| row.get(0),
        )
        .unwrap();
    let unit: String = store.conn.query_row("SELECT status FROM learning_lecture_units WHERE plan_id = ?1 AND stage_id = 'stage-1' AND version = 1 AND unit_index = 0", params![id], |row| row.get(0)).unwrap();
    assert_eq!((step.as_str(), unit.as_str()), ("done", "done"));
    assert_eq!(store.latest_event_id().unwrap(), before);
}

#[test]
fn frontend_material_import_errors_are_visible_in_plan_generator() {
    let source = include_str!("../../../../src/pages/PlanGenerator.tsx");
    assert!(source.contains("summarizeMaterialImport"));
    assert!(!source.contains("明细见控制台"));
}

#[test]
fn frontend_auxiliary_font_sizes_respect_design_floor() {
    let source = include_str!("../../../../src/styles.css");
    assert!(!source.contains("font-size: 11px"));
}

#[test]
fn failed_plan_and_lecture_flip_their_running_children() {
    // P-132：panic 路径（launch 的 catch_unwind）只翻主行，子行残留
    // running——恢复时 begin_step/begin_unit 按原 attempt 与 request_id
    // 复用残骸请求，命中未完成的上游行走，首次恢复必在该步骤失败一次
    let (app, state) = setup();
    let store = state.store().unwrap();
    let timestamp = now().unwrap();
    store.conn.execute(
        "INSERT INTO learning_plans (status, provider_id, input_json, current_step, created_at, updated_at) VALUES ('running', 'p1', '{}', 0, ?1, ?1)",
        params![timestamp],
    ).unwrap();
    let plan = store.conn.last_insert_rowid();
    store.conn.execute(
        "INSERT INTO learning_plan_steps (plan_id, step_index, status, attempt, request_id, created_at, updated_at) VALUES (?1, 0, 'running', 1, 'plan-1-1-1', ?2, ?2)",
        params![plan, timestamp],
    ).unwrap();
    store.conn.execute(
        "INSERT INTO learning_lectures (plan_id, stage_id, version, status, current_unit, updated_at) VALUES (?1, 'stage-1', 1, 'running', 0, ?2)",
        params![plan, timestamp],
    ).unwrap();
    store.conn.execute(
        "INSERT INTO learning_lecture_units (plan_id, stage_id, version, unit_index, node_id, status, attempt, request_id, updated_at) VALUES (?1, 'stage-1', 1, 0, 'prob', 'running', 1, 'lecture-1-stage-1-1-1', ?2)",
        params![plan, timestamp],
    ).unwrap();
    fail_plan(
        app.handle(),
        &state,
        plan,
        BackendError::new("task_panicked", "学习生成任务异常终止，请从已保存步骤恢复"),
    )
    .unwrap();
    lecture::fail_lecture(
        app.handle(),
        &state,
        plan,
        "stage-1",
        BackendError::new("task_panicked", "讲义任务异常终止，请恢复已保存单元"),
    )
    .unwrap();
    let step: String = store
        .conn
        .query_row(
            "SELECT status FROM learning_plan_steps WHERE plan_id = ?1 AND step_index = 0",
            params![plan],
            |row| row.get(0),
        )
        .unwrap();
    let unit: String = store
        .conn
        .query_row(
            "SELECT status FROM learning_lecture_units WHERE plan_id = ?1 AND stage_id = 'stage-1' AND version = 1 AND unit_index = 0",
            params![plan],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(step, "failed", "残留 running 的步骤必须随主行翻终态");
    assert_eq!(unit, "failed", "残留 running 的单元必须随主行翻终态");
}

#[test]
fn reading_the_running_lecture_version_reports_progress_instead_of_not_found() {
    // P-008：版本行只在全部单元完成后写入——生成中/失败的当前版本没有
    // 版本行，按版本号读取一律 not_found，生成全程弹错误横幅并把真实
    // 失败原因盖成「讲义历史版本不存在」
    let (app, state) = setup();
    let material_id = add_material(&app, &state);
    let server = model_server(material_id, false);
    configure_provider(&app, &state, &server.url());
    let started = start(app.handle(), &state, input(material_id)).unwrap();
    let _ = wait_terminal(&state, &started.id);
    actions::adopt(app.handle(), &state, &started.id).unwrap();
    let store = state.store().unwrap();
    let timestamp = now().unwrap();
    let plan = plan_id(&started.id).unwrap();
    store.conn.execute(
        "INSERT INTO learning_lectures (plan_id, stage_id, version, status, current_unit, updated_at) VALUES (?1, 'stage-1', 1, 'running', 1, ?2)",
        params![plan, timestamp],
    ).unwrap();
    store.conn.execute(
        "INSERT INTO learning_lecture_units (plan_id, stage_id, version, unit_index, node_id, status, attempt, updated_at) VALUES (?1, 'stage-1', 1, 0, 'prob', 'done', 1, ?2)",
        params![plan, timestamp],
    ).unwrap();
    let reading = lecture::get(&state, &started.id, "stage-1", Some(1)).unwrap();
    assert_eq!(reading.version, 1);
    assert_eq!(reading.status, "running");
    assert_eq!(reading.completed_units, 1);
    // 真正的历史版本（已写入版本行）仍按完成态返回
    store.conn.execute(
        "INSERT INTO learning_lecture_versions (plan_id, stage_id, version, created_at) VALUES (?1, 'stage-1', 1, ?2)",
        params![plan, timestamp],
    ).unwrap();
    let historical = lecture::get(&state, &started.id, "stage-1", Some(1)).unwrap();
    assert_eq!(historical.status, "done");
    // 不存在的历史版本仍然是 not_found
    let missing = lecture::get(&state, &started.id, "stage-1", Some(7)).unwrap_err();
    assert_eq!(missing.code, "not_found");
}

// P-059/P-066：方案与讲义读取（整份方案 JSON 反序列化、全部单元正文与
// 用量）、采用方案（逐排期条目建任务）原为同步命令——命令体在主线程
// 执行，事件刷新与「采用此方案」期间窗口冻结。回归守卫盯住命令声明
// 本身（运行时无法从返回值观察执行线程）。
#[test]
fn heavy_learning_commands_are_declared_async() {
    let source = include_str!("commands.rs");
    for name in ["get_learning_plan", "get_lecture", "adopt_learning_plan"] {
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

// P-070/P-071：辅导面板发送按钮与大字模式下的视口锚定层——前者按
// DESIGN.md 的 44px 触屏下限，后者的 100dvh 必须按 zoom 折算，否则
// 大字模式下抽屉输入区与专注层退出提示落到视口外。
#[test]
fn tutor_send_button_and_large_text_layers_meet_the_viewport_contract() {
    let source = include_str!("../../../../src/styles.css");
    let rule = |selector: &str| -> String {
        let needle = format!("\n{selector} {{");
        let start = source
            .find(&needle)
            .unwrap_or_else(|| panic!("样式表缺少规则 {selector}"));
        let rest = &source[start + 1..];
        let end = rest
            .find('}')
            .unwrap_or_else(|| panic!("规则 {selector} 未闭合"));
        rest[..=end].to_string()
    };
    let send = rule(".composer-bottom > button");
    assert!(
        send.contains("width: 44px") && send.contains("height: 44px"),
        "辅导面板发送按钮须不小于 44px（DESIGN.md 触屏路径下限），实际：{send}"
    );
    let drawer = rule(".global-tutor");
    assert!(
        drawer.contains("height: calc(100dvh / var(--ui-zoom))"),
        "导师抽屉高度须按 zoom 折算，否则大字模式下绘制到视口 112%，输入区落到视口外，实际：{drawer}"
    );
    let focus = rule(".focus-overlay");
    assert!(
        focus.contains("height: calc(100dvh / var(--ui-zoom))")
            && focus.contains("min-height: calc(100dvh / var(--ui-zoom))"),
        "专注层高度须按 zoom 折算，否则大字模式下底部退出提示落到视口外，实际：{focus}"
    );
    assert!(
        source.contains("--ui-zoom: 1;") && source.contains("--ui-zoom: 1.12;"),
        "--ui-zoom 必须同时声明常规值与大字模式值"
    );
}

// P-071 复核：视口锚定长度一律按 zoom 折算。大字模式对 body 施加
// zoom 1.12，未折算的 100dvh 会画到视口的 112%——固定层（抽屉/专注层）
// 内容落到视口外，页面级 min-height 则多出约 12% 的可滚动高度。折算顺序
// 按「局部高度（122px 顶栏）也在缩放坐标系内」定：先折算视口再减去局部
// 高度，粘性偏移同理保持局部值。
#[test]
fn viewport_anchored_lengths_are_zoom_folded() {
    let source = include_str!("../../../../src/styles.css");
    for (index, line) in source.lines().enumerate() {
        if !line.contains("100dvh") || !line.contains("height") {
            continue;
        }
        assert!(
            line.contains("var(--ui-zoom)"),
            "styles.css:{} 的视口锚定长度未按 zoom 折算——大字模式下会画到视口 112%：{}",
            index + 1,
            line.trim()
        );
    }
    // 导师面板：高度先折算视口再减去 122px 局部顶栏高度，粘性偏移保持局部值
    // （媒体查询内的缩进规则，与基线 .tutor-panel 区分）
    let rule = |needle: &str| -> String {
        let start = source
            .find(needle)
            .unwrap_or_else(|| panic!("样式表缺少规则 {needle}"));
        let rest = &source[start + 1..];
        let end = rest
            .find('}')
            .unwrap_or_else(|| panic!("规则 {needle} 未闭合"));
        rest[..=end].to_string()
    };
    let panel = rule("\n  .tutor-panel {");
    assert!(
        panel.contains("calc(100dvh / var(--ui-zoom) - 122px)") && panel.contains("top: 122px"),
        "导师面板须按「先折算视口再减去局部顶栏高度」计算，粘性偏移保持局部值——否则大字模式下压住顶栏或底部留空，实际：{panel}"
    );
    for selector in [
        "\nbody {",
        "\n.app-shell {",
        "\n.study-page {",
        "\n.agent-workspace-page {",
    ] {
        let rule = rule(selector);
        assert!(
            rule.contains("calc(100dvh / var(--ui-zoom)"),
            "{selector} 的视口锚定高度须按 zoom 折算，否则整页多出约 12% 的可滚动高度，实际：{rule}"
        );
    }
}

// P-059/P-068 复核：读命令改为 async（命令体在阻塞线程执行）后，同参数的
// 并发读取不再按发起顺序返回——旧快照后到会覆盖新快照（直播输出回退、
// 方案状态回退）。回归守卫盯住现存 getProviderChat / getLearningPlan 调用
// 点附近必须带序号守卫；练习页只消费已校验题目，不得恢复原始流轮询。
#[test]
fn async_read_commands_keep_response_order_guards() {
    let guarded = |source: &str, call: &str, tokens: &[&str], label: &str| -> usize {
        let mut rest = source;
        let mut count = 0usize;
        while let Some(at) = rest.find(call) {
            count += 1;
            let mut end = (at + 320).min(rest.len());
            while end > at && !rest.is_char_boundary(end) {
                end -= 1;
            }
            let window = &rest[at..end];
            assert!(
                tokens.iter().any(|token| window.contains(token)),
                "{label} 的第 {count} 处 {call} 缺少响应序号守卫（{tokens:?}）——读命令异步化后旧响应会覆盖新响应"
            );
            rest = &rest[at + call.len()..];
        }
        assert!(count > 0, "{label} 未找到 {call} 调用点");
        count
    };
    let generator = include_str!("../../../../src/pages/PlanGenerator.tsx");
    guarded(
        generator,
        "getProviderChat(",
        &["liveChatSeq"],
        "PlanGenerator.tsx",
    );
    guarded(
        generator,
        "getLearningPlan(",
        &["planEventSeq", "selectSeq"],
        "PlanGenerator.tsx",
    );
    let study = include_str!("../../../../src/pages/StudyRoom.tsx");
    guarded(study, "getProviderChat(", &["liveChatSeq"], "StudyRoom.tsx");
    let practice = include_str!("../../../../src/pages/Practice.tsx");
    assert!(
        !practice.contains("getProviderChat("),
        "Practice.tsx 逐题生成只展示已校验题目，不得恢复原始模型流轮询"
    );
    let projects = include_str!("../../../../src/pages/Projects.tsx");
    guarded(
        projects,
        "getProviderChat(",
        &["liveChatSeq"],
        "Projects.tsx",
    );
    let provider_hub = include_str!("../../../../src/pages/ProviderHub.tsx");
    guarded(
        provider_hub,
        "getProviderChat(",
        &["liveChatSeq"],
        "ProviderHub.tsx",
    );
    let exam = include_str!("../../../../src/components/ExamWorkspace.tsx");
    guarded(
        exam,
        "getProviderChat(",
        &["liveChatSeq"],
        "ExamWorkspace.tsx",
    );
    let wiki = include_str!("../../../../src/components/WikiPanel.tsx");
    guarded(wiki, "getProviderChat(", &["liveChatSeq"], "WikiPanel.tsx");
    let subjective = include_str!("../../../../src/components/SubjectivePractice.tsx");
    guarded(
        subjective,
        "getProviderChat(",
        &["liveChatSeq"],
        "SubjectivePractice.tsx",
    );
}

#[test]
fn plan_provider_rebinds_to_an_available_profile_when_the_pinned_one_is_disabled() {
    // P-095：方案创建时绑定的供应商档案被停用/删除后，模型步骤恒用旧
    // 档案会让失败方案的每次恢复都止步于 provider_disabled（方案成为
    // 死路）——档案失效时按当前路由解析可用档案并回写方案
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    let profile_input = |id: Option<String>, name: &str, enabled: bool| ProfileInput {
        id,
        name: name.into(),
        preset: Some("custom".into()),
        kind: "本地模型".into(),
        protocol: "OpenAI Chat".into(),
        base_url: "http://127.0.0.1:9".into(),
        default_model: "test-model".into(),
        models: vec!["test-model".into()],
        enabled: Some(enabled),
        note: None,
        api_key: Some("learning-test-token".into()),
    };
    let pinned = providers::upsert(
        app.handle(),
        &learning.providers,
        profile_input(None, "停用档案", true),
    )
    .unwrap();
    let available = providers::upsert(
        app.handle(),
        &learning.providers,
        profile_input(None, "可用档案", true),
    )
    .unwrap();
    providers::set_active(app.handle(), &learning.providers, &available.id).unwrap();
    // 停用方案绑定的档案——恢复路径原先恒用它，每次都止步于 provider_disabled
    providers::upsert(
        app.handle(),
        &learning.providers,
        profile_input(Some(pinned.id.clone()), "停用档案", false),
    )
    .unwrap();
    let mut plan_input = input(0);
    plan_input.provider_id = Some(pinned.id.clone());
    store
        .conn
        .execute(
            "INSERT INTO learning_plans (status, provider_id, input_json, artifacts_json, current_step, version, created_at, updated_at) VALUES ('failed', ?1, ?2, '{}', 0, 1, 'now', 'now')",
            params![
                pinned.id,
                serde_json::to_string(&plan_input).unwrap()
            ],
        )
        .unwrap();
    let rebound = crate::backend::learning::rebind_plan_provider(&learning, 1, plan_input).unwrap();
    assert_eq!(
        rebound.provider_id.as_deref(),
        Some(available.id.as_str()),
        "档案失效后应改用当前可用档案"
    );
    let stored: String = store
        .conn
        .query_row(
            "SELECT provider_id FROM learning_plans WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        stored, available.id,
        "方案绑定的档案须回写，界面显示才与实际一致"
    );
    let stored_input: String = store
        .conn
        .query_row(
            "SELECT input_json FROM learning_plans WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let stored_input: PlanInput = serde_json::from_str(&stored_input).unwrap();
    assert_eq!(
        stored_input.provider_id.as_deref(),
        Some(available.id.as_str())
    );
}

#[test]
fn lecture_provider_rebinds_when_the_plan_profile_is_disabled() {
    // P-095 同型：方案已完成、其绑定档案随后被停用/删除时，讲义生成不再
    // 止步于 provider_disabled——按当前路由解析可用档案并回写方案
    let (app, learning) = setup();
    let store = learning.store().unwrap();
    let profile_input = |id: Option<String>, name: &str, enabled: bool| ProfileInput {
        id,
        name: name.into(),
        preset: Some("custom".into()),
        kind: "本地模型".into(),
        protocol: "OpenAI Chat".into(),
        base_url: "http://127.0.0.1:9".into(),
        default_model: "test-model".into(),
        models: vec!["test-model".into()],
        enabled: Some(enabled),
        note: None,
        api_key: Some("learning-test-token".into()),
    };
    let pinned = providers::upsert(
        app.handle(),
        &learning.providers,
        profile_input(None, "停用档案", true),
    )
    .unwrap();
    let available = providers::upsert(
        app.handle(),
        &learning.providers,
        profile_input(None, "可用档案", true),
    )
    .unwrap();
    providers::set_active(app.handle(), &learning.providers, &available.id).unwrap();
    providers::upsert(
        app.handle(),
        &learning.providers,
        profile_input(Some(pinned.id.clone()), "停用档案", false),
    )
    .unwrap();
    let mut plan_input = input(0);
    plan_input.provider_id = Some(pinned.id.clone());
    store
        .conn
        .execute(
            "INSERT INTO learning_plans (status, provider_id, input_json, artifacts_json, current_step, version, created_at, updated_at) VALUES ('done', ?1, ?2, '{}', 0, 1, 'now', 'now')",
            params![
                pinned.id,
                serde_json::to_string(&plan_input).unwrap()
            ],
        )
        .unwrap();
    let plan = crate::backend::learning::get(&learning, "plan-1").unwrap();
    let resolved = crate::backend::learning::lecture::lecture_provider(&learning, &plan).unwrap();
    assert_eq!(resolved, available.id, "档案失效后讲义应改用当前可用档案");
    let stored: String = store
        .conn
        .query_row(
            "SELECT provider_id FROM learning_plans WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        stored, available.id,
        "方案绑定的档案须回写，界面显示才与实际一致"
    );
}

#[test]
fn start_learning_plan_rejects_dates_in_the_past_before_any_model_call() {
    // P-085：截止日期与硬里程碑日期过去时静默放行——排期从今天起算必然
    // 晚于该截止日，方案落地即带 within_deadline=false 的降级标记，用户
    // 白等一轮真实模型生成才拿到「天生不达标」的方案
    let (app, state) = setup();
    let material_id = add_material(&app, &state);
    let server = model_server(material_id, false);
    configure_provider(&app, &state, &server.url());
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let yesterday = validate::today().previous_day().unwrap().to_string();
    let mut past_deadline = input(material_id);
    past_deadline.deadline = yesterday.clone();
    let error = ipc(
        &window,
        "start_learning_plan",
        json!({"input": past_deadline}),
    )
    .unwrap_err();
    assert_eq!(error["code"], "invalid_deadline");
    let mut past_milestone = input(material_id);
    past_milestone.milestone_date = Some(yesterday);
    let error = ipc(
        &window,
        "start_learning_plan",
        json!({"input": past_milestone}),
    )
    .unwrap_err();
    assert_eq!(error["code"], "invalid_milestone_date");
    assert_eq!(server.request_count(), 0, "拒绝前不得发起真实模型调用");
    assert!(
        state
            .store()
            .unwrap()
            .conn
            .query_row("SELECT COUNT(*) FROM learning_plans", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
            == 0
    );
}
