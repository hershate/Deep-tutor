use super::super::commands::emit;
use super::super::error::{BackendError, Result};
use super::super::store::Store;
use super::{active, list, ChatMessage, ProviderProfile, ProviderRequest, ProviderState};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Runtime};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

#[cfg(test)]
pub(super) static FINISH_TEST_GATE: Mutex<
    Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>,
> = Mutex::new(None);

#[cfg(test)]
fn finish_read_gate() {
    let gate = FINISH_TEST_GATE.lock().unwrap().take();
    if let Some((read, resume)) = gate {
        read.send(()).unwrap();
        resume.recv().unwrap();
    }
}

// resources/embedding 只保留旧配置兼容与历史日志读取；实际模型任务为前五项。
pub const TASKS: [&str; 7] = [
    "agent",
    "plan",
    "lecture",
    "practice",
    "wiki",
    "resources",
    "embedding",
];
const SETTINGS_KEY: &str = "routing_settings";
const INTERNAL_DIRECT_TASKS: [&str; 3] = ["bank_review", "bank_difficulty", "taxonomy"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteAssignment {
    pub provider_id: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CircuitSettings {
    pub failures: u32,
    pub cooldown: u64,
    pub timeout: u64,
    pub retries: u8,
}

impl Default for CircuitSettings {
    fn default() -> Self {
        Self {
            failures: 3,
            cooldown: 60,
            timeout: 45,
            retries: 2,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct RoutingSettings {
    pub mode: String,
    pub routes: BTreeMap<String, RouteAssignment>,
    pub aggregate_provider_ids: Vec<String>,
    pub aggregate_default: Option<String>,
    pub failover: Vec<String>,
    pub circuit: CircuitSettings,
}

impl Default for RoutingSettings {
    fn default() -> Self {
        Self {
            mode: "direct".into(),
            routes: BTreeMap::new(),
            aggregate_provider_ids: Vec::new(),
            aggregate_default: None,
            failover: Vec::new(),
            circuit: CircuitSettings::default(),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteAttemptLog {
    pub attempt: u32,
    pub provider_id: String,
    pub model: String,
    pub upstream_request_id: Option<String>,
    pub status: String,
    pub latency_ms: Option<i64>,
    pub error: Option<BackendError>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteLog {
    pub request_id: String,
    pub task: String,
    pub mode: String,
    pub status: String,
    pub provider_id: Option<String>,
    pub model: Option<String>,
    pub error: Option<BackendError>,
    pub attempts: Vec<RouteAttemptLog>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CircuitSnapshot {
    pub provider_id: String,
    pub state: String,
    pub failures: u32,
    pub opened_at: Option<String>,
    pub last_error: Option<BackendError>,
}

fn now() -> Result<String> {
    Ok(OffsetDateTime::now_utc().format(&Rfc3339)?)
}

pub fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS provider_route_runs (
            request_id TEXT PRIMARY KEY,
            task TEXT NOT NULL,
            mode TEXT NOT NULL,
            status TEXT NOT NULL,
            provider_id INTEGER,
            model TEXT,
            error_code TEXT,
            error_message TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS provider_route_attempts (
            request_id TEXT NOT NULL REFERENCES provider_route_runs(request_id) ON DELETE CASCADE,
            attempt INTEGER NOT NULL,
            provider_id INTEGER NOT NULL,
            model TEXT NOT NULL,
            upstream_request_id TEXT UNIQUE,
            status TEXT NOT NULL,
            latency_ms INTEGER,
            error_code TEXT,
            error_message TEXT,
            created_at TEXT NOT NULL,
            PRIMARY KEY(request_id, attempt)
        );
        CREATE TABLE IF NOT EXISTS provider_circuits (
            provider_id INTEGER PRIMARY KEY,
            state TEXT NOT NULL DEFAULT 'closed',
            failures INTEGER NOT NULL DEFAULT 0,
            opened_at TEXT,
            error_code TEXT,
            error_message TEXT
        );
        -- 73#12：列表查询 ORDER BY created_at DESC LIMIT 100 此前无索引——
        -- 行数随每次模型请求单调增长，十万行级全表扫+排序 100-500ms 主线程
        CREATE INDEX IF NOT EXISTS provider_route_runs_created
            ON provider_route_runs(created_at DESC);",
    )?;
    // 99#5：失败计数时间窗——无 last_failure_at 时跨天偶发失败也能凑满
    // 开闸（周一/周四/次周二各 1 次、期间无成功即熔断 60s+）
    super::super::store::ensure_column(
        conn,
        "provider_circuits",
        "last_failure_at",
        "last_failure_at TEXT",
    )?;
    let legacy = conn
        .query_row(
            "SELECT [notnull] FROM pragma_table_info('provider_route_attempts') WHERE name = 'upstream_request_id'",
            [],
            |row| row.get::<_, bool>(0),
        )
        .optional()?
        .unwrap_or(false);
    if legacy {
        // 75#1：四步重建原先各自 autocommit——RENAME 后崩溃会让谓词（旧列
        // notnull）翻转为 false，重建永不重跑，历史滞留 _legacy 表且从
        // 备份面（TABLES 白名单不含 _legacy）消失。整批包进 IMMEDIATE 事务
        conn.execute_batch(
            "BEGIN IMMEDIATE;
            ALTER TABLE provider_route_attempts RENAME TO provider_route_attempts_legacy;
            CREATE TABLE provider_route_attempts (
                request_id TEXT NOT NULL REFERENCES provider_route_runs(request_id) ON DELETE CASCADE,
                attempt INTEGER NOT NULL,
                provider_id INTEGER NOT NULL,
                model TEXT NOT NULL,
                upstream_request_id TEXT UNIQUE,
                status TEXT NOT NULL,
                latency_ms INTEGER,
                error_code TEXT,
                error_message TEXT,
                created_at TEXT NOT NULL,
                PRIMARY KEY(request_id, attempt)
            );
            INSERT INTO provider_route_attempts SELECT * FROM provider_route_attempts_legacy;
            DROP TABLE provider_route_attempts_legacy;
            COMMIT;",
        )?;
    }
    // 75#1：残留检测——1.1.2 及之前在旧窗口内崩溃的库会留下 _legacy 表
    // （新表可能已建或仍空）。新表为空则回吸收旧行，已填充则只清理残留
    let residual = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'provider_route_attempts_legacy'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .is_some();
    if residual {
        conn.execute_batch(
            "BEGIN IMMEDIATE;
            INSERT INTO provider_route_attempts
                SELECT * FROM provider_route_attempts_legacy
                WHERE NOT EXISTS (SELECT 1 FROM provider_route_attempts);
            DROP TABLE provider_route_attempts_legacy;
            COMMIT;",
        )?;
    }
    Ok(())
}

pub fn clear_all(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM provider_route_attempts", [])?;
    conn.execute("DELETE FROM provider_route_runs", [])?;
    conn.execute("DELETE FROM provider_circuits", [])?;
    conn.execute(
        "DELETE FROM provider_meta WHERE key = ?1",
        params![SETTINGS_KEY],
    )?;
    Ok(())
}

fn profile_id(value: &str) -> Result<i64> {
    let id = value.strip_prefix('p').unwrap_or(value);
    id.parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| BackendError::new("invalid_provider_id", "供应商档案标识无效"))
}

fn valid_model(model: &str) -> bool {
    !model.trim().is_empty() && model.len() <= 200
}

pub fn settings(state: &ProviderState) -> Result<RoutingSettings> {
    settings_conn(&state.store()?.conn)
}

/// 141#5：读逻辑单一来源——供 settings() 与 upsert/delete 的写事务内复查
/// （Transaction Deref 到 Connection）共用
pub(crate) fn settings_conn(conn: &rusqlite::Connection) -> Result<RoutingSettings> {
    let saved = conn
        .query_row(
            "SELECT value FROM provider_meta WHERE key = ?1",
            params![SETTINGS_KEY],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    match saved {
        Some(value) => Ok(serde_json::from_str(&value)?),
        None => Ok(RoutingSettings::default()),
    }
}

fn references_profile(settings: &RoutingSettings, id: &str) -> bool {
    settings
        .aggregate_provider_ids
        .iter()
        .any(|item| item == id)
        || settings.aggregate_default.as_deref() == Some(id)
        || settings.failover.iter().any(|item| item == id)
        || settings
            .routes
            .values()
            .any(|route| route.provider_id.as_deref() == Some(id))
}

/// 141#5：upsert/delete 在写事务内复查路由引用——原先事务外预检有毫秒级
/// TOCTOU 窗口（并发 save_settings 可恰在预检通过后加入引用，31#35
/// community 同型）；调用点须在事务首写语句之后（已持写锁）再复查
pub(crate) fn provider_in_use_conn(conn: &rusqlite::Connection, id: &str) -> Result<bool> {
    Ok(references_profile(&settings_conn(conn)?, id))
}

pub fn provider_in_use(state: &ProviderState, id: &str) -> Result<bool> {
    Ok(references_profile(&settings(state)?, id))
}

pub fn save_settings<R: Runtime>(
    app: &AppHandle<R>,
    state: &ProviderState,
    mut settings: RoutingSettings,
) -> Result<RoutingSettings> {
    if !["direct", "routing", "aggregate"].contains(&settings.mode.as_str()) {
        return Err(BackendError::new("invalid_routing_mode", "路由模式无效"));
    }
    if settings.routes.len() > TASKS.len()
        || settings
            .routes
            .keys()
            .any(|task| !TASKS.contains(&task.as_str()))
    {
        return Err(BackendError::new(
            "invalid_route_task",
            "任务路由包含未知任务",
        ));
    }
    let profiles = list(state)?;
    let enabled = profiles
        .iter()
        .filter(|profile| profile.enabled)
        .map(|profile| profile.id.clone())
        .collect::<BTreeSet<_>>();
    for route in settings.routes.values_mut() {
        if route.provider_id.as_deref() == Some("default") {
            route.provider_id = None;
        }
        route.model = route
            .model
            .take()
            .map(|model| model.trim().to_string())
            .filter(|model| !model.is_empty());
        if let Some(id) = &route.provider_id {
            let profile = profiles
                .iter()
                .find(|profile| &profile.id == id && profile.enabled)
                .ok_or_else(|| {
                    BackendError::new(
                        "invalid_route_provider",
                        "任务路由引用了不存在或已停用的供应商",
                    )
                })?;
            if let Some(model) = &route.model {
                if !valid_model(model) || !profile.models.contains(model) {
                    return Err(BackendError::new(
                        "invalid_route_model",
                        "任务模型不在所选供应商的模型列表中",
                    ));
                }
            }
        } else if route.model.is_some() {
            return Err(BackendError::new(
                "route_model_without_provider",
                "跟随当前供应商时不能固定其他模型",
            ));
        }
    }
    let aggregate = settings
        .aggregate_provider_ids
        .iter()
        .map(|id| (id.clone(), profile_id(id)))
        .collect::<Vec<_>>();
    if aggregate.iter().any(|(_, result)| result.is_err()) {
        return Err(BackendError::new(
            "invalid_provider_id",
            "聚合供应商标识无效",
        ));
    }
    let ids = settings
        .aggregate_provider_ids
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    if ids.len() != settings.aggregate_provider_ids.len()
        || settings
            .aggregate_provider_ids
            .iter()
            .any(|id| !enabled.contains(id))
    {
        return Err(BackendError::new(
            "invalid_aggregate_provider",
            "聚合包含重复、不存在或已停用的供应商",
        ));
    }
    if settings.mode == "aggregate" {
        let Some(default) = &settings.aggregate_default else {
            return Err(BackendError::new(
                "aggregate_default_required",
                "聚合模式需要默认供应商",
            ));
        };
        if !ids.contains(default) {
            return Err(BackendError::new(
                "invalid_aggregate_default",
                "聚合默认供应商必须属于聚合列表",
            ));
        }
    }
    if settings
        .aggregate_default
        .as_deref()
        .is_some_and(|id| !ids.contains(id))
    {
        return Err(BackendError::new(
            "invalid_aggregate_default",
            "聚合默认供应商必须属于聚合列表",
        ));
    }
    if !(1..=10).contains(&settings.circuit.failures)
        || !(10..=600).contains(&settings.circuit.cooldown)
        || !(5..=300).contains(&settings.circuit.timeout)
        || settings.circuit.retries > 3
    {
        return Err(BackendError::new(
            "invalid_circuit_settings",
            "熔断阈值、冷却、超时或重试次数超出允许范围",
        ));
    }
    if settings.failover.len() > 16 {
        return Err(BackendError::new(
            "route_limit_exceeded",
            "故障转移队列最多支持 16 个供应商",
        ));
    }
    settings
        .failover
        .iter()
        .map(|id| profile_id(id))
        .collect::<Result<Vec<_>>>()?;
    let failover = settings.failover.iter().cloned().collect::<BTreeSet<_>>();
    if failover.len() != settings.failover.len()
        || settings.failover.iter().any(|id| !enabled.contains(id))
    {
        return Err(BackendError::new(
            "invalid_failover_provider",
            "故障转移队列包含重复、不存在或已停用的供应商",
        ));
    }
    let store = state.store()?;
    let tx = store.conn.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO provider_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![SETTINGS_KEY, serde_json::to_string(&settings)?],
    )?;
    let event = Store::event(
        &tx,
        "provider.routing_saved",
        json!({"mode": settings.mode}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok(settings)
}

fn assignment<'a>(settings: &'a RoutingSettings, task: &str) -> Option<&'a RouteAssignment> {
    settings.routes.get(task)
}

fn select(
    state: &ProviderState,
    task: &str,
    preferred_provider: Option<&str>,
    requested_model: Option<&str>,
    pinned: bool,
) -> Result<(ProviderProfile, String, String)> {
    if !TASKS.contains(&task) && !INTERNAL_DIRECT_TASKS.contains(&task) {
        return Err(BackendError::new("invalid_route_task", "任务类型不受支持"));
    }
    let settings = if INTERNAL_DIRECT_TASKS.contains(&task) {
        RoutingSettings::default()
    } else {
        settings(state)?
    };
    let route = assignment(&settings, task).filter(|route| {
        !pinned || route.provider_id.is_none() || route.provider_id.as_deref() == preferred_provider
    });
    let profiles = list(state)?;
    let enabled = |id: &str| {
        profiles
            .iter()
            .find(|profile| profile.id == id && profile.enabled)
            .cloned()
    };
    let fallback = || -> Result<ProviderProfile> {
        if let Some(id) = preferred_provider {
            return enabled(id)
                .ok_or_else(|| BackendError::new("provider_disabled", "首选供应商不存在或已停用"));
        }
        let active = active(state)?.ok_or_else(|| {
            BackendError::new("provider_not_configured", "请先配置并选择模型供应商")
        })?;
        enabled(&active)
            .ok_or_else(|| BackendError::new("provider_disabled", "当前供应商不存在或已停用"))
    };
    let (profile, model) = match settings.mode.as_str() {
        "direct" => {
            let profile = fallback()?;
            let model = requested_model
                .unwrap_or(&profile.default_model)
                .to_string();
            (profile, model)
        }
        "routing" => {
            let profile = if pinned {
                fallback()?
            } else if let Some(id) = route.and_then(|route| route.provider_id.as_deref()) {
                enabled(id).ok_or_else(|| {
                    BackendError::new("invalid_route_provider", "任务路由供应商不存在或已停用")
                })?
            } else {
                fallback()?
            };
            let model = requested_model
                .map(str::to_string)
                .or_else(|| route.and_then(|route| route.model.clone()))
                .unwrap_or_else(|| profile.default_model.clone());
            (profile, model)
        }
        "aggregate" => {
            let route_model = requested_model
                .map(str::to_string)
                .or_else(|| route.and_then(|route| route.model.clone()));
            let candidates = settings
                .aggregate_provider_ids
                .iter()
                .filter_map(|id| enabled(id))
                .collect::<Vec<_>>();
            let preferred = if pinned { preferred_provider } else { None };
            let profile = if let Some(model) = &route_model {
                candidates
                    .iter()
                    .find(|profile| {
                        preferred.is_some_and(|id| id == profile.id)
                            && profile.models.contains(model)
                    })
                    .or_else(|| {
                        candidates
                            .iter()
                            .find(|profile| !pinned && profile.models.contains(model))
                    })
                    .cloned()
            } else {
                preferred.and_then(|id| candidates.iter().find(|profile| profile.id == id).cloned())
            };
            let profile = match profile {
                Some(profile) => profile,
                None if route_model.is_some() => {
                    return Err(BackendError::new(
                        "aggregate_model_unavailable",
                        "所选模型不在已启用的聚合供应商中",
                    ));
                }
                None => {
                    let default = settings.aggregate_default.as_deref().ok_or_else(|| {
                        BackendError::new("aggregate_default_required", "请配置聚合默认供应商")
                    })?;
                    enabled(default).ok_or_else(|| {
                        BackendError::new("provider_disabled", "聚合默认供应商不存在或已停用")
                    })?
                }
            };
            let model = route_model.unwrap_or_else(|| profile.default_model.clone());
            (profile, model)
        }
        _ => return Err(BackendError::new("invalid_routing_mode", "路由模式无效")),
    };
    if !valid_model(&model) || !profile.models.contains(&model) {
        return Err(BackendError::new(
            "route_model_unavailable",
            "所选模型不在实际上游供应商的模型列表中",
        ));
    }
    Ok((profile, model, settings.mode))
}

pub fn provider_for_task(state: &ProviderState, task: &str) -> Result<String> {
    Ok(select(state, task, None, None, false)?.0.id)
}

type RouteCancelMap = Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>;

struct RouteGuard {
    cancels: RouteCancelMap,
    request_id: String,
}

impl Drop for RouteGuard {
    fn drop(&mut self) {
        // 90#11：锁中毒恢复继续用（73#16 语义）——静默跳过会泄漏取消句柄
        let mut cancels = self
            .cancels
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cancels.remove(&self.request_id);
    }
}

fn register_route(state: &ProviderState, request_id: &str) -> Result<RouteGuard> {
    let mut cancels = state
        .route_cancels
        .lock()
        .map_err(|_| BackendError::new("store_unavailable", "路由任务状态不可用"))?;
    if cancels.contains_key(request_id) {
        return Err(BackendError::new("request_active", "该路由请求正在执行"));
    }
    cancels.insert(request_id.into(), Arc::new(AtomicBool::new(false)));
    Ok(RouteGuard {
        cancels: Arc::clone(&state.route_cancels),
        request_id: request_id.into(),
    })
}

fn route_cancelled(state: &ProviderState, request_id: &str) -> bool {
    state
        .route_cancels
        .lock()
        .ok()
        .and_then(|cancels| cancels.get(request_id).cloned())
        .is_some_and(|flag| flag.load(Ordering::Acquire))
}

fn failure_request(
    request_id: &str,
    provider_id: &str,
    model: &str,
    status: &str,
    error: BackendError,
) -> Result<ProviderRequest> {
    let timestamp = now()?;
    Ok(ProviderRequest {
        request_id: request_id.into(),
        provider_id: provider_id.into(),
        model: model.into(),
        status: status.into(),
        output: String::new(),
        reasoning: String::new(),
        tool_calls: vec![],
        usage: None,
        finish_reason: None,
        error: Some(error),
        attempts: 0,
        latency_ms: None,
        created_at: timestamp.clone(),
        updated_at: timestamp,
    })
}

fn can_failover(error: &BackendError) -> bool {
    matches!(
        error.code.as_str(),
        "provider_unavailable"
            | "rate_limited"
            | "provider_timeout"
            | "endpoint_unreachable"
            | "incomplete_stream"
    )
}

fn circuit_row(
    conn: &Connection,
    provider_id: i64,
) -> Result<(
    String,
    u32,
    Option<String>,
    Option<BackendError>,
    Option<String>,
)> {
    Ok(conn
        .query_row(
            "SELECT state, failures, opened_at, error_code, error_message, last_failure_at FROM provider_circuits WHERE provider_id = ?1",
            params![provider_id],
            |row| {
                let code: Option<String> = row.get(3)?;
                let message: Option<String> = row.get(4)?;
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)? as u32,
                    row.get::<_, Option<String>>(2)?,
                    code.map(|code| BackendError::new(&code, message.as_deref().unwrap_or("上游请求失败"))),
                    row.get(5)?,
                ))
            },
        )
        .optional()
        .map(|row| row.unwrap_or_else(|| ("closed".into(), 0, None, None, None)))?)
}

fn circuit_permit(
    conn: &Connection,
    provider_id: i64,
    cooldown: u64,
) -> Result<Option<BackendError>> {
    let (state, _, opened_at, _, _) = circuit_row(conn, provider_id)?;
    match state.as_str() {
        "closed" => Ok(None),
        "half_open" => {
            // 102#2：探测发起后无人收尾（工作线程丢失/panic 不经过
            // record_circuit）的悬挂逃逸——opened_at 仍是熔断打开时间，
            // 超过再一个完整冷却期即视为探测过期：原子翻回 open 后经
            // open 分支重新判定放行替代探测（并发 CAS 恰一个成功，
            // 单探测语义不变；原先该分支不看时间，应用不重启就永远
            // 停在 circuit_probing）
            let opened = opened_at
                .as_deref()
                .map(|value| OffsetDateTime::parse(value, &Rfc3339))
                .transpose()
                .map_err(|_| BackendError::new("invalid_circuit_state", "熔断时间格式无效"))?
                .ok_or_else(|| {
                    BackendError::new("invalid_circuit_state", "熔断状态缺少打开时间")
                })?;
            if OffsetDateTime::now_utc() < opened + time::Duration::seconds(cooldown as i64 * 2) {
                return Ok(Some(BackendError::new(
                    "circuit_probing",
                    "上游正在进行半开探测，未发起并行请求",
                )));
            }
            // 153#3：翻回 open 时刷新 opened_at——原先保留熔断打开的旧时间，
            // open 分支随即又翻回 half_open 放行探测，此后每个顺序到达的
            // 请求都完整走链拿到探测许可（悬挂探测被替换为无界并行探测）；
            // 刷新后按新冷却期整周期重启：冷却期内 circuit_open，期满恰一个
            // 请求翻 half_open——单探测语义恢复
            let changed = conn.execute(
                "UPDATE provider_circuits SET state = 'open', opened_at = ?2 WHERE provider_id = ?1 AND state = 'half_open'",
                params![provider_id, now()?],
            )?;
            if changed == 1 {
                return circuit_permit(conn, provider_id, cooldown);
            }
            Ok(Some(BackendError::new(
                "circuit_probing",
                "上游正在进行半开探测，未发起并行请求",
            )))
        }
        "open" => {
            let opened = opened_at
                .as_deref()
                .map(|value| OffsetDateTime::parse(value, &Rfc3339))
                .transpose()
                .map_err(|_| BackendError::new("invalid_circuit_state", "熔断时间格式无效"))?
                .ok_or_else(|| {
                    BackendError::new("invalid_circuit_state", "熔断状态缺少打开时间")
                })?;
            if OffsetDateTime::now_utc() < opened + time::Duration::seconds(cooldown as i64) {
                return Ok(Some(BackendError::new(
                    "circuit_open",
                    "上游处于熔断冷却期，未发起请求",
                )));
            }
            let changed = conn.execute(
                "UPDATE provider_circuits SET state = 'half_open' WHERE provider_id = ?1 AND state = 'open'",
                params![provider_id],
            )?;
            if changed == 1 {
                Ok(None)
            } else {
                Ok(Some(BackendError::new(
                    "circuit_probing",
                    "上游正在进行半开探测，未发起并行请求",
                )))
            }
        }
        _ => Err(BackendError::new("invalid_circuit_state", "未知的熔断状态")),
    }
}

fn record_circuit<R: Runtime>(
    app: &AppHandle<R>,
    state: &ProviderState,
    provider_id: &str,
    success: bool,
    error: Option<BackendError>,
    settings: &CircuitSettings,
) -> Result<()> {
    let id = profile_id(provider_id)?;
    let store = state.store()?;
    // 25#18：读-改-写放进同一 IMMEDIATE 事务——原实现在 autocommit 态读
    // circuit_row 再开事务写回，并发失败计数互相覆盖、熔断晚开
    let tx = rusqlite::Transaction::new_unchecked(
        &store.conn,
        rusqlite::TransactionBehavior::Immediate,
    )?;
    let (previous, failures, opened_at, old_error, last_failure_at) = circuit_row(&tx, id)?;
    let (old_previous, old_failures, old_opened_at) =
        (previous.clone(), failures, opened_at.clone());
    let eligible = error.as_ref().is_some_and(can_failover);
    let timestamp = now()?;
    // 99#5：失败计数时间窗（cooldown × 5）——无窗时跨天偶发失败也能凑满
    // 开闸（期间无成功请求即不清零），低频使用供应商的熔断语义失真
    let window_stale = last_failure_at
        .as_deref()
        .and_then(|value| OffsetDateTime::parse(value, &Rfc3339).ok())
        .is_some_and(|last| {
            OffsetDateTime::now_utc() - last > time::Duration::seconds(settings.cooldown as i64 * 5)
        });
    let mut next_failure_at = last_failure_at.clone();
    let (next, failures, opened_at) = if error
        .as_ref()
        .is_some_and(|error| error.code == "cancelled")
    {
        // 99#7：半开探测被取消回 open 时同步刷新 opened_at——保留旧值会使
        // 冷却判定（now < opened + cooldown）恒假，反复取消形成探测-取消
        // 振荡；其余取消保持原状态与打开时间
        if previous == "half_open" {
            ("open".into(), failures, Some(timestamp.clone()))
        } else {
            (previous, failures, opened_at)
        }
    } else if success {
        next_failure_at = None;
        ("closed".into(), 0, None)
    } else if previous == "half_open" {
        next_failure_at = Some(timestamp.clone());
        (
            "open".into(),
            failures.saturating_add(1),
            Some(timestamp.clone()),
        )
    } else if eligible {
        // 99#5：窗口外的历史失败清零后从头计 1
        let failures = if window_stale {
            1
        } else {
            failures.saturating_add(1)
        };
        next_failure_at = Some(timestamp.clone());
        if failures >= settings.failures {
            ("open".into(), failures, Some(timestamp.clone()))
        } else {
            ("closed".into(), failures, None)
        }
    } else {
        (previous, failures, opened_at)
    };
    // 99#11：状态/计数/打开时间均未变化且无错误载荷时不再 UPSERT+发事件
    // ——原先每次成功请求都写一行值相同的 circuits 并发 circuit_changed，
    // events 表随请求量线性增加噪音行（55#10 事件治理口径）
    // 102#3：错误码未变同样跳过（保留首次错误载荷）——原先只有成功路径
    // 消除噪音，取消风暴/持续不可转移 4xx 下每次尝试仍 UPSERT+发事件
    if next == old_previous
        && failures == old_failures
        && opened_at == old_opened_at
        && next_failure_at == last_failure_at
        && error.as_ref().map(|error| error.code.as_str())
            == old_error.as_ref().map(|error| error.code.as_str())
    {
        drop(tx);
        return Ok(());
    }
    tx.execute(
        "INSERT INTO provider_circuits (provider_id, state, failures, opened_at, error_code, error_message, last_failure_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT(provider_id) DO UPDATE SET state = excluded.state, failures = excluded.failures, opened_at = excluded.opened_at, error_code = excluded.error_code, error_message = excluded.error_message, last_failure_at = excluded.last_failure_at",
        params![id, next, failures, opened_at, error.as_ref().map(|error| &error.code), error.as_ref().map(|error| &error.message), next_failure_at],
    )?;
    let event = Store::event(
        &tx,
        "provider.circuit_changed",
        json!({"providerId": provider_id, "state": next, "failures": failures, "error": error}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok(())
}

fn save_attempt<R: Runtime>(
    app: &AppHandle<R>,
    state: &ProviderState,
    request_id: &str,
    attempt: u32,
    profile: &ProviderProfile,
    model: &str,
    upstream_request_id: Option<&str>,
    status: &str,
    latency_ms: Option<i64>,
    error: Option<BackendError>,
) -> Result<()> {
    let store = state.store()?;
    let tx = store.conn.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO provider_route_attempts (request_id, attempt, provider_id, model, upstream_request_id, status, latency_ms, error_code, error_message, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) ON CONFLICT(request_id, attempt) DO UPDATE SET upstream_request_id = excluded.upstream_request_id, status = excluded.status, latency_ms = excluded.latency_ms, error_code = excluded.error_code, error_message = excluded.error_message",
        params![request_id, attempt, profile_id(&profile.id)?, model, upstream_request_id, status, latency_ms, error.as_ref().map(|error| &error.code), error.as_ref().map(|error| &error.message), now()?],
    )?;
    let event = Store::event(
        &tx,
        "provider.route_attempt",
        json!({"requestId": request_id, "attempt": attempt, "providerId": profile.id, "model": model, "upstreamRequestId": upstream_request_id, "status": status, "latencyMs": latency_ms, "error": error}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok(())
}

pub(crate) fn finish<R: Runtime>(
    app: &AppHandle<R>,
    state: &ProviderState,
    request_id: &str,
    result: &ProviderRequest,
) -> Result<ProviderRequest> {
    let store = state.store()?;
    let provider_id = if result.provider_id.is_empty() {
        None
    } else {
        Some(profile_id(&result.provider_id)?)
    };
    let tx = store.write_transaction()?;
    let current: Option<String> = tx
        .query_row(
            "SELECT status FROM provider_route_runs WHERE request_id = ?1",
            params![request_id],
            |row| row.get(0),
        )
        .optional()?;
    #[cfg(test)]
    finish_read_gate();
    if !matches!(current.as_deref(), Some("running") | Some("cancelling")) {
        drop(tx);
        drop(store);
        return latest_chat(state, request_id);
    }
    // 174#1：取消优先于迟到结果；输出与用量仍留在原 provider_requests 中。
    let cancelled = current.as_deref() == Some("cancelling");
    let status = if cancelled {
        "cancelled"
    } else {
        result.status.as_str()
    };
    let cancelled_error = BackendError::new("cancelled", "路由请求已取消");
    let error = if cancelled {
        Some(&cancelled_error)
    } else {
        result.error.as_ref()
    };
    let changed = tx.execute(
        "UPDATE provider_route_runs SET status = ?1, provider_id = ?2, model = ?3, error_code = ?4, error_message = ?5, updated_at = ?6 WHERE request_id = ?7 AND status IN ('running', 'cancelling')",
        params![status, provider_id, result.model, error.map(|error| &error.code), error.map(|error| &error.message), now()?, request_id],
    )?;
    if changed == 0 {
        drop(tx);
        drop(store);
        return latest_chat(state, request_id);
    }
    let attempts: i64 = tx.query_row(
        "SELECT COUNT(*) FROM provider_route_attempts WHERE request_id = ?1 AND upstream_request_id IS NOT NULL",
        params![request_id],
        |row| row.get(0),
    )?;
    let event = Store::event(
        &tx,
        match status {
            "done" => "provider.route_completed",
            "cancelled" => "provider.route_cancelled",
            _ => "provider.route_failed",
        },
        json!({"requestId": request_id, "providerId": result.provider_id, "model": result.model, "status": status, "attempts": attempts, "error": error}),
    )?;
    tx.commit()?;
    emit(app, &event);
    drop(store);
    latest_chat(state, request_id)
}

// pub(crate)：与同族的 finish 一致，供回归测试直接驱动收尾路径
pub(crate) fn finish_error<R: Runtime>(
    app: &AppHandle<R>,
    state: &ProviderState,
    request_id: &str,
    error: &BackendError,
) -> Result<()> {
    let store = state.store()?;
    let tx = store.write_transaction()?;
    // P-019：只翻仍处 running/cancelling 的行——原先无条件 UPDATE，迟到
    // 的失败会把已落终态（done/cancelled）的路由行覆写为 failed 并重复
    // 发事件；守卫同时让本函数可重复调用（收尾兜底幂等）
    // P-092：取消优先于迟到失败——路由行已置 cancelling 时终态固定为
    // cancelled（对齐 finish() 的 174#1 实现与架构文档 §11 的取消优先
    // 规则），不得被预流阶段的失败覆写为 failed
    let current: Option<String> = tx
        .query_row(
            "SELECT status FROM provider_route_runs WHERE request_id = ?1",
            params![request_id],
            |row| row.get(0),
        )
        .optional()?;
    #[cfg(test)]
    finish_read_gate();
    let cancelled = current.as_deref() == Some("cancelling");
    let cancelled_error = BackendError::new("cancelled", "路由请求已取消");
    let (status, payload) = if cancelled {
        ("cancelled", &cancelled_error)
    } else {
        ("failed", error)
    };
    let changed = tx.execute(
        "UPDATE provider_route_runs SET status = ?1, error_code = ?2, error_message = ?3, updated_at = ?4 WHERE request_id = ?5 AND status IN ('running', 'cancelling')",
        params![status, payload.code, payload.message, now()?, request_id],
    )?;
    if changed == 0 {
        return Ok(());
    }
    let event = Store::event(
        &tx,
        if cancelled {
            "provider.route_cancelled"
        } else {
            "provider.route_failed"
        },
        json!({"requestId": request_id, "error": payload}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok(())
}

pub fn latest_chat(state: &ProviderState, request_id: &str) -> Result<ProviderRequest> {
    let store = state.store()?;
    let (status, provider_id, model, code, message, created_at, updated_at): (
        String,
        Option<i64>,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
        String,
    ) = store
        .conn
        .query_row(
            "SELECT status, provider_id, model, error_code, error_message, created_at, updated_at FROM provider_route_runs WHERE request_id = ?1",
            params![request_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?)),
        )
        .optional()?
        .ok_or_else(|| BackendError::new("not_found", "路由请求不存在"))?;
    let error =
        code.map(|code| BackendError::new(&code, message.as_deref().unwrap_or("路由请求失败")));
    let upstream = store
        .conn
        .query_row(
            "SELECT upstream_request_id FROM provider_route_attempts WHERE request_id = ?1 AND upstream_request_id IS NOT NULL ORDER BY attempt DESC LIMIT 1",
            params![request_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    if let Some(upstream) = upstream {
        let mut result = super::chat(state, &upstream)?;
        result.request_id = request_id.into();
        if status == "cancelling" || status == "cancelled" {
            result.status = "cancelled".into();
            result.error = Some(BackendError::new("cancelled", "路由请求已取消"));
        }
        return Ok(result);
    }
    let attempts = store.conn.query_row(
        "SELECT COUNT(*) FROM provider_route_attempts WHERE request_id = ?1 AND upstream_request_id IS NOT NULL",
        params![request_id],
        |row| row.get::<_, i64>(0),
    )?;
    Ok(ProviderRequest {
        request_id: request_id.into(),
        provider_id: provider_id.map(|id| format!("p{id}")).unwrap_or_default(),
        model: model.unwrap_or_default(),
        status,
        output: String::new(),
        reasoning: String::new(),
        tool_calls: vec![],
        usage: None,
        finish_reason: None,
        error,
        attempts: attempts.max(0) as u8,
        latency_ms: None,
        created_at,
        updated_at,
    })
}

/// 路由请求最近一次真实上游请求标识（熔断跳过行 upstream_request_id 为空，不计）
fn latest_upstream(state: &ProviderState, request_id: &str) -> Result<Option<String>> {
    let store = state.store()?;
    let upstream = store
        .conn
        .query_row(
            "SELECT upstream_request_id FROM provider_route_attempts WHERE request_id = ?1 AND upstream_request_id IS NOT NULL ORDER BY attempt DESC LIMIT 1",
            params![request_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    Ok(upstream)
}

/// 上游是否已有完整可用的模型结果。
///
/// 174#1 的终态掩蔽只作用于路由视图：取消落在模型收尾阶段时 route run
/// 终态是 cancelled（finish() 记「取消优先于迟到结果」），而上游
/// provider_requests 行已是 done、输出与用量完整——复用判定必须看上游行，
/// 否则恢复会重跑并重复计费。
/// 返回 None 表示该 request_id 没有路由上游行（直连路径）。
pub fn upstream_completed(state: &ProviderState, request_id: &str) -> Result<Option<bool>> {
    let Some(upstream) = latest_upstream(state, request_id)? else {
        return Ok(None);
    };
    let store = state.store()?;
    let status: Option<String> = store
        .conn
        .query_row(
            "SELECT status FROM provider_requests WHERE request_id = ?1",
            params![upstream],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    Ok(status.map(|status| status == "done"))
}

/// 同 id 续读用的结果视图。
///
/// 路由终态为取消类时 latest_chat 的掩蔽会把上游已完成的结果一并盖成
/// cancelled——续读方（域层恢复）要的是「上游是否完成」，上游确为 done 时
/// 返回上游结果（输出与用量完整），否则维持路由视图。
fn reusable_chat(state: &ProviderState, request_id: &str) -> Result<ProviderRequest> {
    let masked = latest_chat(state, request_id)?;
    if masked.status == "done" {
        return Ok(masked);
    }
    let Some(upstream) = latest_upstream(state, request_id)? else {
        return Ok(masked);
    };
    let Ok(mut result) = super::chat(state, &upstream) else {
        return Ok(masked);
    };
    if result.status != "done" {
        return Ok(masked);
    }
    result.request_id = request_id.into();
    Ok(result)
}

pub fn stream_chat<R: Runtime>(
    app: &AppHandle<R>,
    state: &ProviderState,
    request_id: &str,
    task: &str,
    preferred_provider: Option<&str>,
    messages: &[ChatMessage],
    max_tokens: u32,
    model: Option<&str>,
    tools: Option<&[super::tools::ToolDefinition]>,
    pinned: bool,
) -> Result<ProviderRequest> {
    let (profile, model, mode) = select(state, task, preferred_provider, model, pinned)?;
    let settings = settings(state)?;
    if mode == "routing" && request_id.len() > 60 {
        return Err(BackendError::new(
            "invalid_request_id",
            "路由请求标识不能超过 60 字节",
        ));
    }
    let store = state.store()?;
    let existing = store
        .conn
        .query_row(
            // 125#3：筛掉熔断跳过行（upstream_request_id IS NULL 的
            // circuit_open 行）——全候选熔断后同 id 重试不应命中缓存失败，
            // 熔断冷却后换回同 id 的重试仍可路由
            "SELECT provider_id, model FROM provider_route_attempts WHERE request_id = ?1 AND attempt = 1 AND upstream_request_id IS NOT NULL",
            params![request_id],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    if let Some((provider_id, existing_model)) = existing {
        let route_task: String = store.conn.query_row(
            "SELECT task FROM provider_route_runs WHERE request_id = ?1",
            params![request_id],
            |row| row.get(0),
        )?;
        if route_task != task || provider_id != profile_id(&profile.id)? || existing_model != model
        {
            return Err(BackendError::new(
                "request_conflict",
                "请求标识已用于其他任务、供应商或模型，不会覆盖原请求",
            ));
        }
        // 同 id 续读——域层恢复据此复用已完成的上游结果（P-016）
        return reusable_chat(state, request_id);
    }
    super::usage::ensure_budget(state, None)?;
    let _guard = register_route(state, request_id)?;
    let cancel = state
        .route_cancels
        .lock()
        .map_err(|_| BackendError::new("store_unavailable", "路由任务状态不可用"))?
        .get(request_id)
        .cloned()
        .ok_or_else(|| BackendError::new("request_active", "路由状态已改变"))?;
    let timestamp = now()?;
    let tx = store.conn.unchecked_transaction()?;
    // 31#38：INSERT route_runs 与首次 save_attempt 之间存在窗口——其间失败后
    // 同 id 重试时 attempts 无 attempt=1 行，预检放行而 INSERT 撞主键报未分类
    // constraint 错误。OR IGNORE 后按既有行校验一致性并走幂等续读
    let changed = tx.execute(
        "INSERT OR IGNORE INTO provider_route_runs (request_id, task, mode, status, provider_id, model, created_at, updated_at) VALUES (?1, ?2, ?3, 'running', ?4, ?5, ?6, ?6)",
        params![request_id, task, mode, profile_id(&profile.id)?, model, timestamp],
    )?;
    if changed == 0 {
        let (existing_task, existing_provider, existing_model, existing_status): (
            String,
            Option<i64>,
            String,
            String,
        ) = tx.query_row(
            "SELECT task, provider_id, model, status FROM provider_route_runs WHERE request_id = ?1",
            params![request_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                ))
            },
        )?;
        // provider_id 为 NULL：finish() 对全候选熔断失败置空（130#2 场景特征），
        // 视为同档案兼容——任务与模型两键仍严格校验
        let expected_provider = profile_id(&profile.id)?;
        if existing_task != task
            || existing_provider.is_some_and(|id| id != expected_provider)
            || existing_model != model
        {
            return Err(BackendError::new(
                "request_conflict",
                "请求标识已用于其他任务、供应商或模型，不会覆盖原请求",
            ));
        }
        // 130#2：既有 run 行是终态 failed 且 attempt=1 从未发起过真实上游
        // （125#3 场景：全候选熔断只落 circuit_open 跳过行）——该缓存失败不
        // 是幂等结果，同 id 重试删行重建使路由真正发起；真实发起过上游的
        // 终态失败仍走 latest_chat 幂等续读
        let first_attempt_had_upstream: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM provider_route_attempts WHERE request_id = ?1 AND attempt = 1 AND upstream_request_id IS NOT NULL)",
            params![request_id],
            |row| row.get(0),
        )?;
        if existing_status != "failed" || first_attempt_had_upstream {
            // 同 id 续读——域层恢复据此复用已完成的上游结果（P-016）
            return reusable_chat(state, request_id);
        }
        tx.execute(
            "DELETE FROM provider_route_runs WHERE request_id = ?1",
            params![request_id],
        )?;
        // DELETE 后重插必命中（同事务内无并发写者）；行数不读、失败仍上抛
        tx.execute(
            "INSERT INTO provider_route_runs (request_id, task, mode, status, provider_id, model, created_at, updated_at) VALUES (?1, ?2, ?3, 'running', ?4, ?5, ?6, ?6)",
            params![request_id, task, mode, profile_id(&profile.id)?, model, timestamp],
        )?;
    }
    let event = Store::event(
        &tx,
        "provider.route_started",
        json!({"requestId": request_id, "task": task, "providerId": profile.id, "model": model}),
    )?;
    tx.commit()?;
    emit(app, &event);
    // P-019：路由尝试落库、熔断记账或收尾失败时，route run 行会停留
    // running——行永久悬挂（同 id 重试被幂等短路、故障转移日志页永远
    // 「运行中」）。候选循环整体收进闭包，任一失败出口先落终态再返回
    let outcome = (|| -> Result<ProviderRequest> {
        let mut candidates = vec![(profile.clone(), model.clone())];
        if mode == "routing" {
            let profiles = list(state)?;
            for id in &settings.failover {
                if id != &profile.id {
                    if let Some(profile) = profiles
                        .iter()
                        .find(|profile| &profile.id == id && profile.enabled)
                    {
                        let model = if profile.models.contains(&model) {
                            model.clone()
                        } else {
                            profile.default_model.clone()
                        };
                        candidates.push((profile.clone(), model));
                    }
                }
            }
        }
        let mut last_result = None;
        for (index, (candidate, model)) in candidates.into_iter().enumerate() {
            let attempt = index as u32 + 1;
            if route_cancelled(state, request_id) {
                let mut result = match last_result {
                    Some(result) => result,
                    None => failure_request(
                        request_id,
                        &candidate.id,
                        &model,
                        "cancelled",
                        BackendError::new("cancelled", "路由请求已取消"),
                    )?,
                };
                result.status = "cancelled".into();
                result.error = Some(BackendError::new("cancelled", "路由请求已取消"));
                result.request_id = request_id.into();
                return finish(app, state, request_id, &result);
            }
            if mode == "routing" {
                if let Some(error) = circuit_permit(
                    &store.conn,
                    profile_id(&candidate.id)?,
                    settings.circuit.cooldown,
                )? {
                    let status = error.code.clone();
                    save_attempt(
                        app,
                        state,
                        request_id,
                        attempt,
                        &candidate,
                        &model,
                        None,
                        &status,
                        None,
                        Some(error),
                    )?;
                    continue;
                }
            }
            let upstream = if index == 0 {
                request_id.to_string()
            } else {
                format!("{request_id}-f{index}")
            };
            save_attempt(
                app,
                state,
                request_id,
                attempt,
                &candidate,
                &model,
                Some(&upstream),
                "running",
                None,
                None,
            )?;
            let result = super::stream_chat_with_policy(
                app,
                state,
                &upstream,
                &candidate.id,
                messages,
                max_tokens,
                Some(&model),
                tools,
                super::openai::StreamPolicy {
                    max_attempts: settings.circuit.retries + 1,
                    request_timeout: Duration::from_secs(settings.circuit.timeout),
                    chunk_timeout: Duration::from_secs(settings.circuit.timeout),
                },
                Some(Arc::clone(&cancel)),
            );
            match result {
                Err(error) => {
                    save_attempt(
                        app,
                        state,
                        request_id,
                        attempt,
                        &candidate,
                        &model,
                        Some(&upstream),
                        "failed",
                        None,
                        Some(error.clone()),
                    )?;
                    // 34#13：本地错误（预算超限/provider_disabled 等）也要回写熔断
                    // 状态——原先只有 Ok 分支调 record_circuit，半开探测被本地
                    // Err 打断后 half_open 无人翻转，该供应商卡死到重启。
                    // 99#3：熔断计数按模式收窄到 routing（circuit_permit 只在
                    // routing 检查）——direct/aggregate 模式下持续 5xx 原先照常
                    // 累计开闸，切到 routing 后「从没配过路由却熔断」；计数与
                    // 消费对称后语义一致（aggregate 为单选无替补，属既有口径）
                    if mode == "routing" {
                        record_circuit(
                            app,
                            state,
                            &candidate.id,
                            false,
                            Some(error.clone()),
                            &settings.circuit,
                        )?;
                    }
                    finish_error(app, state, request_id, &error)?;
                    return Err(error);
                }
                Ok(mut result) => {
                    save_attempt(
                        app,
                        state,
                        request_id,
                        attempt,
                        &candidate,
                        &model,
                        Some(&upstream),
                        &result.status,
                        result.latency_ms,
                        result.error.clone(),
                    )?;
                    // 99#3：同上，计数收窄到 routing 模式
                    if mode == "routing" {
                        record_circuit(
                            app,
                            state,
                            &candidate.id,
                            result.status == "done",
                            result.error.clone(),
                            &settings.circuit,
                        )?;
                    }
                    let retry = mode == "routing"
                        && result.status == "failed"
                        && result.output.is_empty()
                        && result.reasoning.is_empty()
                        && result.tool_calls.is_empty()
                        && result.error.as_ref().is_some_and(can_failover);
                    result.request_id = request_id.into();
                    if result.status == "done" || result.status == "cancelled" || !retry {
                        return finish(app, state, request_id, &result);
                    }
                    // 继续尝试下一个候选（跨上游故障转移，无需等待）；同上游的
                    // 逐次重试在协议层循环内完成，已带指数退避（10#2）
                    last_result = Some(result);
                }
            }
        }
        let result = match last_result {
            Some(result) => result,
            None => failure_request(
                request_id,
                "",
                &model,
                "failed",
                BackendError::new(
                    "all_providers_unavailable",
                    "路由队列中的所有上游均处于熔断状态，未发起新的上游请求",
                ),
            )?,
        };
        finish(app, state, request_id, &result)
    })();
    match outcome {
        Ok(result) => Ok(result),
        Err(error) => {
            // 终态收尾：仅当 route run 仍处 running/cancelling 时翻转
            let _ = finish_error(app, state, request_id, &error);
            Err(error)
        }
    }
}

pub fn cancel(state: &ProviderState, request_id: &str) -> Result<bool> {
    cancel_inner::<tauri::Wry>(None, state, request_id)
}

pub fn cancel_with_app<R: Runtime>(
    app: &AppHandle<R>,
    state: &ProviderState,
    request_id: &str,
) -> Result<bool> {
    cancel_inner(Some(app), state, request_id)
}

fn cancel_inner<R: Runtime>(
    app: Option<&AppHandle<R>>,
    state: &ProviderState,
    request_id: &str,
) -> Result<bool> {
    let flag = state
        .route_cancels
        .lock()
        .map_err(|_| BackendError::new("store_unavailable", "路由任务状态不可用"))?
        .get(request_id)
        .cloned();
    let Some(flag) = flag else {
        return Ok(false);
    };
    flag.store(true, Ordering::Release);
    let store = state.store()?;
    let status = store
        .conn
        .query_row(
            "SELECT status FROM provider_route_runs WHERE request_id = ?1",
            params![request_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    if status.as_deref() != Some("running") {
        return Err(BackendError::new(
            "no_active_request",
            "该路由请求没有正在执行的任务",
        ));
    }
    let tx = store.conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE provider_route_runs SET status = 'cancelling', updated_at = ?1 WHERE request_id = ?2 AND status = 'running'",
        params![now()?, request_id],
    )?;
    let event = Store::event(
        &tx,
        "provider.route_cancel_requested",
        json!({"requestId": request_id}),
    )?;
    tx.commit()?;
    if let Some(app) = app {
        emit(app, &event);
    }
    let upstream = store
        .conn
        .query_row(
            "SELECT upstream_request_id FROM provider_route_attempts WHERE request_id = ?1 AND upstream_request_id IS NOT NULL ORDER BY attempt DESC LIMIT 1",
            params![request_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    if let Some(upstream) = upstream {
        if let Err(error) = super::cancel_direct_chat(state, &upstream) {
            if error.code != "no_active_request" {
                return Err(error);
            }
        }
    }
    Ok(true)
}

pub fn stop(state: &ProviderState) -> Result<()> {
    let flags = state
        .route_cancels
        .lock()
        .map_err(|_| BackendError::new("store_unavailable", "路由任务状态不可用"))?
        .values()
        .cloned()
        .collect::<Vec<_>>();
    for flag in flags {
        flag.store(true, Ordering::Release);
    }
    super::stop_direct_chats(state)?;
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if state
            .route_cancels
            .lock()
            .map(|cancels| cancels.is_empty())
            .unwrap_or(false)
        {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err(BackendError::new(
        "request_active",
        "路由请求尚未停止，请稍后重试",
    ))
}

pub fn circuits(state: &ProviderState) -> Result<Vec<CircuitSnapshot>> {
    let store = state.store()?;
    let mut statement = store.conn.prepare("SELECT provider_id, state, failures, opened_at, error_code, error_message FROM provider_circuits ORDER BY provider_id")?;
    let rows = statement.query_map([], |row| {
        let code: Option<String> = row.get(4)?;
        let message: Option<String> = row.get(5)?;
        Ok(CircuitSnapshot {
            provider_id: format!("p{}", row.get::<_, i64>(0)?),
            state: row.get(1)?,
            failures: row.get::<_, i64>(2)? as u32,
            opened_at: row.get(3)?,
            last_error: code
                .map(|code| BackendError::new(&code, message.as_deref().unwrap_or("上游请求失败"))),
        })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

fn attempt_logs(conn: &Connection, request_id: &str) -> Result<Vec<RouteAttemptLog>> {
    let mut statement = conn.prepare("SELECT attempt, provider_id, model, upstream_request_id, status, latency_ms, error_code, error_message FROM provider_route_attempts WHERE request_id = ?1 ORDER BY attempt")?;
    let rows = statement.query_map(params![request_id], |row| {
        let code: Option<String> = row.get(6)?;
        let message: Option<String> = row.get(7)?;
        Ok(RouteAttemptLog {
            attempt: row.get::<_, i64>(0)? as u32,
            provider_id: format!("p{}", row.get::<_, i64>(1)?),
            model: row.get(2)?,
            upstream_request_id: row.get(3)?,
            status: row.get(4)?,
            latency_ms: row.get(5)?,
            error: code
                .map(|code| BackendError::new(&code, message.as_deref().unwrap_or("上游请求失败"))),
        })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

pub fn logs(state: &ProviderState) -> Result<Vec<RouteLog>> {
    let store = state.store()?;
    let mut statement = store.conn.prepare("SELECT request_id, task, mode, status, provider_id, model, error_code, error_message, created_at, updated_at FROM provider_route_runs ORDER BY created_at DESC, rowid DESC LIMIT 100")?;
    let rows = statement.query_map([], |row| {
        let code: Option<String> = row.get(6)?;
        let message: Option<String> = row.get(7)?;
        Ok(RouteLog {
            request_id: row.get(0)?,
            task: row.get(1)?,
            mode: row.get(2)?,
            status: row.get(3)?,
            provider_id: row.get::<_, Option<i64>>(4)?.map(|id| format!("p{id}")),
            model: row.get(5)?,
            error: code
                .map(|code| BackendError::new(&code, message.as_deref().unwrap_or("路由请求失败"))),
            attempts: vec![],
            created_at: row.get(8)?,
            updated_at: row.get(9)?,
        })
    })?;
    let mut logs = rows.collect::<std::result::Result<Vec<_>, _>>()?;
    for log in &mut logs {
        log.attempts = attempt_logs(&store.conn, &log.request_id)?;
    }
    Ok(logs)
}

pub fn recover<R: Runtime>(app: &AppHandle<R>, state: &ProviderState) -> Result<()> {
    let store = state.store()?;
    store.conn.execute(
        "UPDATE provider_circuits SET state = 'open' WHERE state = 'half_open'",
        [],
    )?;
    let mut statement = store
        .conn
        .prepare("SELECT request_id, status FROM provider_route_runs WHERE status IN ('running', 'cancelling')")?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    for (id, run_status) in rows {
        let current = super::get_chat(state, &id).ok();
        let latency = current.as_ref().and_then(|request| request.latency_ms);
        let (status, error) = if run_status == "cancelling" {
            // 用户已请求取消：重启后按已取消收尾，与多数域语义一致（07#5）
            (
                "cancelled".into(),
                Some(BackendError::new(
                    "cancelled",
                    "取消请求已保存，重启后按已取消收尾",
                )),
            )
        } else {
            match current {
                Some(request) if request.status != "running" => (request.status, request.error),
                _ => (
                    "interrupted".into(),
                    Some(BackendError::new(
                        "request_interrupted",
                        "应用重启后未自动重试路由请求",
                    )),
                ),
            }
        };
        let tx = store.conn.unchecked_transaction()?;
        let changed = tx.execute("UPDATE provider_route_runs SET status = ?1, error_code = ?2, error_message = ?3, updated_at = ?4 WHERE request_id = ?5 AND status IN ('running', 'cancelling')", params![status, error.as_ref().map(|error| &error.code), error.as_ref().map(|error| &error.message), now()?, id])?;
        if changed == 0 {
            continue;
        }
        tx.execute("UPDATE provider_route_attempts SET status = ?1, latency_ms = ?2, error_code = ?3, error_message = ?4 WHERE request_id = ?5 AND status = 'running'", params![status, latency, error.as_ref().map(|error| &error.code), error.as_ref().map(|error| &error.message), id])?;
        let event = Store::event(
            &tx,
            match status.as_str() {
                "interrupted" => "provider.route_interrupted",
                "cancelled" => "provider.route_cancelled",
                _ => "provider.route_recovered",
            },
            json!({"requestId": id, "status": status}),
        )?;
        tx.commit()?;
        emit(app, &event);
    }
    Ok(())
}

pub fn export(state: &ProviderState) -> Result<Value> {
    Ok(serde_json::to_value(settings(state)?)?)
}
