use super::super::error::{BackendError, Result};
use super::super::learning::LearningState;
use super::super::store::Store;
use super::super::{materials, plugins};
use super::archive::{FileEntry, OpenBackup, TABLES};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde_json::Value;
use sha2::Digest;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
struct Column {
    name: String,
    kind: String,
    primary: bool,
}

type Row = BTreeMap<String, Value>;
type IdMap = HashMap<&'static str, HashMap<String, Value>>;

struct Transfer {
    tables: BTreeMap<&'static str, Vec<Row>>,
    schemas: BTreeMap<&'static str, Vec<Column>>,
    maps: IdMap,
    reused: HashSet<String>,
    plugin_manifests: HashMap<String, String>,
    counts: BTreeMap<String, u64>,
    /// 99#6：悬挂引用 lenient 降级的跳行说明（异常库态下备份仍可导入）
    warnings: Vec<String>,
}

fn key(value: &Value) -> Result<String> {
    serde_json::to_string(value).map_err(Into::into)
}

/// 66#3/62#10：key() 是 JSON 编码（字符串带引号）——用户消息里剥引号原样展示
fn plain_key(key: &str) -> &str {
    key.strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(key)
}

/// 66#3/62#10：SQLite 表名到用户可见中文域名——导入错误/警告不再向用户
/// 暴露内部 schema 结构
fn table_label(table: &str) -> &str {
    if table.starts_with("agent_") {
        return "Agent 会话数据";
    }
    if table.starts_with("community_") {
        return "学习社区数据";
    }
    if table.starts_with("provider_") {
        return "模型请求记录";
    }
    if table.starts_with("learning_") {
        return "学习方案数据";
    }
    if table.starts_with("practice_") {
        return "练习与测评数据";
    }
    if table.starts_with("review_") {
        return "复习计划数据";
    }
    if table.starts_with("knowledge_") {
        return "Wiki 问答数据";
    }
    if table.starts_with("focus_") {
        return "专注记录";
    }
    if table.starts_with("sync_") {
        return "同步配置";
    }
    if table.starts_with("auth_") {
        return "账户安全数据";
    }
    match table {
        "materials" | "material_jobs" | "material_text" => "资料数据",
        "kv" => "任务与笔记集合",
        "plugins" | "plugin_deliveries" => "插件数据",
        "events" => "事件记录",
        "shared_plans" => "分享快照",
        "study_checkins" => "学习打卡",
        _ => "应用数据",
    }
}

fn invalid_record() -> BackendError {
    BackendError::new(
        "invalid_backup_record",
        "备份记录类型、标识或内容不符合当前结构",
    )
}

fn read_value(row: &rusqlite::Row<'_>, index: usize, kind: &str) -> rusqlite::Result<Value> {
    use rusqlite::types::ValueRef;
    Ok(match row.get_ref(index)? {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(value) => Value::from(value),
        ValueRef::Real(value) => Value::from(value),
        ValueRef::Text(value) => Value::String(
            std::str::from_utf8(value)
                .map_err(|_| {
                    rusqlite::Error::InvalidColumnType(
                        index,
                        "invalid UTF-8".into(),
                        rusqlite::types::Type::Text,
                    )
                })?
                .to_owned(),
        ),
        ValueRef::Blob(_) => {
            return Err(rusqlite::Error::InvalidColumnType(
                index,
                kind.into(),
                rusqlite::types::Type::Blob,
            ))
        }
    })
}

fn schema(conn: &Connection, table: &str) -> Result<Vec<Column>> {
    let mut statement = conn.prepare(&format!("PRAGMA table_info(\"{table}\")"))?;
    let rows = statement
        .query_map([], |row| {
            Ok(Column {
                name: row.get(1)?,
                kind: row.get::<_, String>(2)?.to_ascii_uppercase(),
                primary: row.get::<_, i64>(5)? > 0,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    // 85#1：列名白名单校验——列名会经 format!("\"{}\"", ...) 拼进对活库执行
    // 的 SQL，恶意备份可用含双引号的列名（SQLite 标识符合法）闭合标识符注入
    // 单条 SQL（改写 base_url 窃取凭据等）；自有 schema 列名全符合
    // ^[A-Za-z0-9_]+$，不合法即拒绝整单导入
    for column in &rows {
        if column.name.is_empty()
            || !column
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err(BackendError::new(
                "invalid_backup_schema",
                "备份包含不允许的列名，已拒绝导入",
            ));
        }
    }
    Ok(rows)
}

fn read_tables(source: &Connection, target: &Connection) -> Result<Transfer> {
    let mut tables = BTreeMap::new();
    let mut schemas = BTreeMap::new();
    for table in TABLES {
        let columns = schema(target, table)?;
        let source_columns = schema(source, table)?;
        if !source_columns.is_empty() {
            let target_names = columns
                .iter()
                .map(|column| &column.name)
                .collect::<BTreeSet<_>>();
            let source_names = source_columns
                .iter()
                .map(|column| &column.name)
                .collect::<BTreeSet<_>>();
            // 允许旧版本备份缺少后续新增列（缺列走默认值）；
            // 备份出现当前未知列说明它来自更新版本，给出明确版本错误（08#9）
            let unknown = source_names
                .difference(&target_names)
                .copied()
                .collect::<BTreeSet<_>>();
            if !unknown.is_empty() {
                return Err(BackendError::new(
                    "unsupported_backup_schema",
                    "备份表字段来自更新版本的应用，请先升级再导入",
                ));
            }
        }
        if source_columns.is_empty() || super::archive::EXCLUDED_AUTH_TABLES.contains(table) {
            tables.insert(*table, Vec::new());
            schemas.insert(*table, columns);
            continue;
        }
        let mut statement = source.prepare(&format!("SELECT * FROM \"{table}\" ORDER BY rowid"))?;
        let rows = statement
            .query_map([], |row| {
                let mut values = BTreeMap::new();
                for (index, column) in source_columns.iter().enumerate() {
                    values.insert(column.name.clone(), read_value(row, index, &column.kind)?);
                }
                if table == &"focus_sessions" {
                    values.entry("paused_at".into()).or_insert(Value::Null);
                }
                Ok(values)
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(statement);
        tables.insert(*table, rows);
        schemas.insert(*table, columns);
    }
    Ok(Transfer {
        tables,
        schemas,
        maps: IdMap::new(),
        reused: HashSet::new(),
        plugin_manifests: HashMap::new(),
        counts: BTreeMap::new(),
        warnings: Vec::new(),
    })
}

fn primary<'a>(transfer: &'a Transfer, table: &str) -> Option<&'a Column> {
    let columns = transfer.schemas.get(table)?;
    let primary = columns
        .iter()
        .filter(|column| column.primary)
        .collect::<Vec<_>>();
    if primary.len() == 1 {
        primary.first().copied()
    } else {
        None
    }
}

fn sql_value(value: &Value) -> Result<rusqlite::types::Value> {
    match value {
        Value::Null => Ok(rusqlite::types::Value::Null),
        Value::Bool(value) => Ok((*value).into()),
        Value::Number(value) if value.is_i64() || value.is_u64() => {
            Ok(value.as_i64().ok_or_else(invalid_record)?.into())
        }
        Value::Number(value) => Ok(value.as_f64().ok_or_else(invalid_record)?.into()),
        Value::String(value) => Ok(value.clone().into()),
        _ => Err(invalid_record()),
    }
}

fn exists(conn: &Connection, table: &str, column: &str, value: &Value) -> Result<bool> {
    Ok(conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM \"{table}\" WHERE \"{column}\" = ?1)"),
        params![sql_value(value)?],
        |row| row.get(0),
    )?)
}

fn free_text_id(
    conn: &Connection,
    table: &str,
    column: &str,
    allocated: &HashSet<String>,
) -> Result<Value> {
    // 31#46：一次取最大已用号再自增，替代逐号 EXISTS 探测（编号多时 O(n²)）
    let max: i64 = conn.query_row(
        &format!(
            "SELECT COALESCE(MAX(CAST(SUBSTR(\"{column}\", 10) AS INTEGER)), 0) FROM \"{table}\" WHERE \"{column}\" GLOB 'imported-[0-9]*' AND \"{column}\" NOT GLOB 'imported-[0-9]*[^0-9]*'"
        ),
        [],
        |row| row.get(0),
    )?;
    for number in (max + 1).max(1)..1_000_000 {
        let candidate = Value::String(format!("imported-{number}"));
        if !allocated.contains(&key(&candidate)?) {
            return Ok(candidate);
        }
    }
    Err(BackendError::new(
        "backup_id_exhausted",
        "无法分配追加导入标识",
    ))
}

fn prepare_ids(transfer: &mut Transfer, target: &Connection) -> Result<()> {
    for table in TABLES {
        if *table == "kv" {
            continue;
        }
        let Some(primary) = primary(transfer, table).cloned() else {
            continue;
        };
        if reference(table, &primary.name).is_some() {
            continue;
        }
        let mut allocated = HashSet::new();
        let mut rows = std::mem::take(transfer.tables.get_mut(*table).expect("known table"));
        for row in &mut rows {
            let original = row.get(&primary.name).cloned().ok_or_else(invalid_record)?;
            if original.is_null() {
                return Err(invalid_record());
            }
            let original_key = key(&original)?;
            let reuse_key = format!("{table}:{original_key}");
            let mut mapped = original.clone();
            // 31#43：重复导入幂等——provider_requests 的 TEXT 主键冲突原先一律
            // 改写 imported-N，同备份二次导入会复制出重复请求行且 agent-{run}-…
            // 前缀断裂（会话预算 GLOB 聚合失配、历史输出重复计费）。按内容签名
            // 找回目标中已存在的同一逻辑请求，映射到既有 id 交给 global_conflict
            // 跳过；目标同名行内容不同（真正的独立请求）才改写 imported-N
            if *table == "provider_requests" && exists(target, table, &primary.name, &original)? {
                // 34#15：签名补 usage_json 并固定排序——原六字段签名不含请求
                // 内容，两个不同逻辑请求字段全同即被误合并丢行；LIMIT 1 无序
                // 时归并对象不确定。usage_json 随行逐字复制、跨导入稳定，且
                // 重复导入时 profiles 自身会再映射（p1→p2→p3），不能按供应
                // 商比对（会把首次导入行判为不同请求）
                let matched: Option<String> = target
                    .query_row(
                        "SELECT request_id FROM provider_requests WHERE model IS ?1 AND created_at IS ?2 AND finish_reason IS ?3 AND attempts IS ?4 AND latency_ms IS ?5 AND status IS ?6 AND usage_json IS ?7 ORDER BY request_id LIMIT 1",
                        params![
                            row.get("model").map(sql_value).transpose()?,
                            row.get("created_at").map(sql_value).transpose()?,
                            row.get("finish_reason").map(sql_value).transpose()?,
                            row.get("attempts").map(sql_value).transpose()?,
                            row.get("latency_ms").map(sql_value).transpose()?,
                            row.get("status").map(sql_value).transpose()?,
                            row.get("usage_json").map(sql_value).transpose()?,
                        ],
                        |row| row.get(0),
                    )
                    .optional()?;
                if let Some(existing) = matched {
                    mapped = Value::String(existing);
                    transfer.reused.insert(reuse_key.clone());
                }
            }
            if *table == "local_users" {
                // 124#2：同机重复导入/导出者自恢复原先按主键冲突 MAX+1
                // 重映射插入——账号列表（deleted_at IS NULL ORDER BY id）长出
                // 同名自己，每轮导入 +1 行；按 display_name+role 复用已有行
                //（镜像 23#5 quotas 的按原键跳过语义），行内容保留目标侧。
                // 130#5：目标侧同名同角色多于一行的旧版 MAX+1 产物——并入
                // 最低 id 不再静默（引用其 id 的数据会不可见合并），记录
                // warning 供导入报告呈现，交人工核对账号边界
                let display = row.get("display_name").and_then(Value::as_str);
                let role = row.get("role").and_then(Value::as_str);
                if let (Some(display), Some(role)) = (display, role) {
                    let matches: Vec<i64> = {
                        let mut statement = target.prepare(
                            "SELECT id FROM local_users WHERE display_name = ?1 AND role = ?2 ORDER BY id",
                        )?;
                        let rows = statement
                            .query_map(params![display, role], |row| row.get::<_, i64>(0))?;
                        rows.collect::<std::result::Result<Vec<_>, _>>()?
                    };
                    if let Some(id) = matches.first() {
                        if matches.len() > 1 {
                            transfer.warnings.push(format!(
                                "目标库存在 {} 个同名同角色账号（{}·{}），已并入 id={}，请导入后人工核对账号边界",
                                matches.len(),
                                display,
                                role,
                                id
                            ));
                        }
                        mapped = Value::from(*id);
                        transfer.reused.insert(reuse_key.clone());
                    }
                }
            }
            if *table == "materials" {
                // 137#1：列值层防线——敌意备份可携带越界路径成分的 sha256
                //（manifest 层 valid_hash 只覆盖文件条目），导入侧逐行校验，
                // 拒绝整包防止毒行落地后经删除/导出越出工作区
                if let Some(hash) = row.get("sha256").and_then(Value::as_str) {
                    if !hash.is_empty()
                        && (hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
                    {
                        return Err(BackendError::new(
                            "backup_constraint_failed",
                            "备份包含无效的资料哈希（materials.sha256），已拒绝导入",
                        ));
                    }
                }
                if let Some(hash) = row.get("sha256").and_then(Value::as_str) {
                    if let Some(id) = target
                        .query_row(
                            "SELECT id FROM materials WHERE sha256 = ?1",
                            params![hash],
                            |row| row.get::<_, i64>(0),
                        )
                        .optional()?
                    {
                        mapped = Value::from(id);
                        transfer.reused.insert(reuse_key.clone());
                    }
                }
            }
            if *table == "shared_plans" {
                if let Some(hash) = row.get("token_hash").and_then(Value::as_str) {
                    if let Some(id) = target
                        .query_row(
                            "SELECT id FROM shared_plans WHERE token_hash = ?1",
                            params![hash],
                            |row| row.get::<_, i64>(0),
                        )
                        .optional()?
                    {
                        mapped = Value::from(id);
                        transfer.reused.insert(reuse_key.clone());
                    }
                }
            }
            if !transfer.reused.contains(&reuse_key)
                // 25#13：study_checkins 主键是真实业务日期——改写会造出
                // "imported-N" 假日期脏行（按日期等值查询的日历静默漏算），
                // 与 meta 等表一样保留原键、交给 global_conflict 按日期跳过
                && ![
                    "meta",
                    "provider_meta",
                    "revisions",
                    "sync_config",
                    "study_checkins",
                    // 31#44：保留原键，import_rows 的「 · 导入 N」后缀分支才可达
                    "agent_memory",
                    // 155#4：通知 id 形如 review-due-{date} 的确定性键——
                    // 改写 imported-N 会复制重复通知，同 31#43 幂等跳过
                    "notifications",
                ]
                .contains(table)
                && (exists(target, table, &primary.name, &mapped)?
                    || allocated.contains(&key(&mapped)?))
            {
                if primary.kind == "INTEGER" {
                    let mut next = target.query_row(
                        &format!(
                            "SELECT COALESCE(MAX(\"{}\"), 0) + 1 FROM \"{table}\"",
                            primary.name
                        ),
                        [],
                        |row| row.get::<_, i64>(0),
                    )?;
                    while exists(target, table, &primary.name, &Value::from(next))?
                        || allocated.contains(&key(&Value::from(next))?)
                    {
                        next += 1;
                    }
                    mapped = Value::from(next);
                } else {
                    mapped = free_text_id(target, table, &primary.name, &allocated)?;
                }
            }
            allocated.insert(key(&mapped)?);
            transfer
                .maps
                .entry(table)
                .or_default()
                .insert(original_key, mapped.clone());
            row.insert(primary.name.clone(), mapped);
        }
        transfer.tables.insert(table, rows);
    }
    let material_map = transfer.maps.get("materials").cloned().unwrap_or_default();
    let resources = transfer
        .tables
        .get("kv")
        .expect("known table")
        .iter()
        .filter(|row| row.get("namespace").and_then(Value::as_str) == Some("resources"));
    for row in resources {
        let original = row.get("id").cloned().ok_or_else(invalid_record)?;
        let numeric = Value::from(
            original
                .as_str()
                .ok_or_else(invalid_record)?
                .parse::<i64>()
                .map_err(|_| invalid_record())?,
        );
        let mapped = material_map.get(&key(&numeric)?).cloned().ok_or_else(|| {
            BackendError::new("invalid_backup_reference", "资料镜像缺少对应原件记录")
        })?;
        transfer
            .maps
            .entry("kv:resources")
            .or_default()
            .insert(key(&original)?, mapped);
    }
    let mut allocated: HashMap<&str, HashSet<String>> = HashMap::new();
    for row in transfer.tables.get("kv").expect("known table") {
        let namespace = row
            .get("namespace")
            .and_then(Value::as_str)
            .ok_or_else(invalid_record)?;
        if ![
            "tasks",
            "notes",
            "projects",
            "preferences",
            "drafts",
            "resources",
        ]
        .contains(&namespace)
        {
            return Err(invalid_record());
        }
        if namespace == "resources" {
            continue;
        }
        let original = row.get("id").cloned().ok_or_else(invalid_record)?;
        let original_key = key(&original)?;
        let mut mapped = original.clone();
        if namespace != "preferences" {
            let conflict = |value: &Value| -> Result<bool> {
                let id = value
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| value.as_i64().map(|id| id.to_string()))
                    .ok_or_else(invalid_record)?;
                Ok(target.query_row(
                    "SELECT EXISTS(SELECT 1 FROM kv WHERE namespace = ?1 AND id = ?2)",
                    params![namespace, sql_value(value)?],
                    |row| row.get::<_, bool>(0),
                )? || allocated
                    .get(namespace)
                    .is_some_and(|items| items.contains(&id)))
            };
            if conflict(&original)? {
                let mut next = target.query_row(
                    "SELECT COALESCE(MAX(CAST(id AS INTEGER)), 0) + 1 FROM kv WHERE namespace = ?1",
                    params![namespace],
                    |row| row.get::<_, i64>(0),
                )?;
                if namespace == "drafts" {
                    next = target.query_row("SELECT COALESCE(MAX(CAST(substr(id, 19) AS INTEGER)), 0) + 1 FROM kv WHERE namespace = 'drafts'", [], |row| row.get::<_, i64>(0))?;
                }
                loop {
                    let candidate = if namespace == "drafts" {
                        Value::String(format!("deep-tutor-draft-{next}"))
                    } else {
                        Value::from(next)
                    };
                    if !conflict(&candidate)? {
                        mapped = candidate;
                        break;
                    }
                    next += 1;
                }
            }
            let id = mapped
                .as_str()
                .map(str::to_string)
                .or_else(|| mapped.as_i64().map(|id| id.to_string()))
                .ok_or_else(invalid_record)?;
            allocated.entry(namespace).or_default().insert(id);
        }
        transfer
            .maps
            .entry(match namespace {
                "tasks" => "kv:tasks",
                "notes" => "kv:notes",
                "projects" => "kv:projects",
                "drafts" => "kv:drafts",
                _ => "kv:other",
            })
            .or_default()
            .insert(original_key, mapped);
    }
    Ok(())
}

/// 31#2：lenient 模式（events 表）下引用映射不到（invalid_backup_reference）
/// 时返回 None——调用方丢弃该字段继续，历史事件的断链不再炸整单导入
fn map_payload_field(
    value: &Value,
    target: &str,
    maps: &IdMap,
    lenient: bool,
) -> Result<Option<Value>> {
    let mapped = if target == "provider_requests" {
        map_request(value, maps)
    } else {
        map_plain(value, target, maps)
    };
    match mapped {
        Ok(value) => Ok(Some(value)),
        Err(error) if lenient && error.code == "invalid_backup_reference" => Ok(None),
        Err(error) => Err(error),
    }
}

fn map_plain(value: &Value, target: &str, maps: &IdMap) -> Result<Value> {
    let original = if target == "provider_profiles" && value.is_string() {
        let text = value.as_str().unwrap_or_default();
        Value::from(
            text.strip_prefix('p')
                .unwrap_or(text)
                .parse::<i64>()
                .map_err(|_| invalid_record())?,
        )
    } else if target == "learning_plans" && value.is_string() {
        let text = value.as_str().unwrap_or_default();
        if text.is_empty() {
            return Ok(Value::String(String::new()));
        }
        Value::from(
            text.strip_prefix("plan-")
                .unwrap_or(text)
                .parse::<i64>()
                .map_err(|_| invalid_record())?,
        )
    } else if target.starts_with("kv:") && value.is_number() {
        Value::String(value.to_string())
    } else if target == "agent_sessions" && value.is_string() {
        let text = value.as_str().unwrap_or_default();
        Value::from(
            text.strip_prefix("agent-")
                .unwrap_or(text)
                .parse::<i64>()
                .map_err(|_| invalid_record())?,
        )
    } else {
        value.clone()
    };
    let key = key(&original)?;
    let mapped = maps
        .get(target)
        .and_then(|items| items.get(&key))
        .cloned()
        .ok_or_else(|| {
            BackendError::new(
                "invalid_backup_reference",
                &format!(
                    "备份关联目标 {} 缺少记录 {}",
                    table_label(target),
                    plain_key(&key)
                ),
            )
        })?;
    if target == "provider_profiles" && value.is_string() {
        let id = mapped.as_i64().ok_or_else(invalid_record)?;
        Ok(Value::String(
            if value.as_str().unwrap_or_default().starts_with('p') {
                format!("p{id}")
            } else {
                id.to_string()
            },
        ))
    } else if target == "learning_plans" && value.is_string() {
        Ok(Value::String(format!(
            "plan-{}",
            mapped.as_i64().ok_or_else(invalid_record)?
        )))
    } else {
        Ok(mapped)
    }
}

fn reference(table: &str, column: &str) -> Option<&'static str> {
    if table == "provider_profiles" {
        return None;
    }
    // 23#4：主键=外键的三张子表——主键必须随父表映射重写（prepare_ids 因此
    // 跳过对它们的自编号重映射），否则子表按自身 MAX+1 重映射后会挂错父
    // 记录或撞外键
    if column == "material_id" && table == "material_text" {
        return Some("materials");
    }
    if column == "group_id" && table == "community_group_members" {
        return Some("community_groups");
    }
    if column == "room_id" && table == "community_reservations" {
        return Some("community_rooms");
    }
    if column == "provider_id" {
        return Some("provider_profiles");
    }
    // 34#7：会话外键随导入重映射——31#1 把分支误加进 JSON 载荷键映射
    // （camelCase 域，INTEGER 列永不经过），列重映射路径的 reference() 反而无
    // 分支，源会话 id 原样入库造成归属错乱/漏计
    if column == "agent_session_id" && table == "provider_requests" {
        return Some("agent_sessions");
    }
    if column == "target_plan_id" || column == "attribution_plan_id" {
        return Some("learning_plans");
    }
    if table == "learning_mastery_observations" && column == "answer_id" {
        return Some("practice_answers");
    }
    if column == "item_id"
        && [
            "practice_bank_item_nodes",
            "practice_bank_difficulty_log",
            "practice_bank_minhash_bands",
        ]
        .contains(&table)
    {
        return Some("practice_bank_items");
    }
    if column == "duplicate_of" || column == "variant_of_item_id" {
        return Some("practice_bank_items");
    }
    if column == "source_id" && table == "practice_bank_items" {
        return Some("practice_bank_sources");
    }
    if column == "plan_id" && table != "learning_plans" {
        return Some("learning_plans");
    }
    if [
        "request_id",
        "grader_request_id",
        "current_request_id",
        "upstream_request_id",
    ]
    .contains(&column)
        && !["provider_requests", "provider_route_runs"].contains(&table)
    {
        return Some("provider_requests");
    }
    match column {
        "project_id" => Some("kv:projects"),
        "note_id" => Some("kv:notes"),
        "task_id" => Some("kv:tasks"),
        "tool_call_id" => Some("agent_tool_calls"),
        "mastered_question_id" => Some("practice_questions"),
        "variant_of" if ["practice_questions", "practice_sets"].contains(&table) => {
            Some(if table == "practice_questions" {
                "practice_questions"
            } else {
                "practice_sets"
            })
        }
        _ => None,
    }
}

fn foreign_keys(conn: &Connection, table: &str) -> Result<Vec<(String, &'static str)>> {
    let mut statement = conn.prepare(&format!("PRAGMA foreign_key_list(\"{table}\")"))?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(3)?, row.get::<_, String>(2)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    rows.into_iter()
        .filter(|(column, _)| !(table == "practice_bank_item_nodes" && column == "node_key"))
        .map(|(column, target)| {
            let target = TABLES
                .iter()
                .copied()
                .find(|name| *name == target)
                .ok_or_else(|| {
                    BackendError::new("unsupported_backup_schema", "备份外键目标不受支持")
                })?;
            Ok((column, target))
        })
        .collect()
}

fn order(transfer: &Transfer, target: &Connection) -> Result<Vec<&'static str>> {
    let mut dependencies = BTreeMap::new();
    for table in TABLES {
        let mut required = foreign_keys(target, table)?
            .into_iter()
            .map(|(_, target)| target)
            .collect::<BTreeSet<_>>();
        for column in transfer.schemas.get(*table).expect("known schema") {
            if let Some(parent) = reference(table, &column.name) {
                required.insert(parent);
            }
        }
        required.remove(*table);
        dependencies.insert(*table, required);
    }
    let mut remaining = TABLES.iter().copied().collect::<BTreeSet<_>>();
    let mut ordered = Vec::new();
    while !remaining.is_empty() {
        let next = remaining.iter().copied().find(|table| {
            dependencies[*table]
                .iter()
                .all(|dependency| !remaining.contains(dependency))
        });
        let Some(next) = next else {
            return Err(BackendError::new(
                "invalid_backup_references",
                "备份依赖关系存在无法解析的循环",
            ));
        };
        ordered.push(next);
        remaining.remove(next);
    }
    Ok(ordered)
}

fn map_request(value: &Value, maps: &IdMap) -> Result<Value> {
    map_plain(value, "provider_requests", maps).or_else(|error| {
        if error.code == "invalid_backup_reference" {
            map_plain(value, "provider_route_runs", maps)
        } else {
            Err(error)
        }
    })
}

fn rewrite_json(value: &mut Value, table: &str, maps: &IdMap) -> Result<()> {
    match value {
        Value::Array(items) => {
            for item in items {
                rewrite_json(item, table, maps)?;
            }
        }
        Value::Object(object) => {
            let keys = object.keys().cloned().collect::<Vec<_>>();
            for name in keys {
                let target = match name.as_str() {
                    "materialId" | "materialIds" => Some("materials"),
                    "planId" | "targetPlanId" | "originPlanId" => Some("learning_plans"),
                    "itemId" if table == "learning_knowledge_snapshots" => {
                        Some("practice_bank_items")
                    }
                    "itemId" | "itemIds" | "bankItemId" | "bankItemIds"
                        if table.starts_with("event:practice.bank_") =>
                    {
                        Some("practice_bank_items")
                    }
                    "sourceId" if table.starts_with("event:practice.bank_") => {
                        Some("practice_bank_sources")
                    }
                    "fromPlanId" if table.starts_with("event:taxonomy.") => Some("learning_plans"),
                    "adjustmentId" if table.starts_with("event:taxonomy.") => {
                        Some("learning_knowledge_adjustments")
                    }
                    "snapshotId" if table.starts_with("event:taxonomy.") => {
                        Some("learning_knowledge_snapshots")
                    }
                    "providerId"
                    | "aggregateProviderIds"
                    | "aggregateDefault"
                    | "failover"
                    | "activeProvider" => Some("provider_profiles"),
                    "requestId" | "upstreamRequestId" | "graderRequestId" => {
                        Some("provider_requests")
                    }
                    "setId" | "examId" => Some("practice_sets"),
                    "questionId" => Some("practice_questions"),
                    "answerId" => Some("practice_answers"),
                    "historyId" => Some("review_history"),
                    "cardId" => Some("review_cards"),
                    "projectId" => Some("kv:projects"),
                    "taskId" => Some("kv:tasks"),
                    "noteId" => Some("kv:notes"),
                    "userId" => Some("local_users"),
                    // 31#2：focus.* 事件的 sessionId 是 focus_sessions.id——原二分
                    // 把它指到 knowledge_sessions，用过专注但没用过 Wiki 的备份
                    // 整单报「缺少记录」不可导入
                    "sessionId" if table.starts_with("event:focus.") => Some("focus_sessions"),
                    "sessionId" if !table.starts_with("event:security.") => Some(
                        if table.starts_with("agent_") || table.starts_with("event:agent.") {
                            "agent_sessions"
                        } else {
                            "knowledge_sessions"
                        },
                    ),
                    // 31#8：主键=外键的两张练习子表——主键随题目映射重写，
                    // 否则按本表自编号后撞「缺少记录」整单失败或静默挂错题
                    "question_id"
                        if table == "practice_mistakes" || table == "practice_bookmarks" =>
                    {
                        Some("practice_questions")
                    }
                    "runId" => Some("agent_runs"),
                    "toolCallId" => Some("agent_tool_calls"),
                    "postId" => Some("community_posts"),
                    "replyId" => Some("community_replies"),
                    "groupId" => Some("community_groups"),
                    "roomId" => Some("community_rooms"),
                    "reminderId" => Some("community_reminders"),
                    "artifactId" => Some("agent_artifacts"),
                    "approvalId" => Some("agent_approvals"),
                    "shareId" => Some("shared_plans"),
                    "pluginId" => Some("plugins"),
                    "eventId" => Some("events"),
                    "jobId" if table == "event:plan.proactive_updated" => Some("proactive_jobs"),
                    "jobId" => Some("material_jobs"),
                    _ => None,
                };
                if name == "snapshot" {
                    // 34#14：events 是历史事实流——snapshot 引用的资料可能已被
                    // 删除（先删资料后导出），实体表仍严格、事件载荷丢条目降级
                    let lenient_snapshot = table.starts_with("event:");
                    let mut removed = false;
                    if let Some(sources) = object.get_mut(&name).and_then(Value::as_array_mut) {
                        let mut next = Vec::new();
                        for source in sources.iter() {
                            if let Some(id) = source.get("id").cloned() {
                                match map_plain(&id, "materials", maps) {
                                    Ok(mapped) => {
                                        let mut source = source.clone();
                                        source["id"] = mapped;
                                        next.push(source);
                                    }
                                    Err(error)
                                        if lenient_snapshot
                                            && error.code == "invalid_backup_reference" =>
                                    {
                                        removed = true;
                                    }
                                    Err(error) => return Err(error),
                                }
                            } else {
                                next.push(source.clone());
                            }
                        }
                        *sources = next;
                    }
                    if removed {
                        object.remove(&name);
                    }
                }
                if name == "tool_calls_json" {
                    continue;
                }
                if let Some(target) = target {
                    // 31#2：events 是历史事实流——payload 引用的行可能早已删除
                    //（任务/笔记删除后的残留事件）。映射不到时丢弃该字段而不是
                    // 让整单导入失败；实体表的外键列仍走严格路径
                    let lenient = table.starts_with("event:");
                    let existing = object.get(&name).cloned();
                    if let Some(item) = existing {
                        if item.is_array() {
                            let mut next = Vec::new();
                            for entry in item.as_array().expect("array") {
                                if let Some(value) =
                                    map_payload_field(entry, target, maps, lenient)?
                                {
                                    next.push(value);
                                }
                            }
                            object.insert(name.clone(), Value::Array(next));
                        } else if !item.is_null() {
                            match map_payload_field(&item, target, maps, lenient)? {
                                Some(value) => {
                                    object.insert(name.clone(), value);
                                }
                                None => {
                                    object.remove(&name);
                                }
                            }
                        }
                    }
                } else if let Some(item) = object.get_mut(&name) {
                    rewrite_json(item, table, maps)?;
                }
            }
            // 34#14：toolCalls 内嵌 call id 随 agent_tool_calls 重映射——原先
            // 只对实体表生效，provider.chat_completed 等事件载荷里的 id 保持
            // 源侧值形成悬挂；事件表按 31#2 口径 lenient（映射不到丢该条调用）
            if table == "provider_requests"
                || table == "agent_messages"
                || table.starts_with("event:")
            {
                let lenient_calls = table.starts_with("event:");
                if let Some(calls) = object.get_mut("toolCalls").and_then(Value::as_array_mut) {
                    let mut next = Vec::new();
                    for call in calls.iter() {
                        match call
                            .get("id")
                            .cloned()
                            .map(|id| map_plain(&id, "agent_tool_calls", maps))
                        {
                            Some(Ok(mapped)) => {
                                let mut call = call.clone();
                                call["id"] = mapped;
                                next.push(call);
                            }
                            Some(Err(error))
                                if lenient_calls && error.code == "invalid_backup_reference" => {}
                            Some(Err(error)) => return Err(error),
                            None => next.push(call.clone()),
                        }
                    }
                    *calls = next;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn rewrite_json_field(row: &mut Row, table: &str, column: &str, maps: &IdMap) -> Result<()> {
    if matches!(row.get(column), Some(Value::Null) | None) {
        return Ok(());
    }
    let text = row
        .get(column)
        .and_then(Value::as_str)
        .ok_or_else(invalid_record)?;
    let mut value: Value = serde_json::from_str(text).map_err(|_| invalid_record())?;
    // 57#1：tool_calls_json 的数组元素键是 "id"（不在键表，34#14 的
    // toolCalls 特判也匹配不上）——跨工作区撞键时 agent_tool_calls 行已
    // 重映射，消息内嵌声明必须同步改写，否则会话视图按源 id 配对到目标库
    // 无关的工具调用行
    if column == "tool_calls_json" {
        if let Some(calls) = value.as_array_mut() {
            for call in calls.iter_mut() {
                if let Some(id) = call.get("id").cloned() {
                    let mapped = map_plain(&id, "agent_tool_calls", maps)?;
                    call["id"] = mapped;
                }
            }
        }
    }
    if table == "events" {
        let kind = row.get("kind").and_then(Value::as_str).unwrap_or_default();
        rewrite_json(&mut value, &format!("event:{kind}"), maps)?;
    } else {
        rewrite_json(&mut value, table, maps)?;
    }
    row.insert(column.into(), Value::String(serde_json::to_string(&value)?));
    Ok(())
}

fn transform(
    transfer: &mut Transfer,
    table: &str,
    row: &mut Row,
    target: &Connection,
) -> Result<()> {
    if table == "events" {
        rewrite_json_field(row, table, "payload", &transfer.maps)?;
    }
    if table == "provider_requests" {
        let structured = row
            .get("output")
            .and_then(Value::as_str)
            .is_some_and(|text| {
                let text = text.trim_start();
                (text.starts_with('{') || text.starts_with('['))
                    && serde_json::from_str::<Value>(text).is_ok()
            });
        if structured {
            rewrite_json_field(row, table, "output", &transfer.maps)?;
        }
    }
    if table == "plugins" {
        if let Some(id) = row.get("id").and_then(Value::as_str) {
            let content = transfer.plugin_manifests.get(id).cloned().ok_or_else(|| {
                BackendError::new("invalid_backup_reference", "插件记录缺少声明式清单")
            })?;
            row.insert("manifest_json".into(), Value::String(content));
        }
    }
    if table == "provider_meta" {
        let key = row.get("key").and_then(Value::as_str).unwrap_or_default();
        if key == "active_provider" {
            let value = row.get("value").cloned().ok_or_else(invalid_record)?;
            row.insert(
                "value".into(),
                map_plain(&value, "provider_profiles", &transfer.maps)?,
            );
        } else if key == "routing_settings" {
            rewrite_json_field(row, table, "value", &transfer.maps)?;
        }
    }
    if table == "learning_node_evidence" {
        if let Some(key) = row.get("evidence_key").and_then(Value::as_str) {
            let (prefix, old, parent) = if let Some(old) = key.strip_prefix("practice-answer-") {
                ("practice-answer-", old, "practice_answers")
            } else if let Some(old) = key.strip_prefix("review-history-") {
                ("review-history-", old, "review_history")
            } else {
                ("", "", "")
            };
            if !old.is_empty() {
                let mapped = map_plain(
                    &Value::from(old.parse::<i64>().map_err(|_| invalid_record())?),
                    parent,
                    &transfer.maps,
                )?;
                row.insert(
                    "evidence_key".into(),
                    Value::String(format!(
                        "{prefix}{}",
                        mapped.as_i64().ok_or_else(invalid_record)?
                    )),
                );
            }
        }
    }
    let mut mapped_columns = BTreeSet::new();
    for column in transfer.schemas.get(table).expect("known schema") {
        if column.name.ends_with("_json")
            && !(table == "plugins" && column.name == "manifest_json")
            && !(table == "learning_report_snapshots" && column.name == "payload_json")
        {
            rewrite_json_field(row, table, &column.name, &transfer.maps)?;
        }
        if let Some(parent) = reference(table, &column.name) {
            if matches!(row.get(&column.name), Some(Value::Null) | None) {
                continue;
            }
            let value = row.get(&column.name).cloned().ok_or_else(invalid_record)?;
            if value == Value::String(String::new()) {
                continue;
            }
            match map_plain(&value, parent, &transfer.maps) {
                Ok(mapped) => {
                    row.insert(column.name.clone(), mapped);
                }
                Err(error)
                    if parent == "provider_requests"
                        && error.code == "invalid_backup_reference" =>
                {
                    match map_plain(&value, "provider_route_runs", &transfer.maps) {
                        Ok(mapped) => {
                            row.insert(column.name.clone(), mapped);
                        }
                        // 99#6：审计型父表悬挂返回专用码供调用方 lenient 跳行
                        Err(fallback) if fallback.code == "invalid_backup_reference" => {
                            // 102#1：用户内容表的请求列（方案步骤/讲义单元/问答
                            // 会话/练习/项目版本/agent run）仅审计引用不承载
                            // 内容——vacuum 裁掉 provider_requests 后导出的
                            // 备份原先整行跳过，恢复后静默丢七类用户内容行；
                            // 置空该列保留行，维护域子表行仍按 lenient 跳行
                            if user_content_request_holder(table) {
                                transfer.warnings.push(format!(
                                    "{}一行的模型请求记录不在备份中（请求列仅审计引用，已置空保留该行）",
                                    table_label(table)
                                ));
                                row.insert(column.name.clone(), Value::Null);
                            } else {
                                return Err(BackendError::new(
                                    "pruned_backup_reference",
                                    &error.message,
                                ));
                            }
                        }
                        Err(fallback) => return Err(fallback),
                    }
                }
                // P-094：社区互评帖的 project_id 悬挂（项目删除后残留）——
                // 帖子正文与回复是用户内容，跳行会让 community_replies 的
                // post_id 撞外键并使整单导入失败；置空该列保留帖子与回复，
                // 只解除指向已不存在项目的关联
                Err(error)
                    if table == "community_posts"
                        && parent == "kv:projects"
                        && error.code == "invalid_backup_reference" =>
                {
                    transfer.warnings.push(format!(
                        "{}一行关联的项目不在备份中（已解除项目关联，帖子保留）",
                        table_label(table)
                    ));
                    row.insert(column.name.clone(), Value::Null);
                    row.insert("project_title".into(), Value::Null);
                }
                // 99#6：父表属维护裁剪域（runs 1000 / requests 20000 / events
                // 90d 窗口异构）时，异常库态的单侧悬挂按跳行降级；用户内容型
                // 父表（方案/资料/笔记等）断链仍整单拒绝
                Err(error)
                    if lenient_backup_parent(table, parent)
                        && error.code == "invalid_backup_reference" =>
                {
                    return Err(BackendError::new("pruned_backup_reference", &error.message));
                }
                Err(error) => return Err(error),
            }
            mapped_columns.insert(column.name.clone());
        }
    }
    for (column, parent) in foreign_keys(target, table)? {
        if mapped_columns.contains(&column) || matches!(row.get(&column), Some(Value::Null) | None)
        {
            continue;
        }
        let value = row.get(&column).cloned().ok_or_else(invalid_record)?;
        match map_plain(&value, parent, &transfer.maps) {
            Ok(mapped) => {
                row.insert(column, mapped);
            }
            // 99#6：审计型父表悬挂 lenient 跳行（同引用列分支）
            Err(error)
                if lenient_backup_parent(table, parent)
                    && error.code == "invalid_backup_reference" =>
            {
                return Err(BackendError::new("pruned_backup_reference", &error.message));
            }
            Err(error) => return Err(error),
        }
    }
    if table == "learning_mastery_observations" {
        let raw = row
            .get("details_json")
            .and_then(Value::as_str)
            .unwrap_or("{}");
        let mut details: Value = serde_json::from_str(raw)?;
        if details["snapshotKey"]
            .as_str()
            .is_some_and(|key| key.starts_with("practice_question_nodes:"))
        {
            let question = row
                .get("question_id")
                .and_then(Value::as_i64)
                .ok_or_else(invalid_record)?;
            let plan = row
                .get("target_plan_id")
                .and_then(Value::as_i64)
                .ok_or_else(invalid_record)?;
            let node = row
                .get("node_key")
                .and_then(Value::as_str)
                .ok_or_else(invalid_record)?;
            details["snapshotKey"] =
                Value::String(format!("practice_question_nodes:{question}:{plan}:{node}"));
            row.insert(
                "details_json".into(),
                Value::String(serde_json::to_string(&details)?),
            );
        }
    }
    Ok(())
}

fn insert_row(tx: &Connection, table: &str, schema: &[Column], row: &Row) -> Result<()> {
    // 57#4：源行缺列时从列清单剔除——省略的列由 SQLite 取列默认值；原先
    // 对缺列显式插 NULL 不触发 DEFAULT，NOT NULL 列在旧版本备份上必然
    // backup_constraint_failed（与 :100「缺列走默认值」注释不符）
    let present: Vec<&Column> = schema
        .iter()
        .filter(|column| row.get(&column.name).is_some())
        .collect();
    if present.is_empty() {
        return Ok(());
    }
    let names = present
        .iter()
        .map(|column| format!("\"{}\"", column.name))
        .collect::<Vec<_>>()
        .join(",");
    let placeholders = (1..=present.len())
        .map(|index| format!("?{index}"))
        .collect::<Vec<_>>()
        .join(",");
    let values = present
        .iter()
        .map(|column| sql_value(row.get(&column.name).expect("filtered present")))
        .collect::<Result<Vec<_>>>()?;
    tx.execute(
        &format!("INSERT INTO \"{table}\" ({names}) VALUES ({placeholders})"),
        params_from_iter(values),
    )
    .map_err(|_| {
        // 29#3：不向用户透出 rusqlite 的 SQL 内部结构（"UNIQUE constraint
        // failed: …"），错误码 + 表名已足够定位
        BackendError::new(
            "backup_constraint_failed",
            &format!(
                "备份{}未通过当前数据库约束，未导入任何记录",
                table_label(table)
            ),
        )
    })?;
    Ok(())
}

fn import_kv(transfer: &mut Transfer, tx: &Connection) -> Result<()> {
    let rows = transfer.tables.get("kv").cloned().unwrap_or_default();
    for row in rows {
        let namespace = row
            .get("namespace")
            .and_then(Value::as_str)
            .ok_or_else(invalid_record)?;
        if namespace == "resources" {
            continue;
        }
        let original = Value::String(
            row.get("id")
                .and_then(Value::as_str)
                .ok_or_else(invalid_record)?
                .into(),
        );
        let group = match namespace {
            "tasks" => "kv:tasks",
            "notes" => "kv:notes",
            "projects" => "kv:projects",
            "drafts" => "kv:drafts",
            _ => "kv:other",
        };
        let key = key(&original)?;
        let mapped = transfer
            .maps
            .get(group)
            .and_then(|map| map.get(&key))
            .cloned()
            .ok_or_else(invalid_record)?;
        let id = mapped
            .as_str()
            .map(str::to_string)
            .or_else(|| mapped.as_i64().map(|id| id.to_string()))
            .ok_or_else(invalid_record)?;
        let mut data: Value = serde_json::from_str(
            row.get("data")
                .and_then(Value::as_str)
                .ok_or_else(invalid_record)?,
        )
        .map_err(|_| invalid_record())?;
        if ["tasks", "notes", "projects"].contains(&namespace) {
            data["id"] = Value::from(id.parse::<i64>().map_err(|_| invalid_record())?);
            super::super::store::validate_collection(namespace, &Value::Array(vec![data.clone()]))?;
        } else if namespace == "drafts" {
            super::super::store::validate_draft(&data)?;
        } else if namespace == "preferences" {
            if id != "current" {
                return Err(invalid_record());
            }
            let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM kv WHERE namespace = 'preferences' AND id = 'current')", [], |row| row.get(0))?;
            if exists {
                continue;
            }
            super::super::store::validate_preferences(&data)?;
        }
        Store::insert_json(tx, namespace, &id, &data)?;
        Store::next_revision(tx, namespace)?;
        *transfer.counts.entry(namespace.into()).or_default() += 1;
    }
    Ok(())
}

fn global_conflict(tx: &Connection, table: &str, row: &Row) -> Result<bool> {
    // 23#5：security_quotas 是复合主键 (user_id, resource)，prepare_ids 不做
    // 主键重映射——登录用户重复恢复自己的备份时按原键整体跳过，不再撞
    // UNIQUE 导致整单回滚
    if table == "security_quotas" {
        let user = row
            .get("user_id")
            .and_then(Value::as_i64)
            .ok_or_else(invalid_record)?;
        let resource = row
            .get("resource")
            .and_then(Value::as_str)
            .ok_or_else(invalid_record)?
            .to_string();
        let occupied: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM security_quotas WHERE user_id = ?1 AND resource = ?2)",
            params![user, resource],
            |row| row.get(0),
        )?;
        return Ok(occupied);
    }
    // 31#8：主键=外键的练习子表按题目键跳过（题目已映射为目标 id，
    // 目标已有该题的错题/收藏即先前导入过，保留目标侧行）
    if table == "practice_mistakes" || table == "practice_bookmarks" {
        let question = row.get("question_id").ok_or_else(invalid_record)?;
        return exists(tx, table, "question_id", question);
    }
    // 31#43：同一 request_id 已存在 = 同一逻辑请求（追加导入幂等跳过）
    if table == "provider_requests" {
        let request = row
            .get("request_id")
            .and_then(Value::as_str)
            .ok_or_else(invalid_record)?;
        return exists(tx, table, "request_id", &Value::String(request.into()));
    }
    // 124#2：prepare_ids 按 display_name+role 把备份账号映射到既有行——
    // 映射后主键即目标已有 id，按主键跳过插入；未命中的行已被重映射到
    // 空闲 id，此处恒 false 正常插入（镜像 23#5 的按原键跳过语义）
    if table == "local_users" {
        let id = row.get("id").ok_or_else(invalid_record)?;
        return exists(tx, table, "id", id);
    }
    let key = match table {
        "meta" | "provider_meta" => "key",
        "revisions" => "namespace",
        "sync_config" => "id",
        "study_checkins" => "date",
        // 155#4：同 id 通知 = 同一业务通知（确定性日期键），跳过保幂等
        "notifications" => "id",
        _ => return Ok(false),
    };
    let value = row.get(key).ok_or_else(invalid_record)?;
    exists(tx, table, key, value)
}

/// 99#6：维护裁剪域的审计型父表——异常库态下单侧悬挂按 lenient 降级
/// 155#1-#3：kv 父表（tasks/projects）悬挂按「表 × 父表」收窄降级——
/// 旧版导出的备份在删除侧 GC 落地前已携带悬挂行（focus_sessions/
/// adoptions/排期表），导入整单拒绝使历史备份不可恢复；跳行降级并计入
/// backupImportWarnings。仅这四张表收窄，其余 kv 引用断链仍整单拒绝
fn lenient_backup_parent(table: &str, parent: &str) -> bool {
    matches!(
        parent,
        "provider_requests" | "provider_route_runs" | "events"
    ) || (matches!(
        table,
        "focus_sessions"
            | "learning_plan_adoptions"
            | "learning_plan_schedule_tasks"
            | "learning_node_tasks"
    ) && (parent == "kv:tasks" || parent == "kv:projects"))
}

/// 102#1：携带请求列（request_id/grader_request_id/current_request_id）的
/// 用户内容表——这些列仅审计引用不承载内容，悬挂时置空保留行而非跳行
fn user_content_request_holder(table: &str) -> bool {
    matches!(
        table,
        "learning_plan_steps"
            | "learning_lecture_units"
            | "knowledge_sessions"
            | "practice_sets"
            | "practice_answers"
            | "project_versions"
            | "agent_runs"
    )
}

/// P-097：备份携带的配额上限的恢复计划。配额上限属账户数据——执行侧
/// （store::ensure_quota_in_tx 走 account_path）与安全面板都读根账户库；
/// 导入原先把 security_quotas 行写进工作区库，成了无人读取的死副本，
/// 恢复后自定义上限不生效。这里解析备份里的配额行与本机账户，导入完成
/// 后写回根账户库的当前账户行。
enum QuotaRestore {
    /// 备份未携带配额上限——无需处理
    Skip,
    /// 备份携带了配额上限但未能确定归属账户（降级为导入警告）
    Unresolved(String),
    /// 可写回根账户库的配额行
    Apply {
        user_id: i64,
        /// 本机尚无该资源、或本机仍是出厂默认上限——导入后写入备份携带的上限
        rows: Vec<(String, i64)>,
        /// 本机已自定义过上限——保留本机当前值，不被备份覆盖
        preserved: Vec<String>,
    },
}

/// 根账户库连接——配额上限与账号行的真源（security 域的 store 同路径）
fn account_connection(state: &LearningState) -> Result<Connection> {
    let path = state.database_path();
    if !path.exists() {
        return Err(BackendError::new(
            "account_store_unavailable",
            "账户库不存在，无法恢复配额上限",
        ));
    }
    let connection = Connection::open(path)?;
    let _ = connection.busy_timeout(std::time::Duration::from_secs(10));
    Ok(connection)
}

fn account_has_user(connection: &Connection, user_id: i64) -> bool {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM local_users WHERE id = ?1)",
            params![user_id],
            |row| row.get(0),
        )
        .unwrap_or(false)
}

/// 本机唯一未删除的账户——本机只有一名账户时，备份携带的配额上限落到
/// 该账户上（当前会话账户缺失时的兜底）
fn account_single_user(connection: &Connection) -> Option<i64> {
    let mut statement = connection
        .prepare("SELECT id FROM local_users WHERE deleted_at IS NULL ORDER BY id")
        .ok()?;
    let ids = statement
        .query_map([], |row| row.get::<_, i64>(0))
        .ok()?
        .collect::<std::result::Result<Vec<_>, _>>()
        .ok()?;
    match ids.as_slice() {
        [only] => Some(*only),
        _ => None,
    }
}

/// P-097：解析备份携带的配额行与本机目标账户
fn plan_account_quotas(state: &LearningState, transfer: &Transfer) -> Result<QuotaRestore> {
    let rows = transfer
        .tables
        .get("security_quotas")
        .cloned()
        .unwrap_or_default();
    if rows.is_empty() {
        return Ok(QuotaRestore::Skip);
    }
    let mut users: BTreeSet<i64> = BTreeSet::new();
    for row in &rows {
        if let Some(user) = row.get("user_id").and_then(Value::as_i64) {
            users.insert(user);
        }
    }
    if users.is_empty() {
        return Ok(QuotaRestore::Unresolved("备份的配额行缺少账户标识".into()));
    }
    // 源侧账户：导出侧只注入当前用户的配额行；工作区库是从根账户库
    // 复制来的（含其他账户的旧副本），多出用户时不猜——按备份内账号行
    // 取交集后仍不唯一即放弃
    let source_user = if users.len() == 1 {
        *users.iter().next().expect("非空集合")
    } else {
        let backup_users: BTreeSet<i64> = transfer
            .tables
            .get("local_users")
            .map(|items| {
                items
                    .iter()
                    .filter_map(|row| row.get("id").and_then(Value::as_i64))
                    .collect()
            })
            .unwrap_or_default();
        let candidates: Vec<i64> = users.intersection(&backup_users).copied().collect();
        match candidates.as_slice() {
            [only] => *only,
            _ => {
                return Ok(QuotaRestore::Unresolved(
                    "备份含多个账户的配额行，未能确定归属账户".into(),
                ))
            }
        }
    };
    let mut limits: BTreeMap<String, i64> = BTreeMap::new();
    for row in &rows {
        if row.get("user_id").and_then(Value::as_i64) != Some(source_user) {
            continue;
        }
        let Some(resource) = row.get("resource").and_then(Value::as_str) else {
            continue;
        };
        let Some(limit) = row.get("item_limit").and_then(Value::as_i64) else {
            continue;
        };
        if resource.is_empty() || limit <= 0 {
            continue;
        }
        limits.insert(resource.to_string(), limit);
    }
    if limits.is_empty() {
        return Ok(QuotaRestore::Unresolved("备份的配额行没有有效上限".into()));
    }
    let account = account_connection(state)?;
    // 目标侧账户：本机当前会话账户优先，其次本机唯一账户
    let user_id = super::super::security::principal_id()
        .filter(|id| account_has_user(&account, *id))
        .or_else(|| account_single_user(&account));
    let Some(user_id) = user_id else {
        return Ok(QuotaRestore::Unresolved(
            "本机没有可对应的账户，配额上限未随备份恢复".into(),
        ));
    };
    // P-097 返工：区分「本机仍是出厂默认上限的行」与「用户已自定义的行」——
    // 默认行由备份携带的上限替换（恢复用户在新机上自定义的值，也是 P-097
    // 的原意），已自定义的行保留本机当前值，不被旧备份静默放宽
    let current: BTreeMap<String, i64> = {
        let mut statement = account
            .prepare("SELECT resource, item_limit FROM security_quotas WHERE user_id = ?1")?;
        let mapped = statement.query_map(params![user_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        let mut collected = BTreeMap::new();
        for row in mapped {
            let (resource, limit) = row?;
            collected.insert(resource, limit);
        }
        collected
    };
    let mut rows = Vec::new();
    let mut preserved = Vec::new();
    for (resource, limit) in limits {
        match current.get(&resource) {
            // 本机已是备份携带的上限——无需写入
            Some(existing) if *existing == limit => continue,
            // 本机已自定义（与出厂默认值不同）——保留本机当前值
            Some(existing)
                if Some(*existing) != super::super::security::default_quota(&resource) =>
            {
                preserved.push(resource);
            }
            _ => rows.push((resource, limit)),
        }
    }
    Ok(QuotaRestore::Apply {
        user_id,
        rows,
        preserved,
    })
}

/// P-097：把备份携带的配额上限写回根账户库的当前账户行——写进工作区库
/// 只是死副本，导入后自定义上限不生效
fn apply_account_quotas(state: &LearningState, transfer: &mut Transfer) -> Result<()> {
    match plan_account_quotas(state, transfer)? {
        QuotaRestore::Skip => Ok(()),
        QuotaRestore::Unresolved(reason) => {
            transfer
                .warnings
                .push(format!("配额上限未随备份恢复：{reason}"));
            Ok(())
        }
        QuotaRestore::Apply {
            user_id,
            rows,
            preserved,
        } => {
            if !preserved.is_empty() {
                transfer.warnings.push(format!(
                    "本机已自定义 {} 项配额上限，保留当前设置，未随备份覆盖",
                    preserved.len()
                ));
            }
            let account = account_connection(state)?;
            let tx = account.unchecked_transaction()?;
            let mut applied = 0u64;
            for (resource, limit) in &rows {
                // 只写 rows 内的资源——本机已自定义的资源不在其中（见
                // plan_account_quotas）；同键已存在时按备份携带的上限更新
                // （本机该行仍是出厂默认值，属于恢复用户自定义值的场景）
                let changed = tx.execute(
                    "INSERT INTO security_quotas (user_id, resource, item_limit) VALUES (?1, ?2, ?3)
                     ON CONFLICT(user_id, resource) DO UPDATE SET item_limit = excluded.item_limit",
                    params![user_id, resource, limit],
                )?;
                applied += changed as u64;
            }
            tx.commit()?;
            if applied > 0 {
                transfer
                    .warnings
                    .push(format!("已把备份中的 {applied} 项配额上限恢复到本机账户"));
            }
            *transfer
                .counts
                .entry("security_quotas".to_string())
                .or_default() += applied;
            Ok(())
        }
    }
}

fn import_rows(transfer: &mut Transfer, tx: &Connection, ordered: &[&'static str]) -> Result<()> {
    // 31#46：一次性构建「按哈希复用目标已有资料」的目标 id 集合——原先
    // 每行资料在 transform 后对 IdMap 线性反查（O(n²)）
    let reused_material_targets: HashSet<String> = transfer
        .maps
        .get("materials")
        .map(|map| {
            map.iter()
                .filter(|(source, _)| transfer.reused.contains(&format!("materials:{source}")))
                .filter_map(|(_, mapped)| key(mapped).ok())
                .collect()
        })
        .unwrap_or_default();
    // P-004：清单缺失（导出时未随档携带）的插件——源 id 集合，用于跳过
    // 其子表行；plugin_manifests 的键是重映射后的插件 id
    let skipped_plugin_sources: HashSet<String> = transfer
        .maps
        .get("plugins")
        .map(|map| {
            map.iter()
                .filter(|(_, mapped)| {
                    mapped
                        .as_str()
                        .is_some_and(|id| !transfer.plugin_manifests.contains_key(id))
                })
                .map(|(source, _)| source.clone())
                .collect()
        })
        .unwrap_or_default();
    import_kv(transfer, tx)?;
    for table in ordered {
        if *table == "kv" {
            continue;
        }
        // P-097：security_quotas 属账户数据——配额上限的执行侧
        // （store::ensure_quota_in_tx 走 account_path）与安全面板都读根
        // 账户库，写进工作区库只是无人读取的死副本（恢复后自定义上限不
        // 生效）。该表改由导入完成后写回根账户库的当前账户行
        // （见 apply_account_quotas）。
        if *table == "security_quotas" {
            continue;
        }
        let mut rows = transfer.tables.get(*table).cloned().unwrap_or_default();
        for row in &mut rows {
            if global_conflict(tx, table, row)? {
                continue;
            }
            // P-004：导出时缺失的插件清单不会随档携带——原先整单
            // invalid_backup_reference 使唯一一份「导出成功」的备份既不能
            // 预演也不能导入。按缺失处理：跳过该插件记录并计入警告，
            // 其余数据照常恢复
            if *table == "plugins" {
                if let Some(id) = row.get("id").and_then(Value::as_str) {
                    if !transfer.plugin_manifests.contains_key(id) {
                        let name = row
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or(id)
                            .to_string();
                        transfer.warnings.push(format!(
                            "插件「{name}」的清单文件未随备份携带，已跳过该插件记录"
                        ));
                        continue;
                    }
                }
            }
            // P-004：被跳过的插件其子表（订阅/投递/重载）一并跳过——
            // 子表外键指向插件行，插件不落库时子表整单被拒
            if matches!(
                *table,
                "plugin_subscriptions" | "plugin_deliveries" | "plugin_reloads"
            ) {
                if let Some(plugin_id) = row.get("plugin_id").and_then(Value::as_str) {
                    if skipped_plugin_sources.contains(&key(&Value::from(plugin_id))?) {
                        continue;
                    }
                }
            }
            if table == &"agent_memory" {
                let original = row
                    .get("key")
                    .and_then(Value::as_str)
                    .ok_or_else(invalid_record)?
                    .to_string();
                if exists(tx, table, "key", &Value::String(original.clone()))? {
                    // 81#1：改写键被占时递增序号直到空闲——原先后缀取备份内
                    // 行数（同一备份恒定），第 2 次导入改写出 X，第 3 次对同一
                    // 原键又改写出完全相同的 X 撞 TEXT 主键，整单回滚且报错
                    // 文案与真实原因不符
                    let mut suffix = transfer.maps.get("agent_memory").map_or(0, HashMap::len) + 1;
                    loop {
                        let candidate = format!("{original} · 导入 {suffix}");
                        if !exists(tx, table, "key", &Value::String(candidate.clone()))? {
                            row.insert("key".into(), Value::String(candidate));
                            break;
                        }
                        suffix += 1;
                    }
                }
            }
            if table == &"shared_plans" {
                let hash = row
                    .get("token_hash")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if exists(tx, table, "token_hash", &Value::String(hash.into()))? {
                    continue;
                }
            }
            // 31#9：material_text 的复用判定要在改写前记录源侧资料 id
            // （transform 会改写 material_id；prepare_ids 不改 FK）
            let reused_material_source = if *table == "material_text" {
                row.get("material_id")
                    .map(|value| key(value).map(|key| format!("materials:{key}")))
                    .transpose()?
            } else {
                None
            };
            // 99#6：悬挂引用 lenient 降级——三域保留窗口各异（runs 1000 /
            // requests 20000 / events 90d），异常库态（手工裁剪/外部工具/
            // 历史版本库）下 runs/attempts/requests 之间的引用可能单侧
            // 悬挂，原先整单 invalid_backup_reference 使备份完全不可用、
            // 恢复路径阻断；跳过该行并计入 backupImportWarnings
            if let Err(error) = transform(transfer, table, row, tx) {
                if error.code == "pruned_backup_reference" {
                    transfer.warnings.push(format!(
                        "{}一行引用了备份中不存在的记录，已跳过该行",
                        table_label(table)
                    ));
                    continue;
                }
                return Err(BackendError::new(
                    &error.code,
                    &format!("处理备份{}时：{}", table_label(table), error.message),
                ));
            }
            // 31#46：资料复用按目标 id 判定（prepare_ids 已把主键改写为映射值）
            if *table == "materials" {
                let id = row
                    .get("id")
                    .map(|value| key(value))
                    .transpose()?
                    .unwrap_or_default();
                if reused_material_targets.contains(&id) {
                    continue;
                }
            }
            // 23#4：material_text 主键随父资料映射——父资料按同哈希复用目标侧
            // 已有记录时，目标侧已持有该资料的解析文本，跳过避免撞主键。
            // 31#9：检查须用 transform 前的源侧 id——reused 集合以源 id 为键，
            // 上方 transform 已把 material_id 改写为目标 id，两侧 id 不一致时
            // （跨设备同文件各自解析）原先必漏检、撞主键整单回滚
            if *table == "material_text" {
                if reused_material_source
                    .as_ref()
                    .is_some_and(|source| transfer.reused.contains(source))
                {
                    continue;
                }
            }
            insert_row(
                tx,
                table,
                transfer.schemas.get(*table).expect("known schema"),
                row,
            )?;
            *transfer.counts.entry((*table).into()).or_default() += 1;
        }
    }
    // 99#1：资料镜像重建移到 materials 表导入之后——原先 import_kv 尾部
    // 执行时 materials 行尚未插入（ordered 循环在其后），镜像只反映目标库
    // 旧资料，导入完成后资料库页缺条目直到任意资料操作触发全量重建才自愈
    materials::sync_resources(tx)?;
    Store::next_revision(tx, "resources")?;
    Ok(())
}

#[derive(Clone)]
struct StagedFile {
    staged: PathBuf,
    target: PathBuf,
}

fn stage_file(workspace: &Path, index: usize, bytes: &[u8]) -> Result<PathBuf> {
    let directory = workspace.join("files");
    fs::create_dir_all(&directory)?;
    let path = directory.join(index.to_string());
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    std::io::Write::write_all(&mut file, bytes)?;
    file.sync_all()?;
    Ok(path)
}

fn target_relative(entry: &FileEntry, maps: &IdMap) -> Result<String> {
    let parts = entry.path.split('/').collect::<Vec<_>>();
    match parts.as_slice() {
        ["materials", "originals", name] => {
            let path = Path::new(name);
            if path.file_stem().and_then(|value| value.to_str()) != Some(entry.sha256.as_str()) {
                return Err(BackendError::new(
                    "invalid_backup_path",
                    "资料文件名与内容哈希不一致",
                ));
            }
            // 165#1：与真实导入共用扩展名真源；zip 仅作旧档案兼容。
            // P-022：白名单外扩展名的落盘名与运维扫描共用同一真源
            // （materials::supported_original_ext / orphan_original_suffix），
            // 否则导入留下的 .orphan- 原件会被运维扫描当成孤儿清理
            let declared = path
                .extension()
                .and_then(|value| value.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            if !super::super::materials::supported_original_ext(&declared) {
                return Ok(format!(
                    "materials/originals/{}.orphan-{}",
                    entry.sha256,
                    super::super::materials::orphan_original_suffix(&declared)
                ));
            }
            Ok(entry.path.clone())
        }
        ["plugins", id, "manifest.json"] => {
            let mapped = map_plain(&Value::String((*id).into()), "plugins", maps)?
                .as_str()
                .ok_or_else(invalid_record)?
                .to_string();
            Ok(format!("plugins/{mapped}/manifest.json"))
        }
        ["agent-workspaces", session, "scratch", path @ ..] if !path.is_empty() => {
            let session = map_plain(
                &Value::from(session.parse::<i64>().map_err(|_| invalid_record())?),
                "agent_sessions",
                maps,
            )?
            .as_i64()
            .ok_or_else(invalid_record)?;
            let relative = path.join("/");
            if !matches!(
                Path::new(&relative)
                    .extension()
                    .and_then(|value| value.to_str()),
                Some("json" | "md" | "txt")
            ) {
                return Err(invalid_record());
            }
            Ok(format!("agent-workspaces/{session}/scratch/{relative}"))
        }
        _ => Err(BackendError::new(
            "invalid_backup_path",
            "备份文件不属于允许的应用目录",
        )),
    }
}

fn stage_files(
    transfer: &mut Transfer,
    backup: &mut OpenBackup,
    root: &Path,
) -> Result<Vec<StagedFile>> {
    let entries = backup.manifest.files.clone();
    let mut staged = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let mut bytes = backup.read_file(entry)?;
        let relative = target_relative(entry, &transfer.maps)?;
        if relative.starts_with("plugins/") {
            let content = String::from_utf8(bytes).map_err(|_| invalid_record())?;
            plugins::validate_manifest_content(&content)?;
            let old_id = entry.path.split('/').nth(1).ok_or_else(invalid_record)?;
            let mut manifest: Value = serde_json::from_str(&content)?;
            if manifest.get("id").and_then(Value::as_str) != Some(old_id) {
                return Err(BackendError::new(
                    "plugin_manifest_mismatch",
                    "插件清单标识与文件路径不一致",
                ));
            }
            let id = relative
                .split('/')
                .nth(1)
                .ok_or_else(invalid_record)?
                .to_string();
            manifest["id"] = Value::String(id.clone());
            let content = serde_json::to_string_pretty(&manifest)?;
            plugins::validate_manifest_content(&content)?;
            transfer.plugin_manifests.insert(id, content.clone());
            bytes = content.into_bytes();
        }
        let target = root.join(&relative);
        if target.exists() {
            if format!("{:x}", sha2::Sha256::digest(fs::read(&target)?))
                != format!("{:x}", sha2::Sha256::digest(&bytes))
            {
                return Err(BackendError::new(
                    "backup_file_conflict",
                    "目标文件已存在且内容不同，未覆盖原文件",
                ));
            }
            continue;
        }
        staged.push(StagedFile {
            staged: stage_file(backup.workspace.path(), index, &bytes)?,
            target,
        });
    }
    Ok(staged)
}

fn install_files(root: &Path, files: &[StagedFile]) -> Result<Vec<PathBuf>> {
    let canonical_root = fs::canonicalize(root)?;
    let mut installed = Vec::new();
    for file in files {
        let parent = file.target.parent().ok_or_else(invalid_record)?;
        fs::create_dir_all(parent)?;
        if !fs::canonicalize(parent)?.starts_with(&canonical_root)
            || fs::symlink_metadata(&file.target)
                .map(|metadata| metadata.file_type().is_symlink())
                .unwrap_or(false)
        {
            return Err(BackendError::new(
                "backup_path_blocked",
                "备份文件目标超出应用目录，已阻止写入",
            ));
        }
        fs::hard_link(&file.staged, &file.target)?;
        installed.push(file.target.clone());
    }
    Ok(installed)
}

/// 13#19：预演与导入共用同一套解析/ID 冲突映射/依赖排序——在回滚的
/// 事务里执行 import_rows，把“库已提交才暴露”的引用断链提前到预览。
/// 不执行 stage_files/install_files（文件安装是导入的副作用，预演不落盘）。
pub fn dry_run(
    backup: &mut OpenBackup,
    store: &Store,
    state: &LearningState,
) -> Result<(BTreeMap<String, u64>, Vec<String>)> {
    let source =
        Connection::open_with_flags(&backup.database, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    source.execute("PRAGMA query_only = ON", [])?;
    let mut transfer = read_tables(&source, &store.conn)?;
    let root = state
        .workspace_path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    // 31#66：IMMEDIATE 与 import 同序——DEFERRED 下预演与真实导入的锁时序
    // 不一致，库状态变化时预演结论可能失真
    let tx = store.write_transaction()?;
    // 25#14：与 import 同步——ID 分配在事务内执行，预演与真实导入的
    // 冲突判定保持同一套时序
    prepare_ids(&mut transfer, &tx)?;
    // stage_files 只写入备份临时工作区（RAII 随 OpenBackup 清理），
    // 目标文件系统仅读校验；插件清单校验也在这里完成。
    // 必须在 prepare_ids 之后：plugins/<id>/manifest.json 的目标路径
    // 要按重映射后的插件 id 落位（提前执行会拿空映射报缺少记录）
    stage_files(&mut transfer, backup, &root)?;
    let ordered = order(&transfer, &tx)?;
    import_rows(&mut transfer, &tx, &ordered)?;
    tx.rollback()?;
    // P-097：预演不写库——只回报将恢复到根账户库的配额项
    // 账户库不可用等错误按导入路径同口径降级为警告——预演整单失败而导入
    // 本身可成功，两条路径口径必须一致
    match plan_account_quotas(state, &transfer) {
        Ok(QuotaRestore::Skip) => {}
        Ok(QuotaRestore::Unresolved(reason)) => transfer
            .warnings
            .push(format!("配额上限未随备份恢复：{reason}")),
        Ok(QuotaRestore::Apply {
            rows, preserved, ..
        }) => {
            if !preserved.is_empty() {
                transfer.warnings.push(format!(
                    "本机已自定义 {} 项配额上限，保留当前设置，未随备份覆盖",
                    preserved.len()
                ));
            }
            if !rows.is_empty() {
                transfer.warnings.push(format!(
                    "导入后将把备份中的 {} 项配额上限恢复到本机账户",
                    rows.len()
                ));
            }
            *transfer
                .counts
                .entry("security_quotas".to_string())
                .or_default() += rows.len() as u64;
        }
        Err(error) => transfer
            .warnings
            .push(format!("配额上限未随备份恢复：{}", error.message)),
    }
    // 102#4：跳行/置空降级警告与导入同口径返回，供预演展示
    Ok((transfer.counts, transfer.warnings))
}

pub fn import(
    backup: &mut OpenBackup,
    store: &Store,
    state: &LearningState,
) -> Result<(BTreeMap<String, u64>, Vec<String>)> {
    let source =
        Connection::open_with_flags(&backup.database, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    source.execute("PRAGMA query_only = ON", [])?;
    let mut transfer = read_tables(&source, &store.conn)?;
    let root = state
        .workspace_path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let mut staged = Vec::new();
    let mut installed = Vec::new();
    let outcome = (|| {
        // 25#14：ID 冲突分配与依赖排序放进 IMMEDIATE 事务——原实现在
        // autocommit 态算 MAX+1 再开事务，窗口内其他连接写入同号 id 时
        // 以 backup_constraint_failed 整单回滚；持写锁后再分配可关闭该窗口
        let tx = rusqlite::Transaction::new_unchecked(
            &store.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        prepare_ids(&mut transfer, &tx)?;
        // stage_files 须在 prepare_ids 之后：插件清单目标路径按重映射后
        // 的插件 id 落位（提前执行会算错插件 id）；staged 只写备份临时
        // 工作区，失败由 OpenBackup RAII 清理
        staged = stage_files(&mut transfer, backup, &root)?;
        let ordered = order(&transfer, &tx)?;
        import_rows(&mut transfer, &tx, &ordered)?;
        installed = install_files(&root, &staged)?;
        tx.commit()?;
        Ok(())
    })();
    if let Err(error) = outcome {
        for path in installed {
            let _ = fs::remove_file(path);
        }
        return Err(error);
    }
    // P-097：工作区数据已恢复，配额上限写回根账户库——失败只降级为导入
    // 警告，不让整单导入报错（数据已在库中，回滚不了也不该回滚）
    if let Err(error) = apply_account_quotas(state, &mut transfer) {
        transfer
            .warnings
            .push(format!("配额上限未随备份恢复：{}", error.message));
    }
    Ok((transfer.counts, transfer.warnings))
}
