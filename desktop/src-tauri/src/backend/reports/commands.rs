use super::super::{error::Result, BackendState};
use super::{
    AdoptionResult, CalendarReport, CheckinInput, FocusOverview, FocusSession, LearningReport,
    ReportDownload, ReportState,
};
use tauri::{AppHandle, Runtime, State};

// 90#8：报表对 focus_sessions / learning_node_evidence / practice_answers
// 全量聚合 + JSON 解析，原先同步命令在主线程执行，历史数据多时打开延迟
// 线性增长；移后台（73#8 范式）
#[tauri::command(async)]
pub async fn get_learning_report<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    period: Option<String>,
    snapshot_id: Option<i64>,
) -> Result<LearningReport> {
    // 23#7：principal 传播（guard 的 thread-local 到不了阻塞线程）
    let principal = super::super::security::session_principal_existing(&app)?;
    let report = ReportState::new(&state.learning);
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            super::get_report(&report, period.as_deref(), snapshot_id)
        })
    })
    .await
    .map_err(|_| {
        super::super::error::BackendError::new("internal_error", "报表统计任务执行异常终止")
    })?
}

#[tauri::command]
pub fn get_learning_calendar(state: State<'_, BackendState>) -> Result<CalendarReport> {
    super::get_calendar(&ReportState::new(&state.learning))
}

#[tauri::command]
pub fn get_focus_overview(state: State<'_, BackendState>) -> Result<FocusOverview> {
    super::get_focus(&ReportState::new(&state.learning))
}

#[tauri::command]
pub fn start_focus_session<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    task_id: Option<i64>,
    planned_seconds: u64,
) -> Result<FocusSession> {
    super::start_focus(
        &app,
        &ReportState::new(&state.learning),
        task_id,
        planned_seconds,
    )
}

#[tauri::command]
pub fn complete_focus_session<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
) -> Result<FocusSession> {
    super::complete_focus(&app, &ReportState::new(&state.learning))
}

#[tauri::command]
pub fn pause_focus_session<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
) -> Result<FocusSession> {
    super::pause_focus(&app, &ReportState::new(&state.learning))
}

#[tauri::command]
pub fn resume_focus_session<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
) -> Result<FocusSession> {
    super::resume_focus(&app, &ReportState::new(&state.learning))
}

#[tauri::command]
pub fn cancel_focus_session<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
) -> Result<FocusSession> {
    super::cancel_focus(&app, &ReportState::new(&state.learning))
}

#[tauri::command]
pub fn save_study_checkin<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    input: CheckinInput,
) -> Result<CalendarReport> {
    super::save_checkin(&app, &ReportState::new(&state.learning), input)
}

// 103#5：采纳建议与 get_report 同一全量聚合实现（90#8 自述成本）——原先
// 同步命令在主线程执行，报表页点击「采纳」即冻结；移后台。采纳含写
//（replace_collection/start_focus），命令层事件发射顺序保持在闭包内不变
#[tauri::command(async)]
pub async fn adopt_report_recommendations<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    ids: Vec<String>,
    period: Option<String>,
) -> Result<AdoptionResult> {
    let principal = super::super::security::session_principal(&app)?;
    let report = ReportState::new(&state.learning);
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            super::adopt_recommendations(&app, &report, ids, period)
        })
    })
    .await
    .map_err(|_| {
        super::super::error::BackendError::new("internal_error", "建议采纳任务执行异常终止")
    })?
}

// 90#8：报表导出叠加全量聚合与 PDF 渲染，随报表命令一并移后台（90#1 同族）
#[tauri::command(async)]
pub async fn export_learning_report<R: Runtime + 'static>(
    app: AppHandle<R>,
    destination: String,
    period: Option<String>,
    snapshot_id: Option<i64>,
) -> Result<ReportDownload> {
    use tauri::Manager;
    super::super::reject_data_root_destination(&app, std::path::Path::new(&destination))?;
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<BackendState>();
        super::super::security::with_principal(principal, || {
            super::export_report(
                &app,
                &ReportState::new(&state.learning),
                std::path::Path::new(&destination),
                period.as_deref(),
                snapshot_id,
            )
        })
    })
    .await
    .map_err(|_| {
        super::super::error::BackendError::new("internal_error", "报表导出任务执行异常终止")
    })?
}
