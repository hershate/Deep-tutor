pub mod commands;
pub(crate) mod tools;

#[cfg(test)]
mod tests;

use super::commands::emit;
use super::error::{BackendError, Result};
use super::learning::{self, LearningState};
use super::providers::tools::{ToolCall, ToolCallFunction, ToolCallRequest};
use super::providers::{self, ChatMessage, ProviderState};
use super::store::Store;
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Runtime};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

/// 工具结果进入模型上下文前的截断上限（字节）。
/// 完整结果仍持久化在 agent_messages；不截断时两次满额长文抓取即可超出常见 128K 上下文。
const MODEL_TOOL_CONTENT_LIMIT: usize = 16 * 1024;

/// 按字节截断并在字符边界对齐；122#1：截断产物保持合法 JSON——
/// 原先把中文说明追加在 JSON 串尾部，落库后前端 JSON.parse 恒失败，
/// 「运行过程」面板对超长工具结果永久显示「等待模型完成」；改结构化
/// 包装（status 保留原语义，preview 为截断前缀，notice 承载 101#3 的
/// 如实提示），前端解析成功并可按 notice 降级展示。
/// 101#3：提示如实——超限结果不再全量入库（工具调用记录只留头部预览），
/// 「完整结果已保存在会话记录中」对 >64KB 结果不成立
fn truncate_for_model(outcome: &Value) -> Result<String> {
    let content = serde_json::to_string(outcome)?;
    if content.len() <= MODEL_TOOL_CONTENT_LIMIT {
        return Ok(content);
    }
    let status = outcome
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("done");
    let notice = format!(
        "工具输出已截断至 {MODEL_TOOL_CONTENT_LIMIT} 字节；超长结果的完整原文不会保留，如需其余内容请缩小读取范围后重试"
    );
    let mut cut = MODEL_TOOL_CONTENT_LIMIT;
    loop {
        while !content.is_char_boundary(cut) {
            cut -= 1;
        }
        let wrapped = serde_json::to_string(&json!({
            "status": status,
            "truncated": true,
            "notice": notice,
            "preview": &content[..cut],
        }))?;
        // preview 按字符串转义可膨胀（引号/反斜杠翻倍、控制字符 \u 化），
        // 包装整体超预算时收缩前缀重试（×0.9 收敛，极端转义密集也只需
        // 数轮；下限保护不无限收缩）
        if wrapped.len() <= MODEL_TOOL_CONTENT_LIMIT + 1024 || cut < 1024 {
            return Ok(wrapped);
        }
        cut = cut * 9 / 10;
    }
}

/// 历史/重放路径的字符串截断（消息可能是已包装的截断产物，也可能未超限）：
/// 未超限原样返回；超限串本身可能已非合法 JSON（旧版落库行），包装成
/// 同款结构化产物供模型与前端消费
fn truncate_replay_for_model(content: &str) -> String {
    if content.len() <= MODEL_TOOL_CONTENT_LIMIT {
        return content.to_string();
    }
    let mut cut = MODEL_TOOL_CONTENT_LIMIT;
    while !content.is_char_boundary(cut) {
        cut -= 1;
    }
    // 130#10：旧版「前缀+中文说明」行无法还原原始状态——status 标 unknown
    // 而非硬编码 done（原始调用若 failed，包装声明 done 是语义失真；新行由
    // truncate_for_model 保留真实 status）
    format!(
        "{{\"status\":\"unknown\",\"truncated\":true,\"notice\":\"工具输出已截断至 {MODEL_TOOL_CONTENT_LIMIT} 字节\",\"preview\":{}}}",
        serde_json::to_string(&content[..cut]).expect("字符串序列化不会失败")
    )
}

const AGENT_SYSTEM: &str = "你是知舟 Deep Tutor 的 Agent。你必须依据真实工具结果回答，不得声称未执行的读取、写入、检索或提升已经完成。只在需要时调用工具；严格使用工具给定的结构化参数。工作区修改先保存为 scratch，正式提升必须等待用户批准。记忆只通过工具按需保存、召回和删除，不要自动注入。无法执行的能力必须明确报告，不得编造链接、引用、成本或学习效果。作为方舟老师，优先引导学习者思考；笔记与资料只在实际读取后引用，共育状态只读，不代替用户执行养成或消费操作。";

pub struct AgentState {
    pub(crate) database_path: PathBuf,
    pub(crate) providers: ProviderState,
    pub(crate) learning: LearningState,
    pub(crate) active: Arc<Mutex<HashMap<i64, Arc<AtomicBool>>>>,
    #[cfg(test)]
    defer: Arc<AtomicBool>,
}

impl AgentState {
    pub fn new(path: &Path, providers: &ProviderState, learning: &LearningState) -> Self {
        Self {
            database_path: path.to_path_buf(),
            providers: providers.shared(),
            learning: learning.shared(),
            active: Arc::new(Mutex::new(HashMap::new())),
            #[cfg(test)]
            defer: Arc::new(AtomicBool::new(false)),
        }
    }

    #[cfg(test)]
    pub fn for_tests() -> Result<Self> {
        let learning = LearningState::for_tests()?;
        let providers = learning.provider_state();
        let path = learning.database_path().to_path_buf();
        Ok(Self {
            database_path: path,
            providers,
            learning,
            active: Arc::new(Mutex::new(HashMap::new())),
            defer: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn shared(&self) -> Self {
        Self {
            database_path: self.database_path.clone(),
            providers: self.providers.shared(),
            learning: self.learning.shared(),
            active: Arc::clone(&self.active),
            #[cfg(test)]
            defer: Arc::clone(&self.defer),
        }
    }

    pub fn store(&self) -> Result<Store> {
        Store::new(self.database_path.clone())
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMessage {
    pub id: i64,
    pub role: String,
    pub content: String,
    pub reasoning: String,
    pub tool_calls: Vec<ToolCall>,
    pub tool_call_id: Option<String>,
    pub name: Option<String>,
    pub step_index: u32,
    pub partial: bool,
    pub created_at: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRun {
    pub id: i64,
    pub status: String,
    pub steps: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub current_request_id: Option<String>,
    pub error: Option<BackendError>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentArtifact {
    pub id: i64,
    pub path: String,
    pub plan_id: String,
    pub stage_id: String,
    pub unit_index: usize,
    pub status: String,
    pub content: Value,
    pub created_at: String,
    pub expires_at: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentApproval {
    pub id: i64,
    pub kind: String,
    pub payload: Value,
    pub status: String,
    pub created_at: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSession {
    pub id: i64,
    pub title: String,
    pub plan_id: Option<String>,
    pub provider_id: String,
    pub budget_tokens: u64,
    pub output_tokens_used: u64,
    pub status: String,
    pub messages: Vec<AgentMessage>,
    pub runs: Vec<AgentRun>,
    pub artifacts: Vec<AgentArtifact>,
    pub approvals: Vec<AgentApproval>,
    pub memory: Vec<(String, String)>,
    pub updated_at: String,
}

fn now() -> Result<String> {
    Ok(OffsetDateTime::now_utc().format(&Rfc3339)?)
}

pub(crate) fn numeric_id(value: &str) -> Result<i64> {
    let value = value.strip_prefix("agent-").unwrap_or(value);
    let id = value
        .parse::<i64>()
        .map_err(|_| BackendError::new("invalid_agent_id", "Agent 会话标识无效"))?;
    if id <= 0 {
        return Err(BackendError::new("invalid_agent_id", "Agent 会话标识无效"));
    }
    Ok(id)
}

pub fn migrate(conn: &rusqlite::Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS agent_sessions (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            title TEXT NOT NULL,
            plan_id TEXT NOT NULL,
            provider_id TEXT NOT NULL,
            budget_tokens INTEGER NOT NULL DEFAULT 16000,
            status TEXT NOT NULL DEFAULT 'active',
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS agent_runs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id INTEGER NOT NULL REFERENCES agent_sessions(id) ON DELETE CASCADE,
            status TEXT NOT NULL,
            steps INTEGER NOT NULL DEFAULT 0,
            attempt INTEGER NOT NULL DEFAULT 1,
            current_request_id TEXT,
            input_tokens INTEGER NOT NULL DEFAULT 0,
            output_tokens INTEGER NOT NULL DEFAULT 0,
            error_code TEXT,
            error_message TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS agent_messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id INTEGER NOT NULL REFERENCES agent_sessions(id) ON DELETE CASCADE,
            run_id INTEGER NOT NULL REFERENCES agent_runs(id) ON DELETE CASCADE,
            step_index INTEGER NOT NULL,
            role TEXT NOT NULL,
            content TEXT NOT NULL,
            reasoning TEXT NOT NULL DEFAULT '',
            tool_calls_json TEXT,
            tool_call_id TEXT,
            name TEXT,
            partial INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS agent_tool_calls (
            id TEXT PRIMARY KEY,
            run_id INTEGER NOT NULL REFERENCES agent_runs(id) ON DELETE CASCADE,
            step_index INTEGER NOT NULL,
            name TEXT NOT NULL,
            arguments_json TEXT NOT NULL,
            status TEXT NOT NULL,
            result_json TEXT,
            error_code TEXT,
            error_message TEXT,
            started_at TEXT NOT NULL,
            finished_at TEXT
        );
        CREATE TABLE IF NOT EXISTS agent_artifacts (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id INTEGER NOT NULL REFERENCES agent_sessions(id) ON DELETE CASCADE,
            path TEXT NOT NULL,
            plan_id TEXT NOT NULL,
            stage_id TEXT NOT NULL,
            unit_index INTEGER NOT NULL,
            content_json TEXT NOT NULL,
            sha256 TEXT NOT NULL,
            status TEXT NOT NULL,
            created_at TEXT NOT NULL,
            expires_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS agent_approvals (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id INTEGER NOT NULL REFERENCES agent_sessions(id) ON DELETE CASCADE,
            kind TEXT NOT NULL,
            payload_json TEXT NOT NULL,
            status TEXT NOT NULL,
            created_at TEXT NOT NULL,
            resolved_at TEXT
        );
        CREATE TABLE IF NOT EXISTS agent_memory (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        -- 27#4：getAgentSession 按 session_id 过滤 messages/runs/artifacts/
        -- approvals 四表，每个 agent.* 事件触发一次，仅 PK 时为全表扫
        -- 53#11：run 详情按 run_id 过滤消息（agent 每步一次）同补前缀索引
        -- 86#9：工具调用按 run_id 过滤同补（恢复/取消路径，与消息表对称）
        CREATE INDEX IF NOT EXISTS agent_messages_session ON agent_messages(session_id);
        CREATE INDEX IF NOT EXISTS agent_messages_run ON agent_messages(run_id);
        CREATE INDEX IF NOT EXISTS agent_tool_calls_run ON agent_tool_calls(run_id);
        CREATE INDEX IF NOT EXISTS agent_runs_session ON agent_runs(session_id);
        CREATE INDEX IF NOT EXISTS agent_artifacts_session ON agent_artifacts(session_id);
        CREATE INDEX IF NOT EXISTS agent_approvals_session ON agent_approvals(session_id);",
    )?;
    Ok(())
}

pub fn clear_all(conn: &rusqlite::Connection) -> Result<()> {
    for table in [
        "agent_messages",
        "agent_tool_calls",
        "agent_runs",
        "agent_artifacts",
        "agent_approvals",
        "agent_memory",
        "agent_sessions",
    ] {
        conn.execute(&format!("DELETE FROM {table}"), [])?;
    }
    Ok(())
}

pub fn new_session<R: Runtime>(
    app: &AppHandle<R>,
    state: &AgentState,
    title: Option<String>,
    plan_id: Option<String>,
    budget_tokens: Option<u64>,
) -> Result<AgentSession> {
    let title = title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or("新学习会话");
    if title.len() > 160 {
        return Err(BackendError::new(
            "invalid_session_title",
            "会话标题不能超过 160 字节",
        ));
    }
    let budget = budget_tokens.unwrap_or(16_000);
    if !(1024..=65_536).contains(&budget) {
        return Err(BackendError::new(
            "invalid_token_budget",
            "会话 Token 预算必须位于 1024 到 65536",
        ));
    }
    let plan_id = match plan_id {
        Some(id) => {
            let plan = learning::get(&state.learning, &id)?;
            if plan.adopted_project_id.is_none() {
                return Err(BackendError::new(
                    "workspace_unavailable",
                    "绑定工作区的方案必须已采用",
                ));
            }
            Some(id)
        }
        None => None,
    };
    let stored_plan_id = plan_id.clone().unwrap_or_default();
    let provider_id = providers::routing::provider_for_task(&state.providers, "agent")?;
    let store = state.store()?;
    let timestamp = now()?;
    // 31#42：IMMEDIATE——与 25#18 注释宣称一致，DEFERRED 下配额计数仍处读快照
    let tx = store.write_transaction()?;
    // 25#18：配额计数与插入同事务，关闭 check-then-insert 并发窗口
    store.ensure_quota_in_tx(&tx, "sessions", 1)?;
    tx.execute("INSERT INTO agent_sessions (title, plan_id, provider_id, budget_tokens, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)", params![title, stored_plan_id, provider_id, budget as i64, timestamp])?;
    let id = tx.last_insert_rowid();
    let event = Store::event(
        &tx,
        "agent.session_created",
        json!({"sessionId": id, "planId": plan_id, "providerId": provider_id, "budgetTokens": budget}),
    )?;
    tx.commit()?;
    emit(app, &event);
    get(state, &id.to_string())
}

pub fn get(state: &AgentState, id: &str) -> Result<AgentSession> {
    let id = numeric_id(id)?;
    let store = state.store()?;
    let (title, plan_id, provider_id, budget_tokens, status, updated_at) = store.conn.query_row("SELECT title, plan_id, provider_id, budget_tokens, status, updated_at FROM agent_sessions WHERE id = ?1", params![id], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, i64>(3)?.max(0) as u64, row.get::<_, String>(4)?, row.get::<_, String>(5)?))).optional()?.ok_or_else(|| BackendError::new("not_found", "Agent 会话不存在"))?;
    let plan_id = (!plan_id.is_empty()).then_some(plan_id);
    let mut statement = store.conn.prepare("SELECT id, role, content, reasoning, tool_calls_json, tool_call_id, name, step_index, partial, created_at FROM agent_messages WHERE session_id = ?1 ORDER BY id DESC LIMIT 100")?;
    let rows = statement.query_map(params![id], |row| {
        let calls: Option<String> = row.get(4)?;
        Ok(AgentMessage {
            id: row.get(0)?,
            role: row.get(1)?,
            content: row.get(2)?,
            reasoning: row.get(3)?,
            tool_calls: calls
                .map(|value| serde_json::from_str(&value))
                .transpose()
                .unwrap_or_default()
                .unwrap_or_default(),
            tool_call_id: row.get(5)?,
            name: row.get(6)?,
            // 137#4：DB 值窄化取饱和语义——外部改库超界值不再截断回绕
            step_index: row.get::<_, i64>(7)?.clamp(0, u32::MAX as i64) as u32,
            partial: row.get(8)?,
            created_at: row.get(9)?,
        })
    })?;
    let mut messages = rows.collect::<std::result::Result<Vec<_>, _>>()?;
    messages.reverse();
    let mut statement = store.conn.prepare("SELECT id, status, steps, input_tokens, output_tokens, current_request_id, error_code, error_message, created_at, updated_at FROM agent_runs WHERE session_id = ?1 ORDER BY id DESC LIMIT 10")?;
    let runs = statement
        .query_map(params![id], |row| {
            let code: Option<String> = row.get(6)?;
            let message: Option<String> = row.get(7)?;
            Ok(AgentRun {
                id: row.get(0)?,
                status: row.get(1)?,
                steps: row.get::<_, i64>(2)?.clamp(0, u32::MAX as i64) as u32,
                input_tokens: row.get::<_, i64>(3)?.max(0) as u64,
                output_tokens: row.get::<_, i64>(4)?.max(0) as u64,
                current_request_id: row.get(5)?,
                error: code.map(|code| {
                    BackendError::new(&code, message.as_deref().unwrap_or("Agent 运行失败"))
                }),
                created_at: row.get(8)?,
                updated_at: row.get(9)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut statement = store.conn.prepare("SELECT id, path, plan_id, stage_id, unit_index, status, content_json, created_at, expires_at FROM agent_artifacts WHERE session_id = ?1 ORDER BY id DESC")?;
    let artifacts = statement
        .query_map(params![id], |row| {
            let content: String = row.get(6)?;
            Ok(AgentArtifact {
                id: row.get(0)?,
                path: row.get(1)?,
                plan_id: row.get(2)?,
                stage_id: row.get(3)?,
                unit_index: row.get::<_, i64>(4)? as usize,
                status: row.get(5)?,
                // 75#3：坏 content_json 降级为 null——原先直穿使整个会话
                // 视图失败；content 为 null 时产物详情按空处理，行本身保留
                content: serde_json::from_str(&content).unwrap_or(serde_json::Value::Null),
                created_at: row.get(7)?,
                expires_at: row.get(8)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut statement = store.conn.prepare("SELECT id, kind, payload_json, status, created_at FROM agent_approvals WHERE session_id = ?1 AND status = 'pending' ORDER BY id")?;
    let approvals = statement
        .query_map(params![id], |row| {
            let payload: String = row.get(2)?;
            Ok(AgentApproval {
                id: row.get(0)?,
                kind: row.get(1)?,
                payload: serde_json::from_str(&payload).unwrap_or(Value::Null),
                status: row.get(3)?,
                created_at: row.get(4)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut statement = store
        .conn
        .prepare("SELECT key, value FROM agent_memory ORDER BY key LIMIT 100")?;
    let memory = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(AgentSession {
        id,
        title,
        plan_id,
        provider_id,
        budget_tokens,
        output_tokens_used: session_output_tokens(state, id)?,
        status,
        messages,
        runs,
        artifacts,
        approvals,
        memory,
        updated_at,
    })
}

pub fn list(state: &AgentState) -> Result<Vec<AgentSession>> {
    let store = state.store()?;
    let mut statement = store
        .conn
        .prepare("SELECT id FROM agent_sessions ORDER BY updated_at DESC LIMIT 50")?;
    let ids = statement
        .query_map([], |row| row.get::<_, i64>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ids.into_iter()
        .map(|id| get(state, &id.to_string()))
        .collect()
}

fn save_message<R: Runtime>(
    app: &AppHandle<R>,
    state: &AgentState,
    session_id: i64,
    run_id: i64,
    step: u32,
    role: &str,
    content: String,
    reasoning: String,
    calls: &[ToolCall],
    tool_call_id: Option<String>,
    name: Option<String>,
    partial: bool,
) -> Result<()> {
    let store = state.store()?;
    let tx = store.conn.unchecked_transaction()?;
    tx.execute("INSERT INTO agent_messages (session_id, run_id, step_index, role, content, reasoning, tool_calls_json, tool_call_id, name, partial, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)", params![session_id, run_id, step, role, content, reasoning, serde_json::to_string(calls)?, tool_call_id, name, partial, now()?])?;
    let id = tx.last_insert_rowid();
    let event = Store::event(
        &tx,
        "agent.message_saved",
        json!({"sessionId": session_id, "runId": run_id, "messageId": id, "role": role, "partial": partial}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok(())
}

fn launch<R: Runtime>(
    app: AppHandle<R>,
    state: &AgentState,
    run_id: i64,
    session_id: i64,
) -> Result<()> {
    #[cfg(test)]
    if state.defer.load(Ordering::Acquire) {
        return Ok(());
    }
    let worker_app = app.clone();
    let worker_state = state.shared();
    let worker_active = Arc::clone(&state.active);
    let result = super::security::thread_builder()
        .name(format!("agent-run-{run_id}"))
        .spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_loop(&worker_app, &worker_state, run_id, session_id)
            }));
            match outcome {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    let _ = finish_run(
                        &worker_app,
                        &worker_state,
                        run_id,
                        if error.code == "cancelled" {
                            "cancelled"
                        } else {
                            "failed"
                        },
                        Some(error),
                    );
                }
                Err(_) => {
                    let _ = finish_run(
                        &worker_app,
                        &worker_state,
                        run_id,
                        "failed",
                        Some(BackendError::new(
                            "task_panicked",
                            "Agent 运行异常终止，请从已保存事件恢复",
                        )),
                    );
                }
            }
            let mut active = worker_active
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            active.remove(&run_id);
        });
    if result.is_err() {
        let mut active = state
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        active.remove(&run_id);
        let _ = finish_run(
            &app,
            state,
            run_id,
            "failed",
            Some(BackendError::new(
                "task_start_failed",
                "Agent 任务未能启动，可恢复运行",
            )),
        );
        return Err(BackendError::new(
            "task_start_failed",
            "无法启动 Agent 任务",
        ));
    }
    Ok(())
}

fn contains_secret(content: &str) -> bool {
    fn prefixed(content: &str, prefix: &str, minimum: usize) -> bool {
        content.match_indices(prefix).any(|(index, _)| {
            let boundary = index == 0
                || !content[..index]
                    .chars()
                    .last()
                    .is_some_and(|character| character.is_ascii_alphanumeric());
            let suffix = &content[index + prefix.len()..];
            boundary
                && suffix.chars().take(minimum).all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '_' | '-')
                })
                && suffix.chars().take(minimum).count() == minimum
        })
    }
    if prefixed(content, "sk-", 16) || prefixed(content, "pk-", 16) || prefixed(content, "AIza", 20)
    {
        return true;
    }
    let lower = content.to_lowercase();
    for label in [
        "api key", "apikey", "api_key", "api-key", "token", "secret", "密钥", "令牌",
    ] {
        for (index, _) in lower.match_indices(label) {
            let after = lower[index + label.len()..].trim_start();
            let Some(after) = after
                .strip_prefix(':')
                .or_else(|| after.strip_prefix('='))
                .or_else(|| after.strip_prefix('：'))
            else {
                continue;
            };
            let value = after
                .trim_start()
                .split(|character: char| {
                    character.is_whitespace() || matches!(character, '，' | '。' | '；' | ',' | ';')
                })
                .next()
                .unwrap_or("");
            if value.chars().count() >= 8 {
                return true;
            }
        }
    }
    false
}

pub fn send<R: Runtime>(
    app: &AppHandle<R>,
    state: &AgentState,
    session_id: &str,
    content: String,
) -> Result<AgentRun> {
    let session_id = numeric_id(session_id)?;
    let content = content.trim().to_string();
    if contains_secret(&content) {
        return Err(BackendError::new(
            "secret_in_message",
            "检测到疑似密钥，请改用方舟智核的一次性表单，不要发送到对话",
        ));
    }
    if content.is_empty() || content.len() > 32_000 {
        return Err(BackendError::new(
            "invalid_agent_message",
            "消息不能为空且不能超过 32000 字节",
        ));
    }
    let session = get(state, &session_id.to_string())?;
    if session.output_tokens_used >= session.budget_tokens {
        return Err(BackendError::new(
            "budget_exceeded",
            "已达到本会话 Token 预算，未创建新的运行",
        ));
    }
    let mut store = state.store()?;
    let timestamp = now()?;
    let tx = store
        .conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let running: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_runs WHERE session_id = ?1 AND status IN ('running', 'cancelling'))",
        params![session_id],
        |row| row.get(0),
    )?;
    if running {
        return Err(BackendError::new(
            "run_active",
            "该 Agent 会话已有正在执行的任务",
        ));
    }
    tx.execute("INSERT INTO agent_runs (session_id, status, created_at, updated_at) VALUES (?1, 'running', ?2, ?2)", params![session_id, timestamp])?;
    let run_id = tx.last_insert_rowid();
    tx.execute("INSERT INTO agent_messages (session_id, run_id, step_index, role, content, created_at) VALUES (?1, ?2, 0, 'user', ?3, ?4)", params![session_id, run_id, content, timestamp])?;
    // 122#6：自动标题按 160 字节截断（与 new_session 的 160 字节校验同
    // 口径）——原先 take(60) 纯 CJK 约 180B，UPDATE 路径绕过自身约束
    let mut title = String::new();
    for character in content.chars() {
        if title.len() + character.len_utf8() > 160 {
            break;
        }
        title.push(character);
    }
    tx.execute("UPDATE agent_sessions SET title = CASE WHEN title = '新学习会话' THEN ?1 ELSE title END, updated_at = ?2 WHERE id = ?3", params![title, timestamp, session_id])?;
    let event = Store::event(
        &tx,
        "agent.run_started",
        json!({"sessionId": session_id, "runId": run_id}),
    )?;
    // 141#1：active 登记收窄为锁内瞬时插入（learning::start 的 register
    // 模式）——原先 active.lock() 覆盖整个 IMMEDIATE 事务，BEGIN 在
    // busy_timeout 上等待长写事务（备份导入/vacuum）期间锁不释放，
    // cancel 与 stop_all 在同一把锁上排队，取消入口在最需要取消的
    // 窗口被堵死；commit 失败补偿移除登记
    {
        let mut active = state
            .active
            .lock()
            .map_err(|_| BackendError::new("store_unavailable", "Agent 任务状态不可用"))?;
        active.insert(run_id, Arc::new(AtomicBool::new(false)));
    }
    if let Err(error) = tx.commit() {
        let mut active = state
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        active.remove(&run_id);
        return Err(error.into());
    }
    emit(app, &event);
    launch(app.clone(), state, run_id, session_id)?;
    get_run(state, run_id)
}

/// 会话已耗输出 token 的聚合（FK 主 + GLOB 兜底）；122#2 抽出常量供
/// resume 入口闸在事务内复用同一口径
const SESSION_OUTPUT_TOKENS_SQL: &str = "SELECT COALESCE(SUM(CASE WHEN json_extract(r.usage_json, '$.outputTokens') IS NOT NULL THEN CAST(json_extract(r.usage_json, '$.outputTokens') AS INTEGER) ELSE LENGTH(CAST(r.output AS BLOB)) / 2 END), 0) FROM provider_requests r WHERE r.agent_session_id = ?1 OR (r.agent_session_id IS NULL AND EXISTS (SELECT 1 FROM agent_runs ar WHERE ar.session_id = ?1 AND r.request_id GLOB 'agent-' || ar.id || '-*'))";

fn session_output_tokens(state: &AgentState, session_id: i64) -> Result<u64> {
    let store = state.store()?;
    Ok(store
        .conn
        .query_row(
            // 08#7：部分供应商不回传 usage 字段，原先这些请求对预算贡献 0，
            // 长会话的已耗被系统性低估；缺失时按输出长度保守估算（字节数/2），
            // 预算护栏不失真。25#17：原按字符数/2 计，中文 1 字符≈1+ token 被
            // 低估 2-4 倍、穿透预算护栏；改按字节数/2——ASCII 约为 2 倍高估、
            // 中文约 1.5 token/字，与"宁可高估"的注释口径一致
            SESSION_OUTPUT_TOKENS_SQL,
            params![session_id],
            |row| row.get::<_, i64>(0),
        )?
        .max(0) as u64)
}

fn get_run(state: &AgentState, id: i64) -> Result<AgentRun> {
    let store = state.store()?;
    store.conn.query_row("SELECT id, status, steps, input_tokens, output_tokens, current_request_id, error_code, error_message, created_at, updated_at FROM agent_runs WHERE id = ?1", params![id], |row| {
        let code: Option<String> = row.get(6)?;
        let message: Option<String> = row.get(7)?;
        Ok(AgentRun { id: row.get(0)?, status: row.get(1)?, steps: row.get::<_, i64>(2)?.clamp(0, u32::MAX as i64) as u32, input_tokens: row.get::<_, i64>(3)?.max(0) as u64, output_tokens: row.get::<_, i64>(4)?.max(0) as u64, current_request_id: row.get(5)?, error: code.map(|code| BackendError::new(&code, message.as_deref().unwrap_or("Agent 运行失败"))), created_at: row.get(8)?, updated_at: row.get(9)? })
    }).optional()?.ok_or_else(|| BackendError::new("not_found", "Agent 运行不存在"))
}

/// 工具调用标识的协议与存储约束：非空且不超过 128 字节。
/// 空 id 会让严格 OpenAI 系端点整体 400（tool 消息的 tool_call_id 必须
/// 与前置声明配对且非空），超长 id 超出 agent_tool_calls 主键的存储上界。
const MAX_TOOL_CALL_ID_BYTES: usize = 128;

/// 75#1 返工：模型返回的工具调用 id 可能为空（Responses 的 153#6 兜底
/// 登记路径取不到 call_id 时写入空串）或超长（供应商不校验长度）。
/// 协议要求 tool_call id 非空，两者任一不满足都不能进入协议序列。
pub(crate) fn valid_tool_call_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_TOOL_CALL_ID_BYTES
}

/// 75#1 返工：把不合法的工具调用 id 换成会话内唯一的合成 id。
/// 合成 id 形如 `dtcall_<run>_<step>_<index>`：与供应商 id 前缀不同；
/// 同一 (run, step, index) 恒定（续接重跑时同 id 命中已登记的
/// agent_tool_calls 行，不重复产生副作用）；跨 run/step/index 不撞号。
/// used 传入历史已占用的 id（会话消息里的声明与回复）——合成 id 不得与
/// 其中任何一个相同，同 id 会让 23#9 的 declared/answered 配对错位。
fn repair_tool_call_ids(
    calls: &[ToolCall],
    used: &mut HashSet<String>,
    run_id: i64,
    step: u32,
) -> Vec<ToolCall> {
    let mut repaired = calls.to_vec();
    // 先登记本次响应里的合法 id：合成 id 不得与同响应的真实 id 撞号
    for call in repaired.iter() {
        if valid_tool_call_id(&call.id) {
            used.insert(call.id.clone());
        }
    }
    for (index, call) in repaired.iter_mut().enumerate() {
        if valid_tool_call_id(&call.id) {
            continue;
        }
        let mut candidate = format!("dtcall_{run_id}_{step}_{index}");
        let mut counter = 0_u32;
        while !used.insert(candidate.clone()) {
            counter += 1;
            candidate = format!("dtcall_{run_id}_{step}_{index}_{counter}");
        }
        call.id = candidate;
    }
    repaired
}

fn history(session: &AgentSession) -> Result<Vec<ChatMessage>> {
    let mut messages = vec![
        ChatMessage {
            role: "system".into(),
            content: AGENT_SYSTEM.into(),
            ..Default::default()
        },
        ChatMessage {
            role: "user".into(),
            content: match &session.plan_id {
                Some(plan_id) => format!("当前工作区方案为 {plan_id}。只在需要时读取资料或编辑产物，不能凭空声称已修改。"),
                None => "当前是未绑定学习方案的通用问答。可直接回答学习问题；只有需要时才使用网络、记忆或历史工具，不得声称存在当前方案或已修改工作区。".into(),
            },
            ..Default::default()
        },
    ];
    // 23#9：修剪悬挂 tool_calls 与孤儿 tool 消息——取消/超限中断的运行可能
    // 留下"assistant.tool_calls 无完整对应 tool 回复"的历史（保存先于上限/
    // 取消判定），OpenAI 系端点对这类请求返回 400，resume 会每次必败；
    // 重放前裁剪为自洽序列（无回复的调用不声明、无声明对应的回复不发送）
    let declared: HashSet<&str> = session
        .messages
        .iter()
        .filter(|message| message.role == "assistant")
        .flat_map(|message| message.tool_calls.iter())
        .map(|call| call.id.as_str())
        // 75#1 返工：空 id / 超长 id 不参与配对——历史里若残留此类声明
        // （修复前入库的数据），配对判定会把它当成已回复而不修剪，
        // 重放序列就会带着非法 tool_call / tool_call_id 发给严格端点
        // （400）。剔除后与 23#9 的悬挂修剪同口径：不声明、不发送。
        .filter(|id| valid_tool_call_id(id))
        .collect();
    let answered: HashSet<&str> = session
        .messages
        .iter()
        .filter(|message| message.role == "tool")
        .filter_map(|message| message.tool_call_id.as_deref())
        .filter(|id| declared.contains(id))
        .collect();
    let mut replay: Vec<ChatMessage> = Vec::new();
    // 156#7：跨响应重复 tool_call id 的去重登记（122#7 只修了单响应内）——
    // 部分本地/小模型在后续步重用早前 id：run 失败历史里两个 assistant 声明
    // 同一 id、仅一条 tool 回复，重放序列非法使严格端点 400 且 resume 反复
    // 计费；保留首个声明、跳过重复声明，序列恢复自洽
    let mut declared_once: HashSet<String> = HashSet::new();
    for message in &session.messages {
        if message.role == "tool"
            && !message
                .tool_call_id
                .as_deref()
                .is_some_and(|id| answered.contains(id))
        {
            continue;
        }
        let calls = message
            .tool_calls
            .iter()
            .filter(|call| {
                answered.contains(call.id.as_str()) && declared_once.insert(call.id.clone())
            })
            .map(|call| ToolCallRequest {
                id: call.id.clone(),
                kind: "function".into(),
                function: ToolCallFunction {
                    name: call.name.clone(),
                    arguments: call.arguments.clone(),
                },
            })
            .collect::<Vec<_>>();
        // 重放历史时同样截断工具结果，保证 resume 不把全量输出重新注入上下文
        let content = if message.role == "tool" {
            truncate_replay_for_model(&message.content)
        } else {
            message.content.clone()
        };
        replay.push(ChatMessage {
            role: message.role.clone(),
            content,
            tool_calls: (!calls.is_empty()).then_some(calls),
            tool_call_id: message.tool_call_id.clone(),
            name: message.name.clone(),
        });
    }
    // 34#8：validate_messages 上限 64 条 / 256KB——重放窗口收敛到最近 62 条
    // （为 system+user 引导留余量）与 200KB 预算，长会话不再永久
    // invalid_messages / context_too_large
    trim_window(&mut replay);
    messages.append(&mut replay);
    Ok(messages)
}

/// 34#8：窗口裁剪——62 条计数窗（为 system+user 引导留余量）+ 200KB 字节
/// 预算 + 孤儿 tool 重裁（截断可能让声明它的 assistant 被裁掉，头部再裁
/// 一次保证发给端点的序列与 23#9 的自洽约束一致）
fn trim_window(replay: &mut Vec<ChatMessage>) {
    let start = replay.len().saturating_sub(62);
    replay.drain(..start);
    let message_bytes = |message: &ChatMessage| {
        message.content.len()
            + message.tool_calls.as_ref().map_or(0, |calls| {
                calls
                    .iter()
                    .map(|call| call.function.arguments.len())
                    .sum::<usize>()
            })
    };
    let mut used = 0_usize;
    let mut keep_from = replay.len();
    for (index, message) in replay.iter().enumerate().rev() {
        let bytes = message_bytes(message);
        if used + bytes > 200 * 1024 {
            break;
        }
        used += bytes;
        keep_from = index;
    }
    replay.drain(..keep_from);
    let mut declared_ids: HashSet<String> = HashSet::new();
    replay.retain(|message| {
        if let Some(id) = &message.tool_call_id {
            if !declared_ids.contains(id) {
                return false;
            }
        }
        if let Some(calls) = &message.tool_calls {
            for call in calls {
                declared_ids.insert(call.id.clone());
            }
        }
        true
    });
}

/// 97#1：run 内消息窗口重裁。run_loop 的 messages 向量随步骤增长（每步
/// +1 条 assistant + 至多 8 条 tool），34#8 的启动裁剪只保护第一步——
/// 贴上限的会话第二个模型请求即命中 invalid_messages / context_too_large，
/// run 失败后 resume 重放裁回 62 条、再推一步又失败，每次白付模型费。
/// 每次模型请求前重裁（头部 system+user 引导两条保护不动）
fn trim_run_messages(messages: &mut Vec<ChatMessage>) {
    if messages.len() <= 2 {
        return;
    }
    let mut tail = messages.split_off(2);
    trim_window(&mut tail);
    messages.append(&mut tail);
}

fn begin_step<R: Runtime>(
    app: &AppHandle<R>,
    state: &AgentState,
    run: &AgentRun,
) -> Result<(u32, String)> {
    let store = state.store()?;
    let completed: bool = store.conn.query_row("SELECT EXISTS(SELECT 1 FROM agent_messages WHERE run_id = ?1 AND step_index = ?2 AND role = 'assistant')", params![run.id, run.steps], |row| row.get(0))?;
    let step = if completed {
        run.steps + 1
    } else {
        run.steps.max(1)
    };
    if step > 25 {
        return Err(BackendError::new(
            "step_limit",
            "Agent 已达到 25 步工具循环上限",
        ));
    }
    let (current, status): (Option<String>, String) = store.conn.query_row(
        "SELECT current_request_id, status FROM agent_runs WHERE id = ?1",
        params![run.id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if status != "running" {
        return Err(BackendError::new("cancelled", "Agent 运行已取消"));
    }
    let previous_attempt = store
        .conn
        .query_row(
            "SELECT attempt FROM agent_runs WHERE id = ?1",
            params![run.id],
            |row| row.get::<_, i64>(0),
        )?
        .clamp(0, u32::MAX as i64) as u32;
    let retry = !completed && current.is_some();
    let reusable = retry && providers::completed_chat(&state.providers, current.as_deref())?;
    let attempt = if retry && !reusable {
        // 137#3：对齐 learning 域 25#6 防线——裸 +1 在 release 下回绕
        previous_attempt
            .checked_add(1)
            .ok_or_else(|| BackendError::new("too_many_attempts", "Agent 步骤重试次数已用尽"))?
    } else {
        previous_attempt
    };
    let request_id = if reusable {
        current.unwrap()
    } else {
        format!("agent-{}-{attempt}-{step}", run.id)
    };
    let tx = store.conn.unchecked_transaction()?;
    tx.execute("UPDATE agent_runs SET steps = ?1, attempt = ?2, current_request_id = ?3, updated_at = ?4 WHERE id = ?5", params![step, attempt, request_id, now()?, run.id])?;
    let event = Store::event(
        &tx,
        "agent.step_started",
        json!({"runId": run.id, "stepIndex": step, "requestId": request_id}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok((step, request_id))
}

fn finish_run<R: Runtime>(
    app: &AppHandle<R>,
    state: &AgentState,
    id: i64,
    status: &str,
    error: Option<BackendError>,
) -> Result<()> {
    let store = state.store()?;
    // 97#5：终态守卫——cancel() 在流式响应尾段落库 cancelling 后，工作
    // 线程的 finish_run('done') 原先无条件覆写，事件序列出现
    // run_cancel_requested 后紧跟 run_completed、run_cancelled 永不出现；
    // 遇 cancelling 落 cancelled（输出已计费但取消意图优先），已终态的
    // 行不再覆写也不重复发终态事件
    let current: Option<String> = store
        .conn
        .query_row(
            "SELECT status FROM agent_runs WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .optional()?;
    if !matches!(current.as_deref(), Some("running") | Some("cancelling")) {
        return Ok(());
    }
    let status = if status == "done" && current.as_deref() == Some("cancelling") {
        "cancelled"
    } else {
        status
    };
    let tx = store.conn.unchecked_transaction()?;
    let changed = tx.execute("UPDATE agent_runs SET status = ?1, error_code = ?2, error_message = ?3, updated_at = ?4 WHERE id = ?5 AND status IN ('running', 'cancelling')", params![status, error.as_ref().map(|error| &error.code), error.as_ref().map(|error| &error.message), now()?, id])?;
    if changed == 0 {
        return Ok(());
    }
    // 122#8：终态事件载荷补 sessionId——前端原先靠 runOwners 内存映射
    //（run_started 与列表加载填充）反查归属，启动恢复窗口内
    // run_interrupted 先于首拉到达时事件被丢；与 plan.*/lecture.* 事件族
    // 对齐后前端可直读归属
    let session_id: i64 = tx.query_row(
        "SELECT session_id FROM agent_runs WHERE id = ?1",
        params![id],
        |row| row.get(0),
    )?;
    let event = Store::event(
        &tx,
        match status {
            "done" => "agent.run_completed",
            "cancelled" => "agent.run_cancelled",
            "degraded" => "agent.run_degraded",
            _ => "agent.run_failed",
        },
        json!({"runId": id, "sessionId": session_id, "status": status, "error": error}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok(())
}

/// 97#7 复用：读取 run 的取消标志（内存 map）
fn cancel_requested(state: &AgentState, run_id: i64) -> Result<bool> {
    Ok(state
        .active
        .lock()
        .map_err(|_| BackendError::new("store_unavailable", "Agent 任务状态不可用"))?
        .get(&run_id)
        .is_some_and(|flag| flag.load(Ordering::Acquire)))
}

fn run_loop<R: Runtime>(
    app: &AppHandle<R>,
    state: &AgentState,
    run_id: i64,
    session_id: i64,
) -> Result<()> {
    let session = get(state, &session_id.to_string())?;
    let mut messages = history(&session)?;
    let catalog = tools::catalog(&session);
    // 75#1 返工：历史已占用的工具调用 id——合成 id 不得与其中任何一个
    // 相同（同一 id 会让 23#9 的 declared/answered 配对错位）
    let mut used_tool_call_ids: HashSet<String> = session
        .messages
        .iter()
        .flat_map(|message| {
            message
                .tool_calls
                .iter()
                .map(|call| call.id.clone())
                .chain(message.tool_call_id.clone())
        })
        .collect();
    loop {
        let run = get_run(state, run_id)?;
        if cancel_requested(state, run_id)? {
            return Err(BackendError::new("cancelled", "Agent 运行已取消"));
        }
        if session_output_tokens(state, session_id)? >= session.budget_tokens {
            return Err(BackendError::new(
                "budget_exceeded",
                "已达到本会话 Token 预算，未再发起新的模型请求",
            ));
        }
        providers::usage::ensure_budget(&state.providers, Some(session_id))?;
        // 97#1：每次模型请求前重裁窗口——多步工具循环每步追加 assistant +
        // N 条 tool 消息，若只在 run 启动时裁剪，贴上限的会话第二个请求即
        // invalid_messages / context_too_large，且失败后 resume 再推一步
        // 又失败，每次白付模型费
        trim_run_messages(&mut messages);
        let (step, request_id) = begin_step(app, state, &run)?;
        let outcome = providers::routing::stream_chat(
            app,
            &state.providers,
            &request_id,
            "agent",
            Some(&session.provider_id),
            &messages,
            4096,
            None,
            Some(&catalog),
            true,
        );
        // 31#1：请求落库后回填会话外键——预算/输出统计按 agent_session_id
        // 聚合，不再依赖 request_id 字面前缀（导入重映射后前缀会断裂）。
        // 34#6：回填须在 begin_chat 的 INSERT 之后执行——原先置于调用前，
        // UPDATE 恒匹配 0 行，列恒 NULL；此处 Ok/Err 两种返回都已落行
        {
            let store = state.store()?;
            store.conn.execute(
                "UPDATE provider_requests SET agent_session_id = ?1 WHERE request_id = ?2 AND agent_session_id IS NULL",
                params![session_id, request_id],
            )?;
        }
        let request = outcome?;
        let store = state.store()?;
        let (input_tokens, output_tokens): (u64, u64) = store.conn.query_row(
            "SELECT COALESCE(SUM(CAST(json_extract(usage_json, '$.inputTokens') AS INTEGER)), 0), COALESCE(SUM(CAST(json_extract(usage_json, '$.outputTokens') AS INTEGER)), 0) FROM provider_requests WHERE request_id GLOB ?1",
            params![format!("agent-{run_id}-*")],
            |row| Ok((row.get::<_, i64>(0)?.max(0) as u64, row.get::<_, i64>(1)?.max(0) as u64)),
        )?;
        store.conn.execute("UPDATE agent_runs SET input_tokens = ?1, output_tokens = ?2, updated_at = ?3 WHERE id = ?4", params![input_tokens as i64, output_tokens as i64, now()?, run_id])?;
        if request.status != "done" {
            save_message(
                app,
                state,
                session_id,
                run_id,
                step,
                "assistant",
                request.output.clone(),
                request.reasoning.clone(),
                &[],
                None,
                None,
                true,
            )?;
            return Err(request
                .error
                .unwrap_or_else(|| BackendError::new("provider_error", "模型请求未完成")));
        }
        // 23#9：上限/取消判定前移到保存 assistant(tool_calls) 之前——原顺序
        // 先落库再判定，超限/取消返回后留下"tool_calls 无完整对应 tool 回复"
        // 的悬挂历史，resume 重放被上游 400 拒绝而永久卡死。命中时按失败
        // 路径只保存正文（partial、不声明调用），历史保持自洽
        if !request.tool_calls.is_empty() && request.tool_calls.len() > 8 {
            save_message(
                app,
                state,
                session_id,
                run_id,
                step,
                "assistant",
                request.output.clone(),
                request.reasoning.clone(),
                &[],
                None,
                None,
                true,
            )?;
            return Err(BackendError::new(
                "too_many_tool_calls",
                "单步工具调用超过 8 个上限",
            ));
        }
        if !request.tool_calls.is_empty() && cancel_requested(state, run_id)? {
            save_message(
                app,
                state,
                session_id,
                run_id,
                step,
                "assistant",
                request.output.clone(),
                request.reasoning.clone(),
                &[],
                None,
                None,
                true,
            )?;
            return Err(BackendError::new("cancelled", "Agent 运行已取消"));
        }
        // 31#41：带 calls 的响应在预算耗尽时不落库直接失败——原先先落库再判
        // 预算，留下悬挂 tool_calls（history 修剪兜底但 UI 显示悬空卡片）。
        // 纯文本最终回复已实际计费：正常落库置 done，后续 send 由入口
        // ensure_budget 拦截——原先置 failed 使「回答在库但状态失败」，
        // 会话就此封死
        if !request.tool_calls.is_empty()
            && session_output_tokens(state, session_id)? >= session.budget_tokens
        {
            return Err(BackendError::new(
                "budget_exceeded",
                "已达到本会话 Token 预算，未再发起新的模型请求",
            ));
        }
        // 75#1 返工：进入协议序列前修复不合法的工具调用 id——assistant
        // 声明与 tool 回复共用同一 id，重放序列（23#9 的配对判定）与
        // 发给端点的序列都保持自洽，不会带出空 id 或超长 id
        let tool_calls =
            repair_tool_call_ids(&request.tool_calls, &mut used_tool_call_ids, run_id, step);
        save_message(
            app,
            state,
            session_id,
            run_id,
            step,
            "assistant",
            request.output.clone(),
            request.reasoning.clone(),
            &tool_calls,
            None,
            None,
            false,
        )?;
        if tool_calls.is_empty() {
            return finish_run(app, state, run_id, "done", None);
        }
        // 34#5：assistant(tool_calls) 声明进上下文——OpenAI 系要求 tool 消息
        // 前置 assistant 声明（Anthropic tool_use/tool_result、Gemini
        // functionCall/functionResponse 同理）；原先只落库不进 messages 向量，
        // 多步工具循环的第二次模型请求在严格端点必 400。与 history() 重放
        // （23#9 修剪后的自洽序列）保持同一形态
        let declared_calls = tool_calls
            .iter()
            .map(|call| ToolCallRequest {
                id: call.id.clone(),
                kind: "function".into(),
                function: ToolCallFunction {
                    name: call.name.clone(),
                    arguments: call.arguments.clone(),
                },
            })
            .collect::<Vec<_>>();
        messages.push(ChatMessage {
            role: "assistant".into(),
            content: request.output.clone(),
            tool_calls: Some(declared_calls),
            tool_call_id: None,
            name: None,
        });
        let mut seen_call_ids: HashSet<String> = HashSet::new();
        for call in &tool_calls {
            // 122#7：单响应内重复 tool_call id 只回复一次——部分本地/小模型
            // 会重复 id，两条同 id 的 tool 消息会被严格 OpenAI 系端点整体
            // 400 拒绝且 resume 重放同样序列（会话卡死）；跳过重复项不执行
            // 不落库（首个 id 的执行与回复已覆盖该 id）
            if !seen_call_ids.insert(call.id.clone()) {
                continue;
            }
            if cancel_requested(state, run_id)? {
                return Err(BackendError::new("cancelled", "Agent 运行已取消"));
            }
            let outcome = tools::execute(app, state, run_id, &session, call, step)?;
            // 97#7：工具执行期间无取消检查点——最坏路径 web.search 10 次候选
            // 验证 × 12s 超时约 2 分钟，取消后 run 停留 cancelling 且不可
            // resume/send；执行后立即复查标志（与调用前检查对称），结果已
            // 落库、按取消语义保留部分输出
            if cancel_requested(state, run_id)? {
                // 101#3：消息层按模型可见口径（16KB 截断）存储——execute 返回
                // 原始结果（cap 预览只落 agent_tool_calls/事件副本），不回涨
                // 256KB 全文入库，也不把模型份额缩水到 2048 字符预览
                let content = truncate_for_model(&outcome)?;
                save_message(
                    app,
                    state,
                    session_id,
                    run_id,
                    step,
                    "tool",
                    content,
                    String::new(),
                    &[],
                    Some(call.id.clone()),
                    Some(call.name.clone()),
                    false,
                )?;
                return Err(BackendError::new("cancelled", "Agent 运行已取消"));
            }
            let content = truncate_for_model(&outcome)?;
            save_message(
                app,
                state,
                session_id,
                run_id,
                step,
                "tool",
                content.clone(),
                String::new(),
                &[],
                Some(call.id.clone()),
                Some(call.name.clone()),
                false,
            )?;
            messages.push(ChatMessage {
                role: "tool".into(),
                // 发给模型的历史按上限截断，避免上下文随步数线性膨胀
                content,
                tool_call_id: Some(call.id.clone()),
                name: Some(call.name.clone()),
                ..Default::default()
            });
        }
        if session_output_tokens(state, session_id)? >= session.budget_tokens {
            return Err(BackendError::new(
                "budget_exceeded",
                "已达到本会话 Token 预算，未再发起新的模型请求",
            ));
        }
    }
}

pub fn cancel<R: Runtime>(
    app: &AppHandle<R>,
    state: &AgentState,
    run_id: &str,
) -> Result<AgentRun> {
    let run_id = numeric_id(run_id)?;
    let flag = state
        .active
        .lock()
        .map_err(|_| BackendError::new("store_unavailable", "Agent 任务状态不可用"))?
        .get(&run_id)
        .cloned()
        .ok_or_else(|| BackendError::new("no_active_run", "该 Agent 任务没有正在执行"))?;
    flag.store(true, Ordering::Release);
    let store = state.store()?;
    let tx = store.conn.unchecked_transaction()?;
    // 只把运行中的运行翻成 cancelling：终态已落库的毫秒级竞态窗口内不覆盖结果，
    // 否则该行停留 cancelling 且无人翻转，会话被卡死到重启
    let changed = tx.execute(
        "UPDATE agent_runs SET status = 'cancelling', updated_at = ?1 WHERE id = ?2 AND status = 'running'",
        params![now()?, run_id],
    )?;
    if changed == 0 {
        // 122#6：cancelling 态再取消原先同样报「已经结束」——实际仍在
        // 取消流程中；按行状态分流文案（码维持 no_active_run，
        // 前端 isCancelRace 白名单不变）
        let status: Option<String> = store
            .conn
            .query_row(
                "SELECT status FROM agent_runs WHERE id = ?1",
                params![run_id],
                |row| row.get(0),
            )
            .optional()?;
        return Err(BackendError::new(
            "no_active_run",
            if status.as_deref() == Some("cancelling") {
                "该 Agent 任务正在取消，请等待收尾"
            } else {
                "该 Agent 任务已经结束，不能重复取消"
            },
        ));
    }
    let event = Store::event(&tx, "agent.run_cancel_requested", json!({"runId": run_id}))?;
    tx.commit()?;
    emit(app, &event);
    let request = store.conn.query_row(
        "SELECT current_request_id FROM agent_runs WHERE id = ?1",
        params![run_id],
        |row| row.get::<_, Option<String>>(0),
    )?;
    if let Some(request) = request {
        if let Err(error) = providers::cancel_chat(&state.providers, &request) {
            if error.code != "no_active_request" {
                return Err(error);
            }
        }
    }
    get_run(state, run_id)
}

pub fn resume<R: Runtime>(
    app: &AppHandle<R>,
    state: &AgentState,
    run_id: &str,
) -> Result<AgentRun> {
    let run_id = numeric_id(run_id)?;
    let run = get_run(state, run_id)?;
    if !["failed", "cancelled", "interrupted"].contains(&run.status.as_str()) {
        return Ok(run);
    }
    let mut store = state.store()?;
    let tx = store
        .conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let session_id = tx.query_row(
        "SELECT session_id FROM agent_runs WHERE id = ?1 AND status IN ('failed', 'cancelled', 'interrupted')",
        params![run_id],
        |row| row.get::<_, i64>(0),
    ).optional()?.ok_or_else(|| BackendError::new("run_active", "Agent 任务状态已改变，不能重复恢复"))?;
    let running: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_runs WHERE session_id = ?1 AND status IN ('running', 'cancelling'))",
        params![session_id],
        |row| row.get(0),
    )?;
    if running {
        return Err(BackendError::new(
            "run_active",
            "该 Agent 会话已有正在执行的任务",
        ));
    }
    // 122#2：与 send 同口径的入口闸——预算/步数耗尽的 run 原先照常翻
    // running 并 spawn，首轮 begin_step/循环顶必再失败：产生一对
    // run_resumed/run_failed 事件与一条必败 run 行，且 UI 文案
    //「中断的步骤将重新请求并计费」对该场景误导
    let budget: i64 = tx.query_row(
        "SELECT budget_tokens FROM agent_sessions WHERE id = ?1",
        params![session_id],
        |row| row.get(0),
    )?;
    let used: i64 = tx.query_row(SESSION_OUTPUT_TOKENS_SQL, params![session_id], |row| {
        row.get(0)
    })?;
    if used >= budget {
        return Err(BackendError::new(
            "budget_exceeded",
            "已达到本会话 Token 预算，不能恢复该运行",
        ));
    }
    let steps: u32 = tx.query_row(
        "SELECT steps FROM agent_runs WHERE id = ?1",
        params![run_id],
        |row| Ok(row.get::<_, i64>(0)?.max(0) as u32),
    )?;
    let completed: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_messages WHERE run_id = ?1 AND step_index = ?2 AND role = 'assistant')",
        params![run_id, steps],
        |row| row.get(0),
    )?;
    let next_step = if completed { steps + 1 } else { steps.max(1) };
    if next_step > 25 {
        return Err(BackendError::new(
            "step_limit",
            "Agent 已达到 25 步工具循环上限，不能恢复该运行",
        ));
    }
    tx.execute("UPDATE agent_runs SET status = 'running', error_code = NULL, error_message = NULL, updated_at = ?1 WHERE id = ?2", params![now()?, run_id])?;
    let event = Store::event(&tx, "agent.run_resumed", json!({"runId": run_id}))?;
    // 141#1：与 send 同款——锁内只做 contains_key 复查与登记（原子），
    // IMMEDIATE 事务移出锁窗口，commit 失败补偿移除登记
    {
        let mut active = state
            .active
            .lock()
            .map_err(|_| BackendError::new("store_unavailable", "Agent 任务状态不可用"))?;
        if active.contains_key(&run_id) {
            return Err(BackendError::new(
                "run_active",
                "该 Agent 会话已有正在执行的任务",
            ));
        }
        active.insert(run_id, Arc::new(AtomicBool::new(false)));
    }
    if let Err(error) = tx.commit() {
        let mut active = state
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        active.remove(&run_id);
        return Err(error.into());
    }
    emit(app, &event);
    launch(app.clone(), state, run_id, session_id)?;
    get_run(state, run_id)
}

pub fn stop(state: &AgentState) -> Result<()> {
    let flags = state
        .active
        .lock()
        .map_err(|_| BackendError::new("store_unavailable", "Agent 任务状态不可用"))?
        .values()
        .cloned()
        .collect::<Vec<_>>();
    for flag in flags {
        flag.store(true, Ordering::Release);
    }
    let store = state.store()?;
    let mut statement = store.conn.prepare("SELECT current_request_id FROM agent_runs WHERE status IN ('running', 'cancelling') AND current_request_id IS NOT NULL")?;
    let requests = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    for request in requests {
        if let Err(error) = providers::cancel_chat(&state.providers, &request) {
            if error.code != "no_active_request" {
                return Err(error);
            }
        }
    }
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if state
            .active
            .lock()
            .map(|active| active.is_empty())
            .unwrap_or(false)
        {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err(BackendError::new(
        "run_active",
        "Agent 任务尚未停止，请稍后重试",
    ))
}

pub fn recover<R: Runtime>(app: &AppHandle<R>, state: &AgentState) -> Result<()> {
    let store = state.store()?;
    let mut statement = store
        .conn
        .prepare("SELECT id, status FROM agent_runs WHERE status IN ('running', 'cancelling')")?;
    let runs = statement
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    for (id, previous) in runs {
        let cancelled = previous == "cancelling";
        let status = if cancelled {
            "cancelled"
        } else {
            "interrupted"
        };
        let error = if cancelled {
            BackendError::new("cancelled", "应用重启后未重新执行已取消的 Agent 任务")
        } else {
            BackendError::new(
                "request_interrupted",
                "应用重启后未自动重试 Agent 任务，可恢复运行",
            )
        };
        let tx = store.conn.unchecked_transaction()?;
        // 112#1：同 learning——活跃态守卫防仍存活线程的终态被 interrupted 覆写
        let changed = tx.execute("UPDATE agent_runs SET status = ?1, error_code = ?2, error_message = ?3, updated_at = ?4 WHERE id = ?5 AND status IN ('running', 'cancelling')", params![status, error.code, error.message, now()?, id])?;
        if changed == 0 {
            continue;
        }
        // 56#5：崩溃残留的工具调用行一并收口——run 已判 interrupted，其
        // running 态的 agent_tool_calls 永无人翻（同 id 重放还会撞 tool_active）
        tx.execute(
            "UPDATE agent_tool_calls SET status = 'interrupted', finished_at = ?2 WHERE run_id = ?1 AND status = 'running'",
            params![id, now()?],
        )?;
        let session_id: i64 = tx.query_row(
            "SELECT session_id FROM agent_runs WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )?;
        let event = Store::event(
            &tx,
            if cancelled {
                "agent.run_cancelled"
            } else {
                "agent.run_interrupted"
            },
            // 122#8：补 sessionId（与 finish_run 终态事件同口径）
            json!({"runId": id, "sessionId": session_id, "error": error}),
        )?;
        tx.commit()?;
        emit(app, &event);
    }
    Ok(())
}

pub fn delete_session<R: Runtime>(app: &AppHandle<R>, state: &AgentState, id: &str) -> Result<()> {
    let id = numeric_id(id)?;
    let mut store = state.store()?;
    // 97#6：运行检查并入 DELETE 同一 IMMEDIATE 事务——原先检查在事务外，
    // 与 send() 的 IMMEDIATE 插入构成 TOCTOU：删除提交后并发 run 照常
    // 执行并计费（provider_requests.agent_session_id 无 FK，账单行残留
    // 悬空引用），FK CASCADE 删掉的 run 行使 finish_run 发出悬空事件
    let tx = store
        .conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let running: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM agent_runs WHERE session_id = ?1 AND status IN ('running', 'cancelling'))", params![id], |row| row.get(0))?;
    if running {
        return Err(BackendError::new(
            "run_active",
            "请先取消并等待 Agent 任务结束，再删除会话",
        ));
    }
    tx.execute("DELETE FROM agent_sessions WHERE id = ?1", params![id])?;
    let event = Store::event(&tx, "agent.session_deleted", json!({"sessionId": id}))?;
    tx.commit()?;
    emit(app, &event);
    let root = super::security::workspace_path(&state.database_path)
        .parent()
        .unwrap_or(Path::new("."))
        .join("agent-workspaces")
        .join(id.to_string());
    if root.exists() {
        std::fs::remove_dir_all(root).map_err(|_| {
            BackendError::new("cleanup_failed", "会话已删除，但 scratch 文件清理失败")
        })?;
    }
    Ok(())
}
