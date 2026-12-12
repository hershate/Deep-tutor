use super::super::commands::emit;
use super::super::error::{BackendError, Result};
use super::super::learning::LearningState;
use super::super::store::Store;
use super::super::{materials, plugins};
use rusqlite::{params, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::{AppHandle, Runtime};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};
use zip::ZipArchive;

pub(crate) const MAX_BACKUP_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_DATABASE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
/// 归档条目数上限——读侧据此拒收（清单 + 数据库 + 文件条目）
const MAX_ARCHIVE_ENTRIES: usize = 20_002;
/// 随档携带的文件条目数上限——归档条目数减去清单与数据库两条
const MAX_ARCHIVE_FILES: usize = MAX_ARCHIVE_ENTRIES - 2;
static TEMP_ID: AtomicU64 = AtomicU64::new(0);

pub(crate) const TABLES: &[&str] = &[
    "kv",
    "meta",
    "revisions",
    "events",
    "materials",
    "material_text",
    "material_jobs",
    "provider_profiles",
    "provider_meta",
    "provider_requests",
    "provider_route_runs",
    "provider_route_attempts",
    "provider_circuits",
    "usage_rates",
    "learning_plans",
    "learning_plan_steps",
    "learning_plan_materials",
    "learning_plan_adoptions",
    "learning_plan_schedule_tasks",
    "learning_plan_versions",
    "learning_node_evidence",
    "learning_node_mastery",
    "learning_reading_progress",
    "learning_node_tasks",
    "learning_lectures",
    "learning_lecture_units",
    "learning_lecture_versions",
    "learning_annotations",
    "learning_knowledge_nodes",
    "learning_knowledge_edges",
    "learning_knowledge_aliases",
    "learning_knowledge_adjustments",
    "learning_knowledge_snapshots",
    "learning_knowledge_merges",
    "learning_report_snapshots",
    "project_versions",
    "practice_bank_sources",
    "practice_bank_items",
    "practice_bank_item_nodes",
    "practice_bank_difficulty_log",
    "practice_bank_minhash_bands",
    "practice_sets",
    "practice_generation_metrics",
    "practice_questions",
    "practice_question_nodes",
    "practice_answers",
    "learning_mastery_observations",
    "practice_mistakes",
    "practice_bookmarks",
    // v12（B-s10/S2）：主观题草稿入备份——AGENTS.md 备份红线（新表必须登记）
    "practice_answer_drafts",
    // v13（S5/G-07）：难度带状态入备份
    "practice_difficulty_state",
    "review_cards",
    "review_history",
    "knowledge_sessions",
    "knowledge_session_materials",
    "agent_sessions",
    "agent_runs",
    "agent_messages",
    "agent_tool_calls",
    "agent_artifacts",
    "agent_approvals",
    "agent_memory",
    "community_posts",
    "community_replies",
    "community_reactions",
    "community_groups",
    "community_group_members",
    "community_rooms",
    "community_reservations",
    "community_reminders",
    "shared_plans",
    "plugins",
    "plugin_subscriptions",
    "plugin_deliveries",
    "plugin_reloads",
    "sync_config",
    "sync_jobs",
    "local_users",
    "auth_sessions",
    "access_tokens",
    "security_quotas",
    "share_index",
    "focus_sessions",
    "study_checkins",
    "notifications",
    "proactive_jobs",
    "game_pets",
    "game_currency_ledger",
    "game_dungeon_runs",
    "game_inventory",
    "game_gacha_state",
    "game_gacha_history",
    "game_skills",
];

pub(crate) const EXCLUDED_AUTH_TABLES: &[&str] = &["auth_sessions", "access_tokens", "share_index"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FileEntry {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Manifest {
    pub format: String,
    pub version: u32,
    pub created_at: String,
    pub tables: BTreeMap<String, u64>,
    pub database: FileEntry,
    pub files: Vec<FileEntry>,
    /// 57#3：导出时未随档携带的文件（缺失或内容漂移按缺失处理）——
    /// 缺失信息随档案走，恢复方导入后可显式提示而非静默缺件；
    /// 旧档案（v3 无此字段）反序列化为空表
    #[serde(default)]
    pub missing_files: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupResult {
    pub bytes: u64,
    pub sha256: String,
    pub files: usize,
    pub records: u64,
    /// 备份时已缺失、按"只报告不替代"跳过的文件相对路径
    pub missing_files: Vec<String>,
    /// 57#2：原件内容与库内记录哈希不符（同步盘/杀毒/手动改动）的文件——
    /// 按缺失处理单列，不再产出「导出成功却因 stem≠sha 永远导不回来」的档案
    pub drifted_files: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupPreview {
    pub format: String,
    pub version: u32,
    pub created_at: String,
    pub table_counts: BTreeMap<String, u64>,
    pub collection_counts: BTreeMap<String, u64>,
    pub files: usize,
    pub file_bytes: u64,
    pub database_bytes: u64,
    pub append_only: bool,
    /// 102#4：预演与导入共用 import_rows，跳行/置空等降级警告在预演阶段
    /// 一并返回——原先预演通过、导入回执才发现跳行，口径不一致
    pub warnings: Vec<String>,
}

pub(crate) struct Workspace {
    path: PathBuf,
}

impl Workspace {
    fn new(database_path: &Path) -> Result<Self> {
        let root = database_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("backup-work");
        fs::create_dir_all(&root)?;
        for _ in 0..16 {
            let path = root.join(format!(
                "{}-{}",
                std::process::id(),
                TEMP_ID.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
        }
        Err(BackendError::new(
            "backup_workspace_failed",
            "无法创建独立备份工作区",
        ))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.path) {
            eprintln!("backup workspace cleanup failed: {error}");
        }
    }
}

fn relative_path(value: &str) -> Result<PathBuf> {
    let path = Path::new(value);
    if path.as_os_str().is_empty()
        || path.components().count() > 12
        || !path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(BackendError::new(
            "invalid_backup_path",
            "备份包含不安全的相对路径",
        ));
    }
    Ok(path.to_path_buf())
}

fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn hash_file(path: &Path) -> Result<(String, u64)> {
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut total = 0_u64;
    let mut buffer = [0_u8; 65536];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if total > MAX_FILE_BYTES {
            return Err(BackendError::new(
                "backup_file_too_large",
                "单个备份文件超过 50 MB 上限",
            ));
        }
        hash.update(&buffer[..read]);
    }
    Ok((format!("{:x}", hash.finalize()), total))
}

fn file_entry(path: String, source: &Path) -> Result<FileEntry> {
    relative_path(&path)?;
    let (sha256, bytes) = hash_file(source)?;
    Ok(FileEntry {
        path,
        sha256,
        bytes,
    })
}

/// 缺失文件按产品约定"只报告不替代"：跳过并记录，不阻断备份。
/// 内容漂移（文件实际哈希 ≠ 库内记录，zip 内 stem 将与 entry.sha 错位、
/// 导入侧强制 stem==sha 必然拒收）同样按缺失处理。
/// 返回 (实际存在的条目, 缺失的相对路径, 内容漂移的相对路径)。
// 75#2：行清单改从快照连接读取（T1 一致性）——原先在活连接重查，快照后
// 并发清理删行会使文件既不进 files 也不进 missing_files，恢复方得到无
// 披露的「有行无文件」库；快照连接对材料/插件/产物行与打包内容同源
fn collect_files(
    state: &LearningState,
    snapshot_conn: &Connection,
) -> Result<(Vec<FileEntry>, Vec<String>, Vec<String>)> {
    let root = state
        .workspace_path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let mut entries = Vec::new();
    let mut missing = Vec::new();
    let mut drifted = Vec::new();
    let mut statement = snapshot_conn
        .prepare("SELECT sha256, kind FROM materials WHERE sha256 IS NOT NULL ORDER BY id")?;
    let materials = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    for (sha256, kind) in materials {
        if !valid_hash(&sha256)
            || kind.is_empty()
            || kind.len() > 12
            || !kind.bytes().all(|byte| byte.is_ascii_alphanumeric())
        {
            return Err(BackendError::new(
                "invalid_material_path",
                "资料原件路径不符合应用约定",
            ));
        }
        let kind = kind.to_ascii_lowercase();
        let relative = format!("materials/originals/{sha256}.{kind}");
        let source = root
            .join("materials/originals")
            .join(format!("{sha256}.{kind}"));
        match fs::metadata(&source) {
            Ok(_) => {
                let entry = file_entry(relative.clone(), &source)?;
                // 57#2：实际内容哈希 ≠ 库内记录（即相对路径 stem）时，若照常
                // 打包，导入侧 stem==sha 强校验会整单拒收——按缺失处理并单列
                if entry.sha256 != sha256 {
                    drifted.push(relative);
                } else {
                    entries.push(entry);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => missing.push(relative),
            Err(error) => return Err(error.into()),
        }
    }
    let mut statement = snapshot_conn.prepare("SELECT id FROM plugins ORDER BY id")?;
    let ids = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    for id in ids {
        let relative = format!("plugins/{id}/manifest.json");
        let source = root.join(format!("plugins/{id}/manifest.json"));
        let content = match fs::read_to_string(&source) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing.push(relative);
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        plugins::validate_manifest_content(&content)?;
        let manifest: Value = serde_json::from_str(&content)?;
        if manifest.get("id").and_then(Value::as_str) != Some(&id) {
            return Err(BackendError::new(
                "plugin_manifest_mismatch",
                "插件清单标识与记录不一致",
            ));
        }
        entries.push(file_entry(relative, &source)?);
    }
    let mut statement =
        snapshot_conn.prepare("SELECT session_id, path FROM agent_artifacts ORDER BY id")?;
    let artifacts = statement
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    for (session, path) in artifacts {
        let relative = relative_path(&path)?;
        if !matches!(
            relative.extension().and_then(|value| value.to_str()),
            Some("json" | "md" | "txt")
        ) {
            return Err(BackendError::new(
                "invalid_artifact_path",
                "备份产物类型不受支持",
            ));
        }
        let directory = format!("agent-workspaces/{session}/scratch");
        let source = root.join(&directory).join(relative);
        let relative_name = format!("{directory}/{path}");
        match fs::metadata(&source) {
            Ok(_) => entries.push(file_entry(relative_name, &source)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing.push(relative_name)
            }
            Err(error) => return Err(error.into()),
        }
    }
    let unique = entries
        .iter()
        .map(|entry| entry.path.clone())
        .collect::<BTreeSet<_>>();
    if unique.len() != entries.len() {
        return Err(BackendError::new(
            "duplicate_backup_path",
            "备份存在重复文件路径",
        ));
    }
    Ok((entries, missing, drifted))
}

fn write_archive_file(
    writer: &mut zip::ZipWriter<impl std::io::Write + std::io::Seek>,
    path: &str,
    bytes: &[u8],
) -> Result<()> {
    writer.start_file(
        path,
        zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated),
    )?;
    writer.write_all(bytes)?;
    Ok(())
}

pub fn export<R: Runtime>(
    app: &AppHandle<R>,
    store: &Store,
    state: &LearningState,
    destination: &Path,
) -> Result<BackupResult> {
    if !destination
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case("dtbackup"))
    {
        return Err(BackendError::new(
            "invalid_backup_destination",
            "全量备份必须使用 .dtbackup 扩展名",
        ));
    }
    let workspace = Workspace::new(&state.workspace_path())?;
    crate::backend::practice::bank::cleanup_pending(&store.conn)?;
    let snapshot = workspace.path.join("state.db");
    let path = snapshot.to_string_lossy().to_string();
    store.conn.execute("VACUUM INTO ?1", params![path])?;
    {
        let snapshot_connection = Connection::open(&snapshot)?;
        if let Some(user_id) = super::super::security::principal_id() {
            // 137#6：只读用途连接补 busy_timeout 对齐主连接口径（导出期间
            // 主库可能有并发写锁窗）
            let accounts = Connection::open(state.database_path())?;
            let _ = accounts.busy_timeout(std::time::Duration::from_secs(10));
            let (name, role, active, created_at, updated_at, last_login_at): (String, String, bool, String, String, Option<String>) = accounts.query_row(
                "SELECT display_name, role, active, created_at, updated_at, last_login_at FROM local_users WHERE id = ?1 AND deleted_at IS NULL",
                params![user_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?)),
            )?;
            snapshot_connection.execute(
                "INSERT OR REPLACE INTO local_users (id, display_name, role, active, created_at, updated_at, last_login_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![user_id, name, role, active, created_at, updated_at, last_login_at],
            )?;
            let mut statement = accounts
                .prepare("SELECT resource, item_limit FROM security_quotas WHERE user_id = ?1")?;
            // P-097：工作区库是从根账户库复制来的（含其他账户的配额副本）——
            // 备份只携带当前用户的配额上限，导入侧据此确定归属账户并写回
            // 根账户库；留着多账户副本会让归属无法判定
            snapshot_connection.execute(
                "DELETE FROM security_quotas WHERE user_id <> ?1",
                params![user_id],
            )?;
            let quotas = statement
                .query_map(params![user_id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            drop(statement);
            for (resource, limit) in quotas {
                snapshot_connection.execute("INSERT OR REPLACE INTO security_quotas (user_id, resource, item_limit) VALUES (?1, ?2, ?3)", params![user_id, resource, limit])?;
            }
        }
        snapshot_connection.execute_batch(
            "PRAGMA secure_delete = ON;
             DELETE FROM auth_sessions;
             DELETE FROM access_tokens;
             DELETE FROM share_index;
             VACUUM;",
        )?;
    }
    let database_bytes = fs::read(&snapshot)?;
    if database_bytes.len() as u64 > MAX_DATABASE_BYTES {
        return Err(BackendError::new(
            "backup_database_too_large",
            "数据库快照超过 512 MB 上限",
        ));
    }
    let database = FileEntry {
        path: "state.db".into(),
        sha256: format!("{:x}", Sha256::digest(&database_bytes)),
        bytes: database_bytes.len() as u64,
    };
    let snapshot = Connection::open_with_flags(&snapshot, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let (files, missing_files, drifted_files) = collect_files(state, &snapshot)?;
    let mut tables = BTreeMap::new();
    for table in TABLES {
        let count = snapshot.query_row(&format!("SELECT COUNT(*) FROM \"{table}\""), [], |row| {
            row.get::<_, i64>(0)
        })? as u64;
        tables.insert((*table).into(), count);
    }
    let manifest = Manifest {
        format: "deep-tutor-backup".into(),
        version: 3,
        created_at: OffsetDateTime::now_utc().format(&Rfc3339)?,
        tables,
        database,
        files,
        // 57#3：缺失（含漂移按缺失处理）随档案携带，恢复方可显式提示
        missing_files: missing_files
            .iter()
            .chain(drifted_files.iter())
            .cloned()
            .collect(),
    };
    // P-021：导出侧对齐读侧上限——清单 1 MiB 与归档条目数 20,002 的检查
    // 原先只在读侧存在，文件条目累积到数千条时导出全程成功、日后预演与
    // 导入双双被拒（错误文案指向「条目」而非清单本身），备份在本应用内
    // 永远无法恢复。超限时导出即失败并说明原因，不产出读不回的备份
    let manifest_json = serde_json::to_string(&manifest)?;
    ensure_export_limits(manifest_json.len(), manifest.files.len())?;
    let mut bytes = Vec::new();
    {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut bytes));
        write_archive_file(&mut writer, "manifest.json", manifest_json.as_bytes())?;
        write_archive_file(&mut writer, "state.db", &database_bytes)?;
        for file in &manifest.files {
            let source = state
                .workspace_path()
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(&file.path);
            let bytes = fs::read(&source)?;
            if bytes.len() as u64 != file.bytes
                || format!("{:x}", Sha256::digest(&bytes)) != file.sha256
            {
                return Err(BackendError::new(
                    "backup_file_changed",
                    "备份期间原件发生变化，未生成不完整备份",
                ));
            }
            write_archive_file(&mut writer, &format!("files/{}", file.path), &bytes)?;
        }
        writer.finish()?;
    }
    if bytes.len() as u64 > MAX_BACKUP_BYTES {
        return Err(BackendError::new("backup_too_large", "备份超过 2 GB 上限"));
    }
    materials::atomic_export(destination, &bytes)?;
    let sha256 = format!("{:x}", Sha256::digest(&bytes));
    let event = Store::event(
        &store.conn,
        "backup.exported",
        json!({"format": "deep-tutor-backup", "version": 3, "bytes": bytes.len(), "files": manifest.files.len(), "missingFiles": missing_files, "driftedFiles": drifted_files, "sha256": sha256}),
    )?;
    emit(app, &event);
    Ok(BackupResult {
        bytes: bytes.len() as u64,
        sha256,
        files: manifest.files.len(),
        records: manifest.tables.values().sum(),
        missing_files,
        drifted_files,
    })
}

/// P-021：导出侧的清单与条目数上限——与读侧同一组常量。导出即校验，
/// 避免产出「写得出、读不回」的备份（读侧按 1 MiB 清单与 20002 条归档
/// 拒收，导出侧原先无对应检查）。
pub(crate) fn ensure_export_limits(manifest_bytes: usize, file_count: usize) -> Result<()> {
    if manifest_bytes > MAX_MANIFEST_BYTES {
        return Err(BackendError::new(
            "backup_manifest_too_large",
            "备份清单超过 1 MB 上限（随档文件条目过多），本应用无法恢复该备份；请先清理资料原件与插件产物后再导出",
        ));
    }
    if file_count > MAX_ARCHIVE_FILES {
        return Err(BackendError::new(
            "backup_too_many_files",
            &format!(
                "备份随档文件条目超过 {} 条上限，本应用无法恢复该备份；请先清理资料原件与插件产物后再导出",
                MAX_ARCHIVE_FILES
            ),
        ));
    }
    Ok(())
}

pub(crate) struct OpenBackup {
    pub manifest: Manifest,
    pub database: PathBuf,
    pub workspace: Workspace,
    archive: ZipArchive<fs::File>,
}

fn read_bounded(reader: &mut impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut limited = reader.take(limit + 1);
    limited.read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(BackendError::new(
            "backup_entry_too_large",
            "备份条目超过允许大小",
        ));
    }
    Ok(bytes)
}

pub(crate) fn open(path: &Path, state: &LearningState) -> Result<OpenBackup> {
    if !path
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case("dtbackup"))
    {
        return Err(BackendError::new(
            "invalid_backup_file",
            "请选择 .dtbackup 全量备份",
        ));
    }
    let size = fs::metadata(path)?.len();
    if size > MAX_BACKUP_BYTES {
        return Err(BackendError::new("backup_too_large", "备份超过 2 GB 上限"));
    }
    // 86#4：导入侧的 ZipError 就地映射 invalid_backup——原先经全局
    // From<ZipError> 落到 export_failed「无法生成有效的压缩归档」，
    // 用户拿到与场景相反的导出侧文案，误导排障方向
    let file = fs::File::open(path)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|_| BackendError::new("invalid_backup", "备份文件损坏或不是有效的归档"))?;
    if archive.len() < 2 || archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err(BackendError::new("invalid_backup", "备份归档条目数量无效"));
    }
    let manifest: Manifest = serde_json::from_slice(&read_bounded(
        &mut archive
            .by_name("manifest.json")
            .map_err(|_| BackendError::new("invalid_backup", "备份缺少清单条目"))?,
        MAX_MANIFEST_BYTES as u64,
    )?)
    .map_err(|_| BackendError::new("invalid_backup_manifest", "备份清单格式无效"))?;
    if manifest.format != "deep-tutor-backup" || manifest.version != 3 {
        return Err(BackendError::new(
            "unsupported_backup",
            "仅支持第三版 Deep Tutor 全量备份",
        ));
    }
    // 表清单允许是当前 TABLES 的子集（旧版本备份缺新表可导入），
    // 但不允许包含未知表（新版本备份在旧应用中导入给出明确版本错误而非"损坏"）（08#9）
    let current_tables = TABLES.iter().copied().collect::<BTreeSet<_>>();
    if manifest.database.path != "state.db"
        || manifest.database.bytes > MAX_DATABASE_BYTES
        || !valid_hash(&manifest.database.sha256)
        || manifest
            .tables
            .keys()
            .map(String::as_str)
            .any(|table| !current_tables.contains(table))
    {
        return Err(BackendError::new(
            "invalid_backup_manifest",
            "备份数据库或表清单无效（如为更新版本创建的备份，请先升级应用）",
        ));
    }
    let workspace = Workspace::new(&state.workspace_path())?;
    let bytes = read_bounded(&mut archive.by_name("state.db")?, MAX_DATABASE_BYTES)?;
    if bytes.len() as u64 != manifest.database.bytes
        || format!("{:x}", Sha256::digest(&bytes)) != manifest.database.sha256
    {
        return Err(BackendError::new(
            "backup_checksum_mismatch",
            "备份数据库校验失败",
        ));
    }
    fs::write(workspace.path.join("state.db"), bytes)?;
    let connection = Connection::open_with_flags(
        workspace.path.join("state.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    connection.execute("PRAGMA query_only = ON", [])?;
    let integrity: String = connection.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if integrity != "ok" {
        return Err(BackendError::new(
            "invalid_backup_database",
            "备份数据库完整性检查失败",
        ));
    }
    let foreign_errors =
        connection.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get::<_, i64>(0)
        })?;
    if foreign_errors != 0 {
        return Err(BackendError::new(
            "invalid_backup_references",
            "备份包含失效的外键引用",
        ));
    }
    let mut statement = connection.prepare(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
    )?;
    let names = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    if names.iter().any(|name| !TABLES.contains(&name.as_str())) {
        return Err(BackendError::new(
            "unsupported_backup_schema",
            "备份包含不支持的数据表",
        ));
    }
    for table in TABLES {
        // 旧版本备份可能整表缺失（后续版本新增的表）：无清单记录即跳过计数校验
        let Some(expected) = manifest.tables.get(*table) else {
            continue;
        };
        let count =
            connection.query_row(&format!("SELECT COUNT(*) FROM \"{table}\""), [], |row| {
                row.get::<_, i64>(0)
            })? as u64;
        if expected != &count {
            return Err(BackendError::new(
                "backup_manifest_mismatch",
                "备份表计数与数据库不一致",
            ));
        }
    }
    let mut paths = BTreeSet::new();
    for file in &manifest.files {
        relative_path(&file.path)?;
        if !valid_hash(&file.sha256) || file.bytes > MAX_FILE_BYTES || !paths.insert(&file.path) {
            return Err(BackendError::new(
                "invalid_backup_file_entry",
                "备份文件路径、大小或哈希无效",
            ));
        }
        let bytes = read_bounded(
            &mut archive.by_name(&format!("files/{}", file.path))?,
            MAX_FILE_BYTES,
        )?;
        if bytes.len() as u64 != file.bytes
            || format!("{:x}", Sha256::digest(&bytes)) != file.sha256
        {
            return Err(BackendError::new(
                "backup_checksum_mismatch",
                "备份原件内容校验失败",
            ));
        }
    }
    Ok(OpenBackup {
        manifest,
        database: workspace.path.join("state.db"),
        workspace,
        archive,
    })
}

impl OpenBackup {
    pub fn preview(&self) -> Result<BackupPreview> {
        let connection =
            Connection::open_with_flags(&self.database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let mut statement =
            connection.prepare("SELECT namespace, COUNT(*) FROM kv GROUP BY namespace")?;
        let collections = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as u64))
            })?
            .collect::<std::result::Result<BTreeMap<_, _>, _>>()?;
        Ok(BackupPreview {
            format: self.manifest.format.clone(),
            version: self.manifest.version,
            created_at: self.manifest.created_at.clone(),
            table_counts: self.manifest.tables.clone(),
            collection_counts: collections,
            files: self.manifest.files.len(),
            file_bytes: self.manifest.files.iter().map(|file| file.bytes).sum(),
            database_bytes: self.manifest.database.bytes,
            append_only: true,
            warnings: Vec::new(),
        })
    }

    pub fn read_file(&mut self, entry: &FileEntry) -> Result<Vec<u8>> {
        let bytes = read_bounded(
            &mut self.archive.by_name(&format!("files/{}", entry.path))?,
            MAX_FILE_BYTES,
        )?;
        if bytes.len() as u64 != entry.bytes
            || format!("{:x}", Sha256::digest(&bytes)) != entry.sha256
        {
            return Err(BackendError::new(
                "backup_checksum_mismatch",
                "备份文件内容校验失败",
            ));
        }
        Ok(bytes)
    }
}
