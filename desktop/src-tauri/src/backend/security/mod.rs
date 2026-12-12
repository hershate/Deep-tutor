pub mod commands;
pub mod guard;
pub use guard::guard_handler;
#[cfg(test)]
mod guard_tests;
#[cfg(test)]
// tests 需被 providers 探针共享 keyring 状态标记（26#1）
pub(crate) mod tests;
#[cfg(test)]
mod workspace_tests;

use super::commands::emit;
use super::error::{BackendError, Result};
use super::store::Store;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(test)]
use std::sync::Mutex;
use tauri::{AppHandle, Manager, Runtime};
use time::{format_description::well_known::Rfc3339, Duration, OffsetDateTime};
use zeroize::Zeroizing;

const SERVICE: &str = "deep-tutor-security";
const VERIFICATION_SERVICE: &str = "deep-tutor-security-verify";
const SESSION_SECONDS: i64 = 7 * 24 * 60 * 60;

thread_local! {
    static PRINCIPAL: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}

pub(crate) fn principal_id() -> Option<i64> {
    PRINCIPAL.with(|principal| principal.get())
}

pub(crate) fn reauthentication_required(error: &BackendError) -> bool {
    [
        "invalid_session",
        "session_expired",
        "session_revoked",
        "account_disabled",
        "login_required",
        // 103#8：keyring 槽丢失须走显式重登（switch 后由 resume_background
        // 补偿 recover），不得进入自动签发分支
        "session_credentials_unavailable",
    ]
    .contains(&error.code.as_str())
}

pub(crate) fn with_principal<T>(user_id: Option<i64>, operation: impl FnOnce() -> T) -> T {
    struct Reset(Option<i64>);
    impl Drop for Reset {
        fn drop(&mut self) {
            PRINCIPAL.with(|principal| principal.set(self.0));
        }
    }
    let previous = PRINCIPAL.with(|principal| {
        let previous = principal.get();
        principal.set(user_id);
        previous
    });
    let _reset = Reset(previous);
    operation()
}

pub(crate) fn with_user<T>(user_id: i64, operation: impl FnOnce() -> T) -> T {
    with_principal(Some(user_id), operation)
}

/// 23#7：tauri 把 async 命令体 spawn 到 tokio worker（ipc respond_async），
/// guard 在 IPC 线程设置的 thread-local principal 到不了那里——此类命令
/// 改由会话派生当前用户（与 guard 的 current() 同源，线程无关）。
/// 未装配 SecurityState 的测试直连环境退回 thread-local（生产不走到）。
pub(crate) fn session_principal<R: Runtime>(app: &AppHandle<R>) -> Result<Option<i64>> {
    match app.try_state::<SecurityState>() {
        Some(security) => Ok(Some(initialize(app, &security)?.0.id)),
        None => Ok(principal_id()),
    }
}

/// 23#7 只读变体：读取已建立的会话，不自动签发（90 号移后台的读类命令
/// 使用——guard 已在 IPC 线程建立会话；无 guard 的测试环境退回
/// thread-local，不产生 session_started 事件副作用）
pub(crate) fn session_principal_existing<R: Runtime>(app: &AppHandle<R>) -> Result<Option<i64>> {
    match app.try_state::<SecurityState>() {
        Some(security) => {
            let store = security.store()?;
            match current(&store.conn, &security) {
                Ok((user, _)) => Ok(Some(user.id)),
                Err(_) => Ok(principal_id()),
            }
        }
        None => Ok(principal_id()),
    }
}

pub(crate) struct ScopedBuilder(std::thread::Builder);

impl ScopedBuilder {
    pub fn name(self, name: String) -> Self {
        Self(self.0.name(name))
    }

    pub fn spawn<F, T>(self, operation: F) -> std::io::Result<std::thread::JoinHandle<T>>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        let principal = principal_id();
        self.0.spawn(move || with_principal(principal, operation))
    }
}

pub(crate) fn thread_builder() -> ScopedBuilder {
    ScopedBuilder(std::thread::Builder::new())
}

pub(crate) fn spawn<F, T>(operation: F) -> std::io::Result<std::thread::JoinHandle<T>>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    thread_builder().spawn(operation)
}

pub(crate) fn user_workspace_path(root: &Path, user_id: i64) -> Result<PathBuf> {
    if user_id <= 0 || root == Path::new(":memory:") {
        return Err(BackendError::new(
            "invalid_workspace",
            "工作区用户或数据库路径无效",
        ));
    }
    let parent = root
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = root
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("workspace.db"));
    Ok(parent
        .join("users")
        .join(user_id.to_string())
        .join(file_name))
}

pub(crate) fn workspace_path(root: &Path) -> PathBuf {
    match principal_id() {
        Some(user_id) => user_workspace_path(root, user_id).unwrap_or_else(|_| root.to_path_buf()),
        None => {
            #[cfg(test)]
            {
                root.to_path_buf()
            }
            #[cfg(not(test))]
            {
                user_workspace_path(root, 1).unwrap_or_else(|_| root.to_path_buf())
            }
        }
    }
}

const RESOURCES: [(&str, u64); 7] = [
    ("sessions", 200),
    ("notes", 500),
    ("materials", 200),
    ("threads", 500),
    // B-5：agent/tools.rs 的 ensure_quota("agent_memory") 查无种子行即放行，
    // 无本行时记忆配额检查在默认部署下永远 no-op
    ("agent_memory", 500),
    ("practice_bank_items", 50_000),
    ("practice_bank_bytes", 200 * 1024 * 1024),
];

/// 配额资源的出厂默认上限——备份导入恢复时区分「本机仍是默认上限的行」与
/// 「用户已自定义的行」：默认行可由备份携带的上限替换（这正是恢复自定义值
/// 的场景），已自定义的行保留本机当前值，不被旧备份静默放宽
pub(crate) fn default_quota(resource: &str) -> Option<i64> {
    RESOURCES
        .iter()
        .find(|(name, _)| *name == resource)
        .map(|(_, limit)| *limit as i64)
}

pub(crate) trait CredentialBackend: Send + Sync {
    fn get(&self, id: &str) -> Result<Option<Zeroizing<String>>>;
    fn set(&self, id: &str, value: &str) -> Result<()>;
    fn delete(&self, id: &str) -> Result<()>;
}

struct SystemCredentials(&'static str);

impl CredentialBackend for SystemCredentials {
    fn get(&self, id: &str) -> Result<Option<Zeroizing<String>>> {
        let entry = keyring::Entry::new(self.0, id)
            .map_err(|_| BackendError::new("credential_error", "无法访问系统密钥库"))?;
        match entry.get_password() {
            Ok(value) => Ok(Some(Zeroizing::new(value))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(BackendError::new("credential_error", "无法读取系统密钥库")),
        }
    }

    fn set(&self, id: &str, value: &str) -> Result<()> {
        keyring::Entry::new(self.0, id)
            .map_err(|_| BackendError::new("credential_error", "无法访问系统密钥库"))?
            .set_password(value)
            .map_err(|_| BackendError::new("credential_error", "无法写入系统密钥库"))
    }

    fn delete(&self, id: &str) -> Result<()> {
        match keyring::Entry::new(self.0, id)
            .map_err(|_| BackendError::new("credential_error", "无法访问系统密钥库"))?
            .delete_credential()
        {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(BackendError::new(
                "credential_cleanup_failed",
                "无法删除系统密钥库中的会话",
            )),
        }
    }
}

#[cfg(test)]
#[derive(Default)]
struct MemoryCredentials(Mutex<HashMap<String, Zeroizing<String>>>);

#[cfg(test)]
impl CredentialBackend for MemoryCredentials {
    fn get(&self, id: &str) -> Result<Option<Zeroizing<String>>> {
        Ok(self
            .0
            .lock()
            .map_err(|_| BackendError::new("credential_error", "测试密钥库不可用"))?
            .get(id)
            .cloned())
    }
    fn set(&self, id: &str, value: &str) -> Result<()> {
        self.0
            .lock()
            .map_err(|_| BackendError::new("credential_error", "测试密钥库不可用"))?
            .insert(id.to_string(), Zeroizing::new(value.to_string()));
        Ok(())
    }
    fn delete(&self, id: &str) -> Result<()> {
        self.0
            .lock()
            .map_err(|_| BackendError::new("credential_error", "测试密钥库不可用"))?
            .remove(id);
        Ok(())
    }
}

pub struct SecurityState {
    database_path: PathBuf,
    credentials: Arc<dyn CredentialBackend>,
    connection: Arc<std::sync::Mutex<Option<Store>>>,
    /// 用户显式登出后置位：阻止 initialize 自动以管理员身份重新签发会话，
    /// 直到显式登录（login / 令牌认证）或应用重启。
    logged_out: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(test)]
    _guard: Option<tempfile::TempDir>,
}

struct AccountStoreGuard<'a>(std::sync::MutexGuard<'a, Option<Store>>);

impl std::ops::Deref for AccountStoreGuard<'_> {
    type Target = Store;

    fn deref(&self) -> &Self::Target {
        self.0.as_ref().expect("account store initialized")
    }
}

impl std::ops::DerefMut for AccountStoreGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.as_mut().expect("account store initialized")
    }
}

impl SecurityState {
    pub fn new(path: &Path) -> Self {
        Self {
            database_path: path.to_path_buf(),
            credentials: Arc::new(SystemCredentials(SERVICE)),
            connection: Arc::new(std::sync::Mutex::new(None)),
            logged_out: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            #[cfg(test)]
            _guard: None,
        }
    }

    /// Verification runs get their own credential service so `--verify-native`
    /// never overwrites the daily JWT secret or session tokens.
    pub fn for_verification(path: &Path) -> Self {
        Self {
            database_path: path.to_path_buf(),
            credentials: Arc::new(SystemCredentials(VERIFICATION_SERVICE)),
            connection: Arc::new(std::sync::Mutex::new(None)),
            logged_out: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            #[cfg(test)]
            _guard: None,
        }
    }

    pub fn shared(&self) -> Self {
        Self {
            database_path: self.database_path.clone(),
            credentials: Arc::clone(&self.credentials),
            connection: Arc::clone(&self.connection),
            logged_out: Arc::clone(&self.logged_out),
            #[cfg(test)]
            _guard: None,
        }
    }

    #[cfg(test)]
    pub fn for_tests() -> Result<Self> {
        let guard = tempfile::tempdir()?;
        Ok(Self {
            database_path: guard.path().join("app.db"),
            credentials: Arc::new(MemoryCredentials::default()),
            connection: Arc::new(std::sync::Mutex::new(None)),
            logged_out: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            _guard: Some(guard),
        })
    }

    #[cfg(test)]
    pub fn for_tests_at(path: &Path) -> Self {
        Self {
            database_path: path.to_path_buf(),
            credentials: Arc::new(MemoryCredentials::default()),
            connection: Arc::new(std::sync::Mutex::new(None)),
            logged_out: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            _guard: None,
        }
    }

    // 103#8 测试辅助：同一账户库跨 mock_app 实例复用凭据存储——生产中
    // keyring 随进程持久，「重启回原目录」的场景须持有原会话；凭据存储
    // 不共享会被判为会话槽丢失（session_credentials_unavailable 须显式重登）
    #[cfg(test)]
    pub fn for_tests_at_with(path: &Path, credentials: Arc<dyn CredentialBackend>) -> Self {
        Self {
            database_path: path.to_path_buf(),
            credentials,
            connection: Arc::new(std::sync::Mutex::new(None)),
            logged_out: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            _guard: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn credentials_handle(&self) -> Arc<dyn CredentialBackend> {
        Arc::clone(&self.credentials)
    }

    fn store(&self) -> Result<AccountStoreGuard<'_>> {
        let mut connection = self
            .connection
            .lock()
            .map_err(|_| BackendError::new("store_unavailable", "本地账户数据库暂不可用"))?;
        if connection.is_none() {
            *connection = Some(Store::root(self.database_path.clone())?);
        }
        Ok(AccountStoreGuard(connection))
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalUser {
    pub id: i64,
    pub name: String,
    pub role: String,
    pub active: bool,
    pub current: bool,
    pub created_at: String,
    pub last_login_at: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub id: String,
    pub created_at: String,
    pub expires_at: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenView {
    pub id: i64,
    pub name: String,
    pub mask: String,
    pub created_at: String,
    pub last_used_at: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedToken {
    pub token: String,
    pub view: TokenView,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaView {
    pub resource: String,
    pub used: u64,
    pub limit: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthMode {
    pub id: String,
    pub label: String,
    pub enabled: bool,
    pub detail: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityOverview {
    pub users: Vec<LocalUser>,
    pub current_user: Option<LocalUser>,
    pub session: Option<SessionView>,
    pub requires_login: bool,
    pub tokens: Vec<TokenView>,
    pub quotas: Vec<QuotaView>,
    pub modes: Vec<AuthMode>,
}

pub fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS local_users (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            display_name TEXT NOT NULL,
            role TEXT NOT NULL CHECK(role IN ('管理员', '成员')),
            active INTEGER NOT NULL DEFAULT 1,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            last_login_at TEXT,
            deleted_at TEXT
        );
        CREATE TABLE IF NOT EXISTS auth_sessions (
            id TEXT PRIMARY KEY,
            user_id INTEGER NOT NULL REFERENCES local_users(id) ON DELETE CASCADE,
            created_at TEXT NOT NULL,
            expires_at TEXT NOT NULL,
            revoked_at TEXT
        );
        CREATE INDEX IF NOT EXISTS auth_sessions_latest ON auth_sessions(revoked_at, created_at);
        CREATE TABLE IF NOT EXISTS access_tokens (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL REFERENCES local_users(id) ON DELETE CASCADE,
            name TEXT NOT NULL,
            token_hash TEXT NOT NULL UNIQUE,
            prefix TEXT NOT NULL,
            suffix TEXT NOT NULL,
            created_at TEXT NOT NULL,
            last_used_at TEXT,
            revoked_at TEXT
        );
        CREATE TABLE IF NOT EXISTS security_quotas (
            user_id INTEGER NOT NULL REFERENCES local_users(id) ON DELETE CASCADE,
            resource TEXT NOT NULL,
            item_limit INTEGER NOT NULL CHECK(item_limit > 0),
            PRIMARY KEY(user_id, resource)
        );",
    )?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS share_index (token_hash TEXT PRIMARY KEY, user_id INTEGER NOT NULL, created_at TEXT NOT NULL)",
        [],
    )?;
    Ok(())
}

fn now() -> Result<OffsetDateTime> {
    Ok(OffsetDateTime::now_utc())
}

fn timestamp(value: OffsetDateTime) -> Result<String> {
    Ok(value.format(&Rfc3339)?)
}

fn hash(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

fn user(conn: &Connection, id: i64, current_id: i64) -> Result<LocalUser> {
    conn.query_row(
        "SELECT id, display_name, role, active, created_at, last_login_at FROM local_users WHERE id = ?1 AND deleted_at IS NULL",
        params![id],
        |row| Ok(LocalUser { id: row.get(0)?, name: row.get(1)?, role: row.get(2)?, active: row.get(3)?, current: id == current_id, created_at: row.get(4)?, last_login_at: row.get(5)? }),
    ).optional()?.ok_or_else(|| BackendError::new("not_found", "本地用户不存在"))
}

fn active_user(conn: &Connection, id: i64) -> Result<LocalUser> {
    let user = user(conn, id, id)?;
    if !user.active {
        return Err(BackendError::new("account_disabled", "该本地用户已停用"));
    }
    Ok(user)
}

fn require_admin(conn: &Connection, id: i64) -> Result<()> {
    let user = active_user(conn, id)?;
    if user.role != "管理员" {
        return Err(BackendError::new(
            "permission_denied",
            "只有管理员可以管理用户和配额",
        ));
    }
    Ok(())
}

fn decode(value: &str) -> Result<Vec<u8>> {
    if value.is_empty() || value.len() > 4096 {
        return Err(BackendError::new("invalid_session", "会话格式无效"));
    }
    let mut accumulator = 0_u32;
    let mut bits = 0_u8;
    let mut bytes = Vec::new();
    for byte in value.bytes() {
        let digit = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return Err(BackendError::new("invalid_session", "会话格式无效")),
        };
        accumulator = (accumulator << 6) | u32::from(digit);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((accumulator >> bits) as u8);
            accumulator &= (1_u32 << bits).saturating_sub(1);
        }
    }
    if accumulator != 0 || super::random::encode(&bytes) != value {
        return Err(BackendError::new("invalid_session", "会话格式无效"));
    }
    Ok(bytes)
}

fn signature(secret: &str, value: &str) -> Vec<u8> {
    let mut outer = [0x5c_u8; 64];
    let mut inner = [0x36_u8; 64];
    let mut key_block = [0_u8; 64];
    if secret.len() > 64 {
        key_block[..32].copy_from_slice(&Sha256::digest(secret.as_bytes()));
    } else {
        key_block[..secret.len()].copy_from_slice(secret.as_bytes());
    }
    for (index, byte) in key_block.iter().enumerate() {
        outer[index] ^= byte;
        inner[index] ^= byte;
    }
    let mut hasher = Sha256::new();
    hasher.update(inner);
    hasher.update(value.as_bytes());
    let inner_hash = hasher.finalize();
    let mut hasher = Sha256::new();
    hasher.update(outer);
    hasher.update(inner_hash);
    hasher.finalize().to_vec()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JwtHeader {
    alg: String,
    typ: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JwtPayload {
    sub: String,
    sid: String,
    iat: i64,
    exp: i64,
}

fn jwt(
    secret: &str,
    session_id: &str,
    user_id: i64,
    issued_at: i64,
    expires_at: i64,
) -> Result<Zeroizing<String>> {
    let header = super::random::encode(&serde_json::to_vec(&json!({"alg":"HS256","typ":"JWT"}))?);
    let payload = super::random::encode(&serde_json::to_vec(
        &json!({"sub":user_id.to_string(),"sid":session_id,"iat":issued_at,"exp":expires_at}),
    )?);
    let content = format!("{header}.{payload}");
    let signature = super::random::encode(&signature(secret, &content));
    Ok(Zeroizing::new(format!("{content}.{signature}")))
}

fn secret(state: &SecurityState) -> Result<Zeroizing<String>> {
    if let Some(secret) = state.credentials.get("jwt-secret")? {
        return Ok(secret);
    }
    let secret = Zeroizing::new(super::random::token("")?);
    state.credentials.set("jwt-secret", &secret)?;
    Ok(secret)
}

fn current(conn: &Connection, state: &SecurityState) -> Result<(LocalUser, SessionView)> {
    let (id, created_at, expires_at): (String, String, String) = conn.query_row(
        "SELECT id, created_at, expires_at FROM auth_sessions WHERE revoked_at IS NULL ORDER BY created_at DESC, rowid DESC LIMIT 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).optional()?.ok_or_else(|| BackendError::new("login_required", "请选择本地用户登录"))?;
    let token = state
        .credentials
        .get(&format!("session-{id}"))?
        .ok_or_else(|| {
            // 103#8：keyring 槽丢失（凭据管理器被清理/损坏）与「零会话行」
            // 分码——原先同报 login_required，initialize 对两者一律自动以
            // 管理员签发，成员身份在槽丢失时被静默提权；独立码只允许
            // 显式重新 login
            BackendError::new(
                "session_credentials_unavailable",
                "本地会话凭据不可用，请重新选择用户登录",
            )
        })?;
    let user = verify(conn, state, &token)?;
    Ok((
        user,
        SessionView {
            id,
            created_at,
            expires_at,
        },
    ))
}

fn verify(conn: &Connection, state: &SecurityState, token: &str) -> Result<LocalUser> {
    let segments = token.split('.').collect::<Vec<_>>();
    if segments.len() != 3 || token.len() > 4096 {
        return Err(BackendError::new("invalid_session", "会话格式无效"));
    }
    let header: JwtHeader = serde_json::from_slice(&decode(segments[0])?)
        .map_err(|_| BackendError::new("invalid_session", "会话头部无效"))?;
    if header.alg != "HS256" || header.typ != "JWT" {
        return Err(BackendError::new("invalid_session", "会话签名算法不受支持"));
    }
    let payload: JwtPayload = serde_json::from_slice(&decode(segments[1])?)
        .map_err(|_| BackendError::new("invalid_session", "会话载荷无效"))?;
    let expected = signature(&secret(state)?, &format!("{}.{}", segments[0], segments[1]));
    let provided = decode(segments[2])?;
    // 常量时间比对：累积差值后统一判断，避免短路比较泄露前缀信息（08#5）
    let mut mismatch = expected.len() ^ provided.len();
    for (left, right) in expected.iter().zip(provided.iter()) {
        mismatch |= usize::from(*left ^ *right);
    }
    if mismatch != 0 {
        return Err(BackendError::new("invalid_session", "会话签名无效"));
    }
    if payload.sid.is_empty()
        || payload.sid.len() > 64
        || payload.exp <= now()?.unix_timestamp()
        || payload.exp > payload.iat + SESSION_SECONDS + 60
        || payload.iat > now()?.unix_timestamp() + 30
    {
        return Err(BackendError::new(
            "session_expired",
            "会话已过期或有效期无效，请重新登录",
        ));
    }
    let user_id = payload
        .sub
        .parse::<i64>()
        .map_err(|_| BackendError::new("invalid_session", "会话用户标识无效"))?;
    let expires = timestamp(
        OffsetDateTime::from_unix_timestamp(payload.exp)
            .map_err(|_| BackendError::new("invalid_session", "会话到期时间无效"))?,
    )?;
    let valid: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM auth_sessions WHERE id = ?1 AND user_id = ?2 AND expires_at = ?3 AND revoked_at IS NULL)",
        params![payload.sid, user_id, expires],
        |row| row.get(0),
    )?;
    if !valid {
        return Err(BackendError::new("session_revoked", "会话已撤销或不存在"));
    }
    active_user(conn, user_id)
}

fn issue<R: Runtime>(
    app: &AppHandle<R>,
    state: &SecurityState,
    user_id: i64,
    store: &Store,
) -> Result<SessionView> {
    active_user(&store.conn, user_id)?;
    // 96#1：签发顺序重排——原先先撤销全部旧会话并提交，之后才做 JWT 生成
    // 与 keyring 写入，任一失败即「库内零活跃会话」，配合 login() 预先清除
    // 的 logged_out 标记，下一条命令的 initialize() 自动以管理员签发新会话，
    // 静默违背用户刚选择的身份。现在新会话插入、旧会话撤销、last_login
    // 与事件在同一事务原子提交；keyring 读写在任何库变更之前完成
    let issued = OffsetDateTime::from_unix_timestamp(now()?.unix_timestamp())
        .map_err(|_| BackendError::new("invalid_time", "无法建立会话时间"))?;
    let expires = issued + Duration::seconds(SESSION_SECONDS);
    let id = super::random::token("")?;
    let token = jwt(
        &secret(state)?,
        &id,
        user_id,
        issued.unix_timestamp(),
        expires.unix_timestamp(),
    )?;
    let view = SessionView {
        id: id.clone(),
        created_at: timestamp(issued)?,
        expires_at: timestamp(expires)?,
    };
    state.credentials.set(&format!("session-{id}"), &token)?;
    // 23#6：签发新会话时撤销全部仍活跃的旧会话（本机同一时刻只保留一个
    // 活动会话）——否则"登录用户1 → 切换用户2 → 登出"后 current() 会命中
    // 用户1 的旧会话，以他人身份静默续用
    let retired: Vec<String> = {
        let mut statement = store
            .conn
            .prepare("SELECT id FROM auth_sessions WHERE revoked_at IS NULL")?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(statement);
        rows
    };
    let result = (|| {
        let tx = store.conn.unchecked_transaction()?;
        tx.execute("INSERT INTO auth_sessions (id, user_id, created_at, expires_at) VALUES (?1, ?2, ?3, ?4)", params![id, user_id, view.created_at, view.expires_at])?;
        tx.execute(
            "UPDATE auth_sessions SET revoked_at = ?1 WHERE revoked_at IS NULL AND id != ?2",
            params![view.created_at.clone(), id],
        )?;
        tx.execute(
            "UPDATE local_users SET last_login_at = ?1 WHERE id = ?2",
            params![view.created_at, user_id],
        )?;
        let event = Store::event(
            &tx,
            "security.session_started",
            json!({"userId":user_id,"sessionId":id,"expiresAt":view.expires_at}),
        )?;
        tx.commit()?;
        emit(app, &event);
        Ok(view)
    })();
    if result.is_ok() {
        // 撤销后的旧凭据槽清理（尽力而为——槽以会话 id 命名，残留无引用）
        for old in retired {
            if old != id {
                let _ = state.credentials.delete(&format!("session-{old}"));
            }
        }
    } else {
        let _ = state.credentials.delete(&format!("session-{id}"));
    }
    result
}

fn ensure_accounts(conn: &Connection) -> Result<()> {
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM local_users", [], |row| row.get(0))?;
    if count > 0 {
        // B-5：既有账户幂等补齐后续版本新增的资源行——种子只在首次建库
        // 写入，RESOURCES 扩充（如 agent_memory）后老库若不补行，
        // ensure_quota 查无行即放行，配额检查永远 no-op
        let tx = conn.unchecked_transaction()?;
        for (resource, limit) in RESOURCES {
            tx.execute(
                "INSERT INTO security_quotas (user_id, resource, item_limit)
                 SELECT u.id, ?1, ?2 FROM local_users u
                 WHERE NOT EXISTS (SELECT 1 FROM security_quotas q WHERE q.user_id = u.id AND q.resource = ?1)",
                params![resource, limit as i64],
            )?;
        }
        tx.commit()?;
        return Ok(());
    }
    let timestamp = timestamp(now()?)?;
    let tx = conn.unchecked_transaction()?;
    tx.execute("INSERT INTO local_users (display_name, role, created_at, updated_at) VALUES ('本地管理员', '管理员', ?1, ?1)", params![timestamp])?;
    let user_id = tx.last_insert_rowid();
    for (resource, limit) in RESOURCES {
        tx.execute(
            "INSERT INTO security_quotas (user_id, resource, item_limit) VALUES (?1, ?2, ?3)",
            params![user_id, resource, limit as i64],
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn initialize<R: Runtime>(
    app: &AppHandle<R>,
    state: &SecurityState,
) -> Result<(LocalUser, SessionView)> {
    let store = state.store()?;
    ensure_accounts(&store.conn)?;
    match current(&store.conn, state) {
        Ok(current) => Ok(current),
        Err(error) if error.code == "login_required" => {
            // 用户显式登出后不再自动以管理员身份重登，避免撤销语义被下一条命令抵消
            if state.logged_out.load(std::sync::atomic::Ordering::Acquire) {
                return Err(error);
            }
            // 119#1：logged_out 仅进程内存，重启即复位——「重启应用不会自动
            // 恢复」的 UI 承诺要求自动签发收紧到真首启：仅当 auth_sessions
            // 全表为空（从未签发过任何会话）才自动登录。登出/切换都会留下
            // 已撤销行（issue 只置 revoked_at 不删行），重启后不再静默签发
            // ——成员登出+重启不再变成首个管理员；会话过期的存量用户本就走
            // session_expired 显式登录路径，不受影响
            let ever_issued: i64 =
                store
                    .conn
                    .query_row("SELECT COUNT(*) FROM auth_sessions", [], |row| row.get(0))?;
            if ever_issued > 0 {
                return Err(error);
            }
            let id: i64 = store.conn.query_row("SELECT id FROM local_users WHERE role = '管理员' AND active = 1 AND deleted_at IS NULL ORDER BY id LIMIT 1", [], |row| row.get(0))?;
            let session = issue(app, state, id, &store)?;
            Ok((user(&store.conn, id, id)?, session))
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn initialize_session<R: Runtime>(
    app: &AppHandle<R>,
    state: &SecurityState,
) -> Result<LocalUser> {
    Ok(initialize(app, state)?.0)
}

fn overview_from(state: &SecurityState) -> Result<SecurityOverview> {
    let store = state.store()?;
    let (current_user, session) = current(&store.conn, state)?;
    let mut statement = store
        .conn
        .prepare("SELECT id FROM local_users WHERE deleted_at IS NULL ORDER BY id")?;
    let ids = statement
        .query_map([], |row| row.get::<_, i64>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    let users = ids
        .into_iter()
        .map(|id| user(&store.conn, id, current_user.id))
        .collect::<Result<Vec<_>>>()?;
    let mut statement = store.conn.prepare("SELECT id, name, prefix, suffix, created_at, last_used_at FROM access_tokens WHERE user_id = ?1 AND revoked_at IS NULL ORDER BY id DESC")?;
    let tokens = statement
        .query_map(params![current_user.id], |row| {
            let prefix: String = row.get(2)?;
            let suffix: String = row.get(3)?;
            Ok(TokenView {
                id: row.get(0)?,
                name: row.get(1)?,
                mask: format!("{prefix}••••••••{suffix}"),
                created_at: row.get(4)?,
                last_used_at: row.get(5)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    let workspace = Store::at_user(state.database_path.clone(), current_user.id)?;
    let mut quotas = Vec::new();
    for (resource, _) in RESOURCES {
        let limit: i64 = store.conn.query_row(
            "SELECT item_limit FROM security_quotas WHERE user_id = ?1 AND resource = ?2",
            params![current_user.id, resource],
            |row| row.get(0),
        )?;
        let used: i64 = match resource {
            "sessions" => {
                workspace
                    .conn
                    .query_row("SELECT COUNT(*) FROM agent_sessions", [], |row| row.get(0))?
            }
            "notes" => workspace.conn.query_row(
                "SELECT COUNT(*) FROM kv WHERE namespace = 'notes'",
                [],
                |row| row.get(0),
            )?,
            "materials" => {
                workspace
                    .conn
                    .query_row("SELECT COUNT(*) FROM materials", [], |row| row.get(0))?
            }
            // 03#10：总览与 ensure_quota 同口径——帖子 + 回复
            "threads" => {
                workspace.conn.query_row(
                    "SELECT (SELECT COUNT(*) FROM community_posts) + (SELECT COUNT(*) FROM community_replies)",
                    [],
                    |row| row.get(0),
                )?
            }
            // B-5：与 ensure_quota 同口径——agent_memory 按记忆条数计
            "agent_memory" => {
                workspace
                    .conn
                    .query_row("SELECT COUNT(*) FROM agent_memory", [], |row| row.get(0))?
            }
            _ => return Err(BackendError::new("invalid_quota", "未知的资源配额")),
        };
        quotas.push(QuotaView {
            resource: resource.to_string(),
            used: used as u64,
            limit: limit as u64,
        });
    }
    Ok(SecurityOverview {
        users,
        current_user: Some(current_user),
        session: Some(session),
        requires_login: false,
        tokens,
        quotas,
        modes: vec![
            AuthMode {
                id: "jwt".into(),
                label: "本地 JWT 会话 · 7 天".into(),
                enabled: true,
                detail: "HS256 签名、到期与撤销由原生后端验证，明文只存系统密钥库".into(),
            },
            AuthMode {
                id: "pat".into(),
                label: "个人访问令牌 PAT".into(),
                enabled: true,
                detail: "系统随机令牌；数据库仅保存 SHA-256 摘要，明文只返回一次".into(),
            },
            AuthMode {
                id: "env".into(),
                label: ".env token".into(),
                enabled: false,
                detail: "已废止，不读取环境变量充当应用凭据".into(),
            },
            AuthMode {
                id: "open".into(),
                label: "开放本机模式".into(),
                enabled: false,
                detail: "不开放匿名管理操作；本地身份选择不代替 Windows 账户认证".into(),
            },
        ],
    })
}

fn logged_out_overview(state: &SecurityState) -> Result<SecurityOverview> {
    let store = state.store()?;
    let mut statement = store
        .conn
        .prepare("SELECT id FROM local_users WHERE deleted_at IS NULL ORDER BY id")?;
    let ids = statement
        .query_map([], |row| row.get::<_, i64>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    let users = ids
        .into_iter()
        .map(|id| user(&store.conn, id, 0))
        .collect::<Result<Vec<_>>>()?;
    Ok(SecurityOverview {
        users,
        current_user: None,
        session: None,
        requires_login: true,
        tokens: vec![],
        quotas: vec![],
        modes: vec![
            AuthMode {
                id: "jwt".into(),
                label: "本地 JWT 会话 · 7 天".into(),
                enabled: true,
                detail: "HS256 签名、到期与撤销由原生后端验证，明文只存系统密钥库".into(),
            },
            AuthMode {
                id: "pat".into(),
                label: "个人访问令牌 PAT".into(),
                enabled: true,
                detail: "系统随机令牌；数据库仅保存 SHA-256 摘要，明文只返回一次".into(),
            },
            AuthMode {
                id: "env".into(),
                label: ".env token".into(),
                enabled: false,
                detail: "已废止，不读取环境变量充当应用凭据".into(),
            },
            AuthMode {
                id: "open".into(),
                label: "开放本机模式".into(),
                enabled: false,
                detail: "不开放匿名管理操作；本地身份选择不代替 Windows 账户认证".into(),
            },
        ],
    })
}

pub fn overview<R: Runtime>(app: &AppHandle<R>, state: &SecurityState) -> Result<SecurityOverview> {
    match initialize(app, state) {
        Ok(_) => overview_from(state),
        Err(error)
            if [
                "login_required",
                "invalid_session",
                "session_expired",
                "session_revoked",
                "account_disabled",
                // 103#8 补丁：keyring 会话槽丢失要求显式重登——该码必须同样
                // 走 logged_out_overview（登录界面依赖 overview 提供用户
                // 列表）；原先漏列使 get_security_overview 整体失败，登录
                // 表单无用户可列，「显式重登」的唯一出口被堵死成永久锁死
                "session_credentials_unavailable",
            ]
            .contains(&error.code.as_str()) =>
        {
            logged_out_overview(state)
        }
        Err(error) => Err(error),
    }
}

pub fn login<R: Runtime>(
    app: &AppHandle<R>,
    state: &SecurityState,
    user_id: i64,
) -> Result<SecurityOverview> {
    let store = state.store()?;
    ensure_accounts(&store.conn)?;
    // 96#1：留取原值——原先无条件先清除 logged_out，签发中途失败（keyring/
    // 时间原语故障）时库内零活跃会话且标记为 false，下一条命令的
    // initialize() 自动以管理员签发新会话，静默违背用户显式选择的身份；
    // 失败恢复原值，「登出不被下一条命令抵消」的撤销防线（23#6/31#7）
    // 在失败路径同样成立
    let previous_logged_out = state.logged_out.load(std::sync::atomic::Ordering::Acquire);
    state
        .logged_out
        .store(false, std::sync::atomic::Ordering::Release);
    let issued = issue(app, state, user_id, &store);
    if let Err(error) = issued {
        state
            .logged_out
            .store(previous_logged_out, std::sync::atomic::Ordering::Release);
        return Err(error);
    }
    drop(store);
    overview_from(state)
}

pub fn logout<R: Runtime + 'static>(app: &AppHandle<R>, state: &SecurityState) -> Result<()> {
    state
        .logged_out
        .store(true, std::sync::atomic::Ordering::Release);
    // 34#2 锁序统一为「切换写锁 → 账户库互斥锁 → 工作区 store 锁」。
    // 登出原先持账户库互斥锁跨 stop_all 再取切换写锁，与 switch 的
    // 写锁→账户库顺序相反：并发「切换用户 + 退出登录」时两条命令各在
    // 一个后台线程执行，构成 ABBA 死锁，双方永久挂起。撤销段改为只持
    // 账户库互斥锁（不再取切换写锁）：撤销与切换读会话都走同一把账户库
    // 锁，由该锁串行，无需再取切换写锁；并发切换时「撤销谁」取决于两条
    // 命令的实际先后（撤销的是撤销时刻的当前会话用户），停机后的复核
    // 段兜底并发切换带来的继任者差异。
    let user_id = {
        let store = state.store()?;
        let (user, session) = current(&store.conn, state)?;
        // 23#6：撤销该用户全部会话——只撤最新一条时，"登录用户1 → 切换用户2 →
        // 登出"后 current() 会命中用户1 仍有效的旧会话，以他人身份静默续用
        let active_sessions: Vec<String> = {
            let mut statement = store.conn.prepare(
                "SELECT id FROM auth_sessions WHERE user_id = ?1 AND revoked_at IS NULL",
            )?;
            let rows = statement
                .query_map(params![user.id], |row| row.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            drop(statement);
            rows
        };
        let tx = store.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE auth_sessions SET revoked_at = ?1 WHERE user_id = ?2 AND revoked_at IS NULL",
            params![timestamp(now()?)?, user.id],
        )?;
        let event = Store::event(
            &tx,
            "security.session_revoked",
            json!({"sessionId":session.id,"userId":user.id}),
        )?;
        tx.commit()?;
        for id in active_sessions {
            let _ = state.credentials.delete(&format!("session-{id}"));
        }
        emit(app, &event);
        user.id
    };
    // 31#7：登出后旧用户的派生后台任务与同步调度器不再穿透会话边界——
    // 与 login switch 同一停机集合；登出无继任用户，调度器一并停机。
    // 停机为尽力而为，不阻断会话撤销本身。
    // 58#2：命令体已移到后台线程（commands.rs 的 async + spawn_blocking），
    // 不再由 guard 的读锁覆盖整个命令体——停机等待不再占用主线程。
    // 停机段既不持账户库锁也不持切换写锁（reset_application 同口径，
    // commands.rs:258-262）：stop_all 最坏约 50s（sync 域 deadline），
    // 写锁在位期间全应用 IPC 派发被阻塞，主线程一阻塞即窗口无响应
    // （Windows 标记「未响应」、按钮动画停摆）。登出期间受守卫命令
    // 一律以 login_required 被拒（会话已撤销且 logged_out 置位），
    // 无需靠写锁挡住派发。
    if let Some(backend) = app.try_state::<crate::backend::BackendState>() {
        let _ = with_user(user_id, || guard::stop_all(&backend));
    }
    // 停调度器前复核会话归属：停机期间若发生用户切换（切换已在新会话
    // 下恢复后台），本次停机打到新用户头上——此时停调度器会让新用户的
    // 同步静默停摆（107#1 同型），须按新用户恢复而不是停机。复核与
    // 调度器停机在切换写锁内完成（不跨 stop_all；调度器停机等待调度
    // 线程退出，量级为秒），不与切换交错。
    let _ = guard::exclusive(|| {
        let successor = state
            .store()
            .ok()
            .and_then(|store| current(&store.conn, state).ok())
            .map(|(user, _)| user.id);
        match successor {
            Some(successor) => with_user(successor, || guard::resume_background(app)),
            None => super::sync::scheduler::stop_scheduler(),
        }
    });
    Ok(())
}

pub fn create_user<R: Runtime>(
    app: &AppHandle<R>,
    state: &SecurityState,
    name: String,
    role: String,
) -> Result<SecurityOverview> {
    let store = state.store()?;
    let (current, _) = current(&store.conn, state)?;
    require_admin(&store.conn, current.id)?;
    let name = name.trim().to_string();
    if name.is_empty() || name.len() > 80 || !["管理员", "成员"].contains(&role.as_str()) {
        return Err(BackendError::new(
            "invalid_user",
            "用户名称须为 1 到 80 字节，角色须为管理员或成员",
        ));
    }
    let exists: bool = store.conn.query_row("SELECT EXISTS(SELECT 1 FROM local_users WHERE display_name = ?1 COLLATE NOCASE AND deleted_at IS NULL)", params![name], |row| row.get(0))?;
    if exists {
        return Err(BackendError::new("user_exists", "同名本地用户已存在"));
    }
    let timestamp = timestamp(now()?)?;
    let tx = store.conn.unchecked_transaction()?;
    tx.execute("INSERT INTO local_users (display_name, role, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)", params![name, role, timestamp])?;
    let id = tx.last_insert_rowid();
    for (resource, limit) in RESOURCES {
        tx.execute(
            "INSERT INTO security_quotas (user_id, resource, item_limit) VALUES (?1, ?2, ?3)",
            params![id, resource, limit as i64],
        )?;
    }
    let event = Store::event(
        &tx,
        "security.user_created",
        json!({"userId":id,"role":role}),
    )?;
    tx.commit()?;
    emit(app, &event);
    drop(store);
    overview_from(state)
}

fn revoke_user_access(conn: &Connection, id: i64, timestamp: &str) -> Result<Vec<String>> {
    let mut statement =
        conn.prepare("SELECT id FROM auth_sessions WHERE user_id = ?1 AND revoked_at IS NULL")?;
    let sessions = statement
        .query_map(params![id], |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    conn.execute(
        "UPDATE auth_sessions SET revoked_at = ?1 WHERE user_id = ?2 AND revoked_at IS NULL",
        params![timestamp, id],
    )?;
    conn.execute(
        "UPDATE access_tokens SET revoked_at = ?1 WHERE user_id = ?2 AND revoked_at IS NULL",
        params![timestamp, id],
    )?;
    Ok(sessions)
}

fn check_user_change(conn: &Connection, current: &LocalUser, id: i64, active: bool) -> Result<()> {
    require_admin(conn, current.id)?;
    if id == current.id && !active {
        return Err(BackendError::new(
            "cannot_disable_current",
            "不能停用当前登录用户",
        ));
    }
    let target = user(conn, id, current.id)?;
    if target.role == "管理员" && !active {
        let administrators: i64 = conn.query_row("SELECT COUNT(*) FROM local_users WHERE role = '管理员' AND active = 1 AND deleted_at IS NULL", [], |row| row.get(0))?;
        if administrators <= 1 {
            return Err(BackendError::new(
                "last_admin",
                "至少需要保留一名可用管理员",
            ));
        }
    }
    Ok(())
}

pub fn set_active<R: Runtime>(
    app: &AppHandle<R>,
    state: &SecurityState,
    user_id: i64,
    active: bool,
) -> Result<SecurityOverview> {
    let store = state.store()?;
    let (current, _) = current(&store.conn, state)?;
    check_user_change(&store.conn, &current, user_id, active)?;
    let timestamp = timestamp(now()?)?;
    let tx = store.conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE local_users SET active = ?1, updated_at = ?2 WHERE id = ?3",
        params![active, timestamp, user_id],
    )?;
    let sessions = if active {
        vec![]
    } else {
        revoke_user_access(&tx, user_id, &timestamp)?
    };
    let event = Store::event(
        &tx,
        "security.user_updated",
        json!({"userId":user_id,"active":active}),
    )?;
    tx.commit()?;
    for session in sessions {
        // 31#55：keyring 删除失败不向用户报错——DB 已提交，孤儿凭据无害；
        // 与 issue/logout 的容忍口径一致（原 credential_cleanup_failed 误判失败）
        let _ = state.credentials.delete(&format!("session-{session}"));
    }
    emit(app, &event);
    drop(store);
    overview_from(state)
}

pub fn remove_user<R: Runtime>(
    app: &AppHandle<R>,
    state: &SecurityState,
    user_id: i64,
) -> Result<SecurityOverview> {
    let store = state.store()?;
    let (current, _) = current(&store.conn, state)?;
    check_user_change(&store.conn, &current, user_id, false)?;
    let timestamp = timestamp(now()?)?;
    let tx = store.conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE local_users SET active = 0, deleted_at = ?1, updated_at = ?1 WHERE id = ?2",
        params![timestamp, user_id],
    )?;
    let sessions = revoke_user_access(&tx, user_id, &timestamp)?;
    let event = Store::event(
        &tx,
        "security.user_removed",
        json!({"userId":user_id,"dataPreserved":true}),
    )?;
    tx.commit()?;
    for session in sessions {
        // 31#55：keyring 删除失败不向用户报错——DB 已提交，孤儿凭据无害；
        // 与 issue/logout 的容忍口径一致（原 credential_cleanup_failed 误判失败）
        let _ = state.credentials.delete(&format!("session-{session}"));
    }
    emit(app, &event);
    drop(store);
    overview_from(state)
}

fn token_view(conn: &Connection, id: i64) -> Result<TokenView> {
    conn.query_row("SELECT id, name, prefix, suffix, created_at, last_used_at FROM access_tokens WHERE id = ?1", params![id], |row| {
        let prefix: String = row.get(2)?;
        let suffix: String = row.get(3)?;
        Ok(TokenView { id: row.get(0)?, name: row.get(1)?, mask: format!("{prefix}••••••••{suffix}"), created_at: row.get(4)?, last_used_at: row.get(5)? })
    }).optional()?.ok_or_else(|| BackendError::new("not_found", "访问令牌不存在"))
}

pub fn create_token<R: Runtime>(
    app: &AppHandle<R>,
    state: &SecurityState,
    name: String,
) -> Result<CreatedToken> {
    let store = state.store()?;
    let (current, _) = current(&store.conn, state)?;
    let name = name.trim().to_string();
    if name.is_empty() || name.len() > 60 {
        return Err(BackendError::new(
            "invalid_token_name",
            "令牌名称须为 1 到 60 字节",
        ));
    }
    let token = super::random::token("dtp_")?;
    let tx = store.conn.unchecked_transaction()?;
    tx.execute("INSERT INTO access_tokens (user_id, name, token_hash, prefix, suffix, created_at) VALUES (?1, ?2, ?3, 'dtp_', ?4, ?5)", params![current.id, name, hash(&token), &token[token.len()-4..], timestamp(now()?)?])?;
    let id = tx.last_insert_rowid();
    let event = Store::event(
        &tx,
        "security.token_created",
        json!({"tokenId":id,"userId":current.id}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok(CreatedToken {
        token,
        view: token_view(&store.conn, id)?,
    })
}

pub fn revoke_token<R: Runtime>(
    app: &AppHandle<R>,
    state: &SecurityState,
    token_id: i64,
) -> Result<SecurityOverview> {
    let store = state.store()?;
    let (current, _) = current(&store.conn, state)?;
    let owner: i64 = store
        .conn
        .query_row(
            "SELECT user_id FROM access_tokens WHERE id = ?1 AND revoked_at IS NULL",
            params![token_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| BackendError::new("not_found", "访问令牌不存在或已吊销"))?;
    if owner != current.id {
        return Err(BackendError::new("not_found", "访问令牌不存在或已吊销"));
    }
    let tx = store.conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE access_tokens SET revoked_at = ?1 WHERE id = ?2",
        params![timestamp(now()?)?, token_id],
    )?;
    let event = Store::event(
        &tx,
        "security.token_revoked",
        json!({"tokenId":token_id,"userId":current.id}),
    )?;
    tx.commit()?;
    emit(app, &event);
    drop(store);
    overview_from(state)
}

pub fn authenticate_token<R: Runtime>(
    app: &AppHandle<R>,
    state: &SecurityState,
    token: String,
) -> Result<LocalUser> {
    // 令牌明文在函数返回后立即擦除，减少堆中残留窗口（08#4）
    let token = Zeroizing::new(token);
    let suffix = token.strip_prefix("dtp_").unwrap_or_default();
    if suffix.len() != 43
        || !suffix
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(BackendError::new("invalid_token", "访问令牌格式无效"));
    }
    let store = state.store()?;
    let (id, user_id): (i64, i64) = store.conn.query_row(
        "SELECT t.id, t.user_id FROM access_tokens t JOIN local_users u ON u.id = t.user_id WHERE t.token_hash = ?1 AND t.revoked_at IS NULL AND u.active = 1 AND u.deleted_at IS NULL",
        params![hash(&token)], |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?.ok_or_else(|| BackendError::new("invalid_token", "访问令牌无效、已吊销或所属用户已停用"))?;
    // 令牌认证是显式登录行为，清除登出标记
    state
        .logged_out
        .store(false, std::sync::atomic::Ordering::Release);
    let timestamp = timestamp(now()?)?;
    let tx = store.conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE access_tokens SET last_used_at = ?1 WHERE id = ?2",
        params![timestamp, id],
    )?;
    let event = Store::event(
        &tx,
        "security.token_authenticated",
        json!({"tokenId":id,"userId":user_id}),
    )?;
    tx.commit()?;
    emit(app, &event);
    // 34#2：先释放账户库互斥锁再取 WORKSPACE_SWITCH 写锁——原先锁序
    // （互斥锁→写锁）与普通命令（读锁→互斥锁）/登录 switch（写锁→互斥锁）
    // 相反，构成 ABBA 死锁。统一为「切换锁在前、互斥锁在后」
    drop(store);
    // 21#1：PAT 认证是显式登录行为——验证通过即为该用户签发新会话
    // （与 login 同口径），安全面板的「使用访问令牌登录」入口依赖于此。
    // 31#7：切换到另一用户时与 login switch 同口径——先停旧用户全部
    // 后台与同步调度器，签发后以新用户身份重启调度，不留后台穿透。
    // 31#34：停机/签发段持 WORKSPACE_SWITCH 写锁，与 switch 对称
    // 58#2：换库（目标用户工作区首开，GB 级可达数十秒）在本命令的后台
    // 线程内完成——原先推迟到登录后的第一条受守卫命令，那条命令在主线程
    // 执行（guard.rs 的 prepare_store），冻结点从「点击登录」转移到登录后
    // 的首次操作。换库先于签发（与 switch 同序）：换库失败即中止签发，
    // 不留半签发会话；账户库互斥锁在换库前释放（34#2 同口径，避免
    // 账户库锁与 store 锁嵌套）
    guard::exclusive(|| {
        let previous = {
            let store = state.store()?;
            current(&store.conn, state)
                .ok()
                .map(|(previous, _)| previous.id)
        };
        if previous != Some(user_id) {
            if let Some(backend) = app.try_state::<crate::backend::BackendState>() {
                if let Some(previous) = previous {
                    let _ = with_user(previous, || guard::stop_all(&backend));
                }
            }
            super::sync::scheduler::stop_scheduler();
        }
        guard::prepare_store(app, user_id)?;
        let store = state.store()?;
        issue(app, state, user_id, &store)
    })??;
    with_user(user_id, || guard::resume_background(&app));
    let store = state.store()?;
    user(&store.conn, user_id, user_id)
}

pub fn set_quota<R: Runtime>(
    app: &AppHandle<R>,
    state: &SecurityState,
    user_id: i64,
    resource: String,
    limit: u64,
) -> Result<SecurityOverview> {
    let store = state.store()?;
    let (current, _) = current(&store.conn, state)?;
    require_admin(&store.conn, current.id)?;
    active_user(&store.conn, user_id)?;
    if !RESOURCES.iter().any(|(name, _)| name == &resource) || !(1..=100_000).contains(&limit) {
        return Err(BackendError::new(
            "invalid_quota",
            "配额资源无效或上限须为 1 到 100000",
        ));
    }
    let tx = store.conn.unchecked_transaction()?;
    // 135#4：changed 守卫——目标行缺失（异常库态）时 UPDATE 0 行、事件照发、
    // overview 返旧值，管理员误以为设置成功；显式报错（常规路径由 guard 的
    // ensure_accounts 幂等补行保证行存在）
    let changed = tx.execute(
        "UPDATE security_quotas SET item_limit = ?1 WHERE user_id = ?2 AND resource = ?3",
        params![limit as i64, user_id, resource],
    )?;
    if changed == 0 {
        return Err(BackendError::new(
            "invalid_quota",
            "配额目标行不存在，请重试或检查账户数据",
        ));
    }
    let event = Store::event(
        &tx,
        "security.quota_updated",
        json!({"userId":user_id,"resource":resource,"limit":limit}),
    )?;
    tx.commit()?;
    emit(app, &event);
    drop(store);
    overview_from(state)
}
