use super::{
    CareerEntry, DungeonState, GachaHistoryEntry, GameLedgerEntry, GameOverview, InventoryItem,
    PetSkill, ShopView,
};
use crate::backend::error::{BackendError, Result};
use crate::backend::{game::GameState, BackendState};
use tauri::{AppHandle, Manager, Runtime};

// S1（B-s1）：全部游戏命令 async 化——Tauri v2 的同步命令在主线程执行
// （v2.tauri.app/develop/calling-rust），旧实现 16 个同步命令在主线程开关
// SQLite 连接、跑事务，busy_timeout 最长 10 秒时整个窗口冻结。统一改为
// `#[tauri::command(async)]` + `spawn_blocking` + `with_principal`，
// 与本文件既有的 get_game_overview / ensure_dungeon_layer 同构

// 聚合读按 get_dashboard 口径放阻塞线程，避免主线程热路径卡顿
#[tauri::command(async)]
pub async fn get_game_overview<R: Runtime + 'static>(app: AppHandle<R>) -> Result<GameOverview> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::overview(&GameState::new(&backend.learning))
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "激励层概览任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn activate_pet<R: Runtime + 'static>(
    app: AppHandle<R>,
    line: String,
) -> Result<GameOverview> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::activate_pet(&app, &GameState::new(&backend.learning), &line)
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "切换出战伙伴任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn level_up<R: Runtime + 'static>(
    app: AppHandle<R>,
    line: String,
    times: i64,
    requestId: Option<String>,
) -> Result<GameOverview> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::level_up(
                &app,
                &GameState::new(&backend.learning),
                &line,
                times,
                requestId,
            )
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "伙伴升级任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn care_for_pet<R: Runtime + 'static>(
    app: AppHandle<R>,
    line: String,
    action: String,
    requestId: Option<String>,
) -> Result<GameOverview> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::care_for_pet(
                &app,
                &GameState::new(&backend.learning),
                &line,
                &action,
                requestId,
            )
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "照看伙伴任务执行异常终止"))?
}

// 秘境族：开始/层结算/复活涉及随机题组生成（内部 spawn worker），放阻塞线程
#[tauri::command(async)]
pub async fn start_dungeon<R: Runtime + 'static>(
    app: AppHandle<R>,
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

#[tauri::command(async)]
pub async fn settle_dungeon_layer<R: Runtime + 'static>(
    app: AppHandle<R>,
    runId: i64,
) -> Result<DungeonState> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::settle_dungeon_layer(&app, &GameState::new(&backend.learning), runId)
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "秘境层结算任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn revive_dungeon<R: Runtime + 'static>(
    app: AppHandle<R>,
    runId: i64,
    requestId: Option<String>,
    retryMode: Option<String>,
) -> Result<DungeonState> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::revive_dungeon(
                &app,
                &backend.practice,
                &GameState::new(&backend.learning),
                runId,
                requestId,
                retryMode,
            )
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "秘境复活任务执行异常终止"))?
}

// 层题组生成涉及 LLM 供应商，保持 async + spawn_blocking
#[tauri::command(async)]
pub async fn ensure_dungeon_layer<R: Runtime + 'static>(
    app: AppHandle<R>,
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

#[tauri::command(async)]
pub async fn abandon_dungeon<R: Runtime + 'static>(
    app: AppHandle<R>,
    runId: i64,
) -> Result<DungeonState> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::abandon_dungeon(&app, &GameState::new(&backend.learning), runId)
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "秘境放弃任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn gacha_pull<R: Runtime + 'static>(
    app: AppHandle<R>,
    pool: String,
    pulls: i64,
    requestId: Option<String>,
) -> Result<Vec<GachaHistoryEntry>> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::gacha_pull(
                &app,
                &GameState::new(&backend.learning),
                &pool,
                pulls,
                requestId,
            )
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "祈愿任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn list_gacha_history<R: Runtime + 'static>(
    app: AppHandle<R>,
    beforeId: Option<i64>,
    limit: Option<i64>,
) -> Result<Vec<GachaHistoryEntry>> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::list_gacha_history(&GameState::new(&backend.learning), beforeId, limit)
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "抽卡历史读取任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn list_game_ledger<R: Runtime + 'static>(
    app: AppHandle<R>,
    beforeId: Option<i64>,
    limit: Option<i64>,
) -> Result<Vec<GameLedgerEntry>> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::list_game_ledger(&GameState::new(&backend.learning), beforeId, limit)
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "经济账本读取任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn export_gacha_history_file<R: Runtime + 'static>(
    app: AppHandle<R>,
    destination: String,
) -> Result<serde_json::Value> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            let content = super::export_gacha_history(&GameState::new(&backend.learning))?;
            let bytes = serde_json::to_vec_pretty(&content)
                .map_err(|_| BackendError::new("export_failed", "祈愿历史序列化失败"))?;
            super::super::write_export_bytes(&app, &destination, &bytes)
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "祈愿历史导出任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn list_inventory<R: Runtime + 'static>(app: AppHandle<R>) -> Result<Vec<InventoryItem>> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::list_inventory(&GameState::new(&backend.learning))
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "背包读取任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn get_shop<R: Runtime + 'static>(app: AppHandle<R>) -> Result<ShopView> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::get_shop(&GameState::new(&backend.learning))
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "商店读取任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn buy_equipment<R: Runtime + 'static>(
    app: AppHandle<R>,
    itemId: String,
    requestId: Option<String>,
) -> Result<Vec<InventoryItem>> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::buy_equipment(&app, &GameState::new(&backend.learning), &itemId, requestId)
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "装备购买任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn toggle_carry_item<R: Runtime + 'static>(
    app: AppHandle<R>,
    inventoryId: i64,
    carried: bool,
) -> Result<Vec<InventoryItem>> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::toggle_carry_item(
                &app,
                &GameState::new(&backend.learning),
                inventoryId,
                carried,
            )
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "装备携带切换任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn list_pet_skills<R: Runtime + 'static>(
    app: AppHandle<R>,
    line: String,
) -> Result<Vec<PetSkill>> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::list_pet_skills(&GameState::new(&backend.learning), &line)
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "技能列表读取任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn set_carried_skills<R: Runtime + 'static>(
    app: AppHandle<R>,
    line: String,
    ids: Vec<String>,
) -> Result<Vec<PetSkill>> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::set_carried_skills(&app, &GameState::new(&backend.learning), &line, &ids)
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "技能携带任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn list_careers<R: Runtime + 'static>(app: AppHandle<R>) -> Result<Vec<CareerEntry>> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::list_careers(&GameState::new(&backend.learning))
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "门类目录读取任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn promote_career<R: Runtime + 'static>(
    app: AppHandle<R>,
    line: String,
    careerId: String,
    requestId: Option<String>,
) -> Result<GameOverview> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::promote_career(
                &app,
                &GameState::new(&backend.learning),
                &line,
                &careerId,
                requestId,
            )
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "门类转职任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn set_appearance<R: Runtime + 'static>(
    app: AppHandle<R>,
    line: String,
    appearance: serde_json::Value,
) -> Result<GameOverview> {
    let principal = super::super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::super::security::with_principal(principal, || {
            let backend = app.state::<BackendState>();
            super::set_appearance(&app, &GameState::new(&backend.learning), &line, appearance)
        })
    })
    .await
    .map_err(|_| BackendError::new("internal_error", "形象保存任务执行异常终止"))?
}
