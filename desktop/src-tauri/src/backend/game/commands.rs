use super::{
    CareerEntry, DungeonState, GachaHistoryEntry, GameOverview, InventoryItem, PetSkill, ShopView,
};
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

// 秘境族：开始/层结算/复活涉及随机题组生成（内部 spawn worker），放阻塞线程
#[tauri::command(async)]
pub async fn start_dungeon<R: Runtime + 'static>(
    app: AppHandle<R>,
    _state: State<'_, BackendState>,
    line: String,
    stage: String,
) -> Result<DungeonState> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::start_dungeon(
                &app,
                &backend.practice,
                &GameState::new(&backend.learning),
                &line,
                &stage,
            )
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "秘境开启任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn get_dungeon_state<R: Runtime + 'static>(app: AppHandle<R>) -> Result<DungeonState> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::dungeon_state(&GameState::new(&backend.learning))
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "秘境状态读取任务执行异常终止"))?
}

#[tauri::command]
pub fn settle_dungeon_layer<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    runId: i64,
) -> Result<DungeonState> {
    super::settle_dungeon_layer(&app, &GameState::new(&state.learning), runId)
}

#[tauri::command]
pub fn revive_dungeon<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    runId: i64,
) -> Result<DungeonState> {
    // D-17（S0-③）：复活后立即补齐当前层题组——需要 practice 通道
    super::revive_dungeon(
        &app,
        &state.practice,
        &GameState::new(&state.learning),
        runId,
    )
}

// 层题组生成涉及 LLM 供应商，保持 async + spawn_blocking
#[tauri::command(async)]
pub async fn ensure_dungeon_layer<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    runId: i64,
) -> Result<DungeonState> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::ensure_dungeon_layer(
                &app,
                &backend.practice,
                &GameState::new(&backend.learning),
                runId,
            )
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "秘境层题组生成任务执行异常终止"))?
}

#[tauri::command]
pub fn abandon_dungeon<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    runId: i64,
) -> Result<DungeonState> {
    super::abandon_dungeon(&app, &GameState::new(&state.learning), runId)
}

#[tauri::command(async)]
pub async fn gacha_pull<R: Runtime + 'static>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    pool: String,
    pulls: i64,
) -> Result<Vec<GachaHistoryEntry>> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::gacha_pull(&app, &GameState::new(&backend.learning), &pool, pulls)
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "祈愿任务执行异常终止"))?
}

#[tauri::command]
pub fn list_gacha_history<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
) -> Result<Vec<GachaHistoryEntry>> {
    let _ = &app;
    super::list_gacha_history(&GameState::new(&state.learning))
}

#[tauri::command]
pub fn list_inventory<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
) -> Result<Vec<InventoryItem>> {
    let _ = &app;
    super::list_inventory(&GameState::new(&state.learning))
}

#[tauri::command]
pub fn get_shop<R: Runtime>(app: AppHandle<R>, state: State<'_, BackendState>) -> Result<ShopView> {
    let _ = &app;
    super::get_shop(&GameState::new(&state.learning))
}

#[tauri::command]
pub fn buy_equipment<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    itemId: String,
) -> Result<Vec<InventoryItem>> {
    super::buy_equipment(&app, &GameState::new(&state.learning), &itemId)
}

#[tauri::command]
pub fn toggle_carry_item<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    inventoryId: i64,
) -> Result<Vec<InventoryItem>> {
    super::toggle_carry_item(&app, &GameState::new(&state.learning), inventoryId)
}

#[tauri::command]
pub fn list_pet_skills<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    line: String,
) -> Result<Vec<PetSkill>> {
    let _ = &app;
    super::list_pet_skills(&GameState::new(&state.learning), &line)
}

#[tauri::command]
pub fn set_carried_skills<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    line: String,
    ids: Vec<String>,
) -> Result<Vec<PetSkill>> {
    super::set_carried_skills(&app, &GameState::new(&state.learning), &line, &ids)
}

#[tauri::command]
pub fn list_careers<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
) -> Result<Vec<CareerEntry>> {
    let _ = &app;
    super::list_careers(&GameState::new(&state.learning))
}

#[tauri::command]
pub fn promote_career<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    line: String,
    careerId: String,
) -> Result<GameOverview> {
    super::promote_career(&app, &GameState::new(&state.learning), &line, &careerId)
}

#[tauri::command]
pub fn set_appearance<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, BackendState>,
    line: String,
    appearance: serde_json::Value,
) -> Result<GameOverview> {
    super::set_appearance(&app, &GameState::new(&state.learning), &line, appearance)
}
