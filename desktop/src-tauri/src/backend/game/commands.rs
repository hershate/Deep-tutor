use super::GameOverview;
use crate::backend::error::{BackendError, Result};
use crate::backend::{game::GameState, BackendState};
use tauri::{AppHandle, Manager, Runtime, State};

// 聚合读按 get_dashboard 口径放阻塞线程，避免主线程热路径卡顿
#[tauri::command(async)]
pub async fn get_game_overview<R: Runtime + 'static>(app: AppHandle<R>) -> Result<GameOverview> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let state = app.state::<BackendState>();
            super::overview(&GameState::new(&state.learning))
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "激励层概览任务执行异常终止"))?
}

#[tauri::command]
pub fn activate_pet<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    line: String,
) -> Result<GameOverview> {
    super::activate_pet(&app, &GameState::new(&state.learning), &line)
}

#[tauri::command]
pub fn level_up<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    line: String,
) -> Result<GameOverview> {
    super::level_up(&app, &GameState::new(&state.learning), &line)
}

#[tauri::command]
pub fn care_for_pet<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    line: String,
    action: String,
) -> Result<GameOverview> {
    super::care_for_pet(&app, &GameState::new(&state.learning), &line, &action)
}
