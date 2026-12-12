use super::super::{error::Result, BackendState};
use super::{AnswerResult, GenerateInput, Mistake, PracticeSet, PracticeSetDetail};
use serde_json::Value;
use tauri::{AppHandle, Runtime, State};

/// P-069：交卷写事务用 BEGIN IMMEDIATE 取写锁——备份导入/VACUUM/重置的
/// 长写事务期间，原先同步命令在主线程上等待 busy_timeout（10 秒），
/// 窗口被系统标记「未响应」；移后台（127#2/141#2 同款，61#3 返工的
/// guard::scoped 保证写入落在该用户自己的工作区）
async fn background<R: Runtime + 'static, T: Send + 'static>(
    app: AppHandle<R>,
    task: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tauri::async_runtime::spawn_blocking(move || super::super::security::guard::scoped(&app, task))
        .await
        .map_err(|_| {
            super::super::error::BackendError::new("internal_error", "练习任务执行异常终止")
        })?
}

#[tauri::command]
pub fn generate_practice<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    input: GenerateInput,
) -> Result<PracticeSetDetail> {
    super::generate(&app, &state.practice, input)
}

#[tauri::command]
pub fn get_practice_set<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    id: i64,
) -> Result<PracticeSetDetail> {
    // 13#24：考试到期不再永久停留 ready——读取详情时惰性收卷
    // （未答按 0 分落定），遗忘交卷的试卷不会悬空成绩与错题
    super::lazy_finalize_expired_exam(&app, &state.practice, id)?;
    super::detail(&state.practice, id)
}

/// P-009：考试计时从学生首次打开试卷起算——读取详情不再起算。原先
/// get_practice_set 无条件起算，而前端在挂载与每次 practice.* 事件后
/// 自动拉详情，学生还没开卷限时已在流逝，到期后惰性收卷按 0 分落定。
/// 本命令只在试卷真正呈现时调用，重复调用沿用已起算的计时。
#[tauri::command]
pub fn start_practice_exam_timer(
    state: State<'_, BackendState>,
    id: i64,
) -> Result<PracticeSetDetail> {
    super::start_exam_timer(&state.practice, id)?;
    super::detail(&state.practice, id)
}

#[tauri::command]
pub fn list_practice_history(state: State<'_, BackendState>) -> Result<Vec<PracticeSet>> {
    super::history(&state.practice)
}

#[tauri::command]
pub fn cancel_practice_generation<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    id: i64,
) -> Result<PracticeSetDetail> {
    super::cancel(&app, &state.practice, id)?;
    super::detail(&state.practice, id)
}

#[tauri::command]
pub fn resume_practice_generation<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    id: i64,
) -> Result<PracticeSetDetail> {
    super::resume(&app, &state.practice, id)
}

// P-069：交卷写事务用 BEGIN IMMEDIATE 取写锁——备份导入/VACUUM/重置的
// 长写事务期间，原先同步命令在主线程上等待 busy_timeout（10 秒），
// 窗口被系统标记「未响应」；移后台（127#2/141#2 同款）
#[tauri::command(async)]
pub async fn submit_practice_answer<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    set_id: i64,
    question_id: i64,
    answer: Value,
) -> Result<AnswerResult> {
    let practice = state.practice.shared();
    let inner = app.clone();
    background(app, move || {
        super::submit(&inner, &practice, set_id, question_id, answer)
    })
    .await
}

#[tauri::command]
pub fn submit_exam<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    id: i64,
) -> Result<PracticeSetDetail> {
    super::exams::finalize(&app, &state.practice, id)
}

#[tauri::command]
pub fn list_practice_mistakes<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
) -> Result<Vec<Mistake>> {
    super::mistakes(&app, &state.practice)
}

/// 37#5：错题 JSON 改为用户选择位置后由原生后端落盘（替代 WebView Blob 下载）。
// 103#7：错题 JSON 构建+落盘（37#5 导出族，对照 90#4 已移后台的
// export_usage_csv_file）原先同步命令在主线程执行；移后台
#[tauri::command(async)]
pub async fn export_practice_mistakes_file<R: Runtime + 'static>(
    app: AppHandle<R>,
    destination: String,
) -> Result<Value> {
    use tauri::Manager;
    let principal = super::super::security::session_principal(&app)?;
    let practice = {
        let state = app.state::<BackendState>();
        state.practice.shared()
    };
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let content = super::export_mistakes(&app, &practice)?;
            let bytes = serde_json::to_vec_pretty(&content).map_err(|_| {
                super::super::error::BackendError::new("export_failed", "错题内容序列化失败")
            })?;
            super::super::write_export_bytes(&app, &destination, &bytes)
        })
    })
    .await
    .map_err(|_| {
        super::super::error::BackendError::new("internal_error", "错题导出任务执行异常终止")
    })?
}

#[tauri::command]
pub fn set_practice_bookmark<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    question_id: i64,
    bookmarked: bool,
) -> Result<()> {
    super::bookmark(&app, &state.practice, question_id, bookmarked)
}

#[tauri::command]
pub fn set_practice_mistake_mastered<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    question_id: i64,
    mastered: bool,
) -> Result<()> {
    super::set_mistake_mastered(&app, &state.practice, question_id, mastered)
}

#[tauri::command]
pub fn cancel_practice_answer<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    answer_id: i64,
) -> Result<PracticeSetDetail> {
    super::subjective::cancel(&app, &state.practice, answer_id)
}

#[tauri::command]
pub fn resume_practice_answer<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    answer_id: i64,
) -> Result<PracticeSetDetail> {
    super::subjective::resume(&app, &state.practice, answer_id)
}

/// 123#7：主观评分永久失败的终局出口——显式放弃该题按 0 分收尾
#[tauri::command]
pub fn abandon_practice_answer<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    answer_id: i64,
) -> Result<PracticeSetDetail> {
    super::subjective::abandon(&app, &state.practice, answer_id)
}

// B-s10（S2）：主观题草稿三命令——读/写/清；写走后台（文本上限 30000 字节校验）
#[tauri::command]
pub fn get_practice_answer_draft(
    state: State<'_, BackendState>,
    questionId: i64,
) -> Result<String> {
    super::get_answer_draft(&state.practice, questionId)
}

#[tauri::command]
pub fn set_practice_answer_draft<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    questionId: i64,
    text: String,
) -> Result<()> {
    let _ = &app;
    super::set_answer_draft(&state.practice, questionId, &text)
}

#[tauri::command]
pub fn clear_practice_answer_draft(state: State<'_, BackendState>, questionId: i64) -> Result<()> {
    super::clear_answer_draft(&state.practice, questionId)
}

#[tauri::command(async)]
pub async fn list_bank_items<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    subject: Option<String>,
    stage: Option<String>,
    difficulty: Option<i64>,
    targetPlanId: Option<String>,
    nodeKey: Option<String>,
    cursor: Option<i64>,
    limit: Option<i64>,
) -> Result<Value> {
    let practice = state.practice.shared();
    background(app, move || {
        super::bank::list(
            &practice,
            subject,
            stage,
            difficulty,
            targetPlanId,
            nodeKey,
            cursor,
            limit,
        )
    })
    .await
}
#[tauri::command(async)]
pub async fn register_bank_source<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    input: Value,
) -> Result<Value> {
    let practice = state.practice.shared();
    background(app, move || super::bank::register_source(&practice, input)).await
}
#[tauri::command(async)]
pub async fn list_bank_sources<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
) -> Result<Value> {
    let practice = state.practice.shared();
    background(app, move || super::bank::sources(&practice)).await
}
#[tauri::command(async)]
pub async fn import_bank_file<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    path: String,
    sourceId: i64,
) -> Result<Value> {
    let practice = state.practice.shared();
    let inner = app.clone();
    background(app, move || {
        super::bank::import(&inner, &practice, &path, sourceId)
    })
    .await
}
#[tauri::command(async)]
pub async fn promote_questions_to_bank<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    setId: i64,
) -> Result<Value> {
    let practice = state.practice.shared();
    let inner = app.clone();
    background(app, move || {
        super::bank::promote_set(&inner, &practice, setId)
    })
    .await
}
#[tauri::command(async)]
pub async fn create_bank_practice_set<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    planId: String,
    itemIds: Vec<i64>,
    feedbackMode: Option<String>,
) -> Result<PracticeSetDetail> {
    let practice = state.practice.shared();
    let inner = app.clone();
    background(app, move || {
        super::bank::create_set(&inner, &practice, &planId, itemIds, feedbackMode)
    })
    .await
}
#[tauri::command(async)]
pub async fn resolve_bank_dedup<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    keep: bool,
) -> Result<Value> {
    let practice = state.practice.shared();
    let inner = app.clone();
    background(app, move || {
        super::bank::resolve_all(&inner, &practice, keep)
    })
    .await
}
#[tauri::command(async)]
pub async fn resolve_bank_dedup_item<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    itemId: i64,
    keep: bool,
) -> Result<Value> {
    let practice = state.practice.shared();
    let inner = app.clone();
    background(app, move || {
        super::bank::resolve_item(&inner, &practice, itemId, keep)
    })
    .await
}
#[tauri::command(async)]
pub async fn cleanup_bank_dedup<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
) -> Result<Value> {
    let practice = state.practice.shared();
    let inner = app.clone();
    background(app, move || {
        let store = practice.store()?;
        let result = super::bank::cleanup_pending(&store.conn)?;
        let event = super::super::store::Store::event(
            &store.conn,
            "practice.bank_maintenance",
            result.clone(),
        )?;
        super::super::commands::emit(&inner, &event);
        Ok(result)
    })
    .await
}
#[tauri::command(async)]
pub async fn set_bank_item_difficulty<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    itemId: i64,
    star: i64,
    p: Option<f64>,
    reason: String,
) -> Result<Value> {
    let practice = state.practice.shared();
    let inner = app.clone();
    background(app, move || {
        super::bank::set_difficulty(&inner, &practice, itemId, star, p, reason)
    })
    .await
}
#[tauri::command(async)]
pub async fn set_bank_dedup_retention<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    days: i64,
) -> Result<Value> {
    let practice = state.practice.shared();
    background(app, move || super::bank::set_retention(&practice, days)).await
}

#[tauri::command(async)]
pub async fn review_bank_item<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    itemId: i64,
    reviewerProvider: String,
) -> Result<Value> {
    let practice = state.practice.shared();
    let inner = app.clone();
    background(app, move || {
        super::bank_review::review(&inner, &practice, itemId, reviewerProvider)
    })
    .await
}
#[tauri::command(async)]
pub async fn review_bank_dedup_item<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    itemId: i64,
    reviewerProvider: String,
) -> Result<Value> {
    let practice = state.practice.shared();
    let inner = app.clone();
    background(app, move || {
        super::bank_review::review_dedup(&inner, &practice, itemId, reviewerProvider)
    })
    .await
}
#[tauri::command(async)]
pub async fn judge_bank_item_difficulty<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    itemId: i64,
) -> Result<Value> {
    let practice = state.practice.shared();
    let inner = app.clone();
    background(app, move || {
        super::bank_review::judge_difficulty(&inner, &practice, itemId)
    })
    .await
}
#[tauri::command(async)]
pub async fn remap_bank_difficulty<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    sourceId: i64,
    mapping: Value,
    reason: String,
) -> Result<Value> {
    let practice = state.practice.shared();
    let inner = app.clone();
    background(app, move || {
        super::bank_review::remap(&inner, &practice, sourceId, mapping, reason)
    })
    .await
}
#[tauri::command(async)]
pub async fn retire_bank_source<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    sourceId: i64,
) -> Result<Value> {
    let practice = state.practice.shared();
    let inner = app.clone();
    background(app, move || {
        super::bank_review::retire_source(&inner, &practice, sourceId)
    })
    .await
}

#[tauri::command(async)]
pub async fn set_bank_relation_verification<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    itemId: i64,
    targetPlanId: String,
    nodeKey: String,
    verified: bool,
) -> Result<Value> {
    let practice = state.practice.shared();
    let inner = app.clone();
    background(app, move || {
        super::bank::set_relation_verification(
            &inner,
            &practice,
            itemId,
            &targetPlanId,
            &nodeKey,
            verified,
        )
    })
    .await
}

#[tauri::command(async)]
pub async fn get_learning_mastery<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    planId: String,
) -> Result<Value> {
    let practice = state.practice.shared();
    background(app, move || super::mastery::overview(&practice, &planId)).await
}

#[tauri::command(async)]
pub async fn get_question_knowledge_network<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    questionId: Option<i64>,
    bankItemId: Option<i64>,
    focusPlanId: Option<String>,
    focusNodeKey: Option<String>,
    cursor: Option<i64>,
    limit: Option<i64>,
) -> Result<Value> {
    let practice = state.practice.shared();
    background(app, move || {
        super::network::question_network(
            &practice,
            questionId,
            bankItemId,
            focusPlanId,
            focusNodeKey,
            cursor,
            limit,
        )
    })
    .await
}
