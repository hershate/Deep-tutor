use super::{PracticeSetDetail, PracticeState};
use crate::backend::commands::emit;
use crate::backend::error::{BackendError, Result};
use crate::backend::learning;
use crate::backend::store::Store;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;
use tauri::{AppHandle, Runtime};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};

pub const MAX_BANK_ITEMS: i64 = 50_000;
pub const MAX_BANK_BYTES: u64 = 200 * 1024 * 1024;
pub const MAX_IMPORT_ITEMS: usize = 10_000;
pub const DEDUP_THRESHOLD: f64 = 0.70;
const NUM_PERM: usize = 128;
const BANDS: usize = 16;
const ROWS_PER_BAND: usize = 8;

pub fn now() -> Result<String> {
    Ok(OffsetDateTime::now_utc().format(&Rfc3339)?)
}

pub fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS practice_bank_sources (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            url TEXT,
            license TEXT NOT NULL,
            license_url TEXT,
            allowed_use TEXT NOT NULL CHECK(allowed_use IN ('personal','noncommercial','commercial')),
            retrieved_at TEXT NOT NULL,
            sha256 TEXT,
            notes TEXT NOT NULL DEFAULT '',
            mapping_json TEXT NOT NULL DEFAULT '{}'
        );
        CREATE TABLE IF NOT EXISTS practice_bank_items (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            plan_id INTEGER NOT NULL REFERENCES learning_plans(id) ON DELETE CASCADE,
            subject TEXT NOT NULL,
            stage TEXT NOT NULL,
            kind TEXT NOT NULL CHECK(kind IN ('choice','fill','short','essay')),
            prompt TEXT NOT NULL,
            hint TEXT NOT NULL DEFAULT '',
            explanation TEXT NOT NULL DEFAULT '',
            options_json TEXT NOT NULL DEFAULT '[]',
            answer_json TEXT NOT NULL DEFAULT 'null',
            rubric_json TEXT,
            citations_json TEXT NOT NULL DEFAULT '[]',
            difficulty_star INTEGER NOT NULL DEFAULT 3 CHECK(difficulty_star BETWEEN 1 AND 5),
            difficulty_p REAL,
            difficulty_p_source TEXT NOT NULL DEFAULT 'agent_judged' CHECK(difficulty_p_source IN ('external_label','agent_judged','manual')),
            difficulty_ci REAL,
            external_label TEXT,
            irt_a REAL,irt_b REAL,irt_c REAL,
            calibration_n INTEGER NOT NULL DEFAULT 0,
            source_id INTEGER REFERENCES practice_bank_sources(id) ON DELETE RESTRICT,
            source_type TEXT NOT NULL CHECK(source_type IN ('ai_generated','open_bank','material','manual')),
            source_ref TEXT,source_license TEXT,source_hash TEXT,
            review_status TEXT NOT NULL DEFAULT 'draft',
            duplicate_of INTEGER REFERENCES practice_bank_items(id) ON DELETE SET NULL,
            dedup_score REAL,
            pending_since TEXT,
            normalized_hash TEXT NOT NULL,
            minhash_json TEXT NOT NULL DEFAULT '[]',
            valid_until TEXT,
            review_cycle_days INTEGER,
            variant_of_item_id INTEGER REFERENCES practice_bank_items(id) ON DELETE SET NULL,
            created_at TEXT NOT NULL,updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS practice_bank_items_plan ON practice_bank_items(plan_id);
        CREATE INDEX IF NOT EXISTS practice_bank_items_filter ON practice_bank_items(subject,stage,difficulty_star);
        CREATE INDEX IF NOT EXISTS practice_bank_items_pending ON practice_bank_items(review_status,pending_since);
        CREATE INDEX IF NOT EXISTS practice_bank_items_hash ON practice_bank_items(plan_id,normalized_hash);
        CREATE TABLE IF NOT EXISTS practice_bank_item_nodes (
            item_id INTEGER NOT NULL REFERENCES practice_bank_items(id) ON DELETE CASCADE,
            target_plan_id INTEGER NOT NULL REFERENCES learning_plans(id) ON DELETE CASCADE,
            node_key TEXT NOT NULL,
            weight REAL NOT NULL CHECK(weight>0 AND weight<=1),
            raw_weight REAL NOT NULL,
            weight_basis TEXT NOT NULL,
            rank INTEGER NOT NULL,
            role TEXT NOT NULL CHECK(role IN ('core','support')),
            provisional INTEGER NOT NULL DEFAULT 0 CHECK(provisional IN (0,1)),
            relation_source TEXT NOT NULL DEFAULT 'model',
            relation_confidence REAL,
            relation_evidence_json TEXT NOT NULL DEFAULT '{}',
            relation_verified INTEGER NOT NULL DEFAULT 0 CHECK(relation_verified IN (0,1)),
            created_at TEXT NOT NULL,
            PRIMARY KEY(item_id,target_plan_id,node_key)
        );
        CREATE INDEX IF NOT EXISTS practice_bank_item_nodes_target ON practice_bank_item_nodes(target_plan_id,node_key);
        CREATE TABLE IF NOT EXISTS practice_question_nodes (
            question_id INTEGER NOT NULL REFERENCES practice_questions(id) ON DELETE CASCADE,
            target_plan_id INTEGER NOT NULL,
            node_key TEXT NOT NULL,
            target_path_json TEXT NOT NULL DEFAULT '[]',
            target_archived INTEGER NOT NULL DEFAULT 0 CHECK(target_archived IN (0,1)),
            weight REAL NOT NULL,raw_weight REAL NOT NULL,weight_basis TEXT NOT NULL,
            rank INTEGER NOT NULL,role TEXT NOT NULL,provisional INTEGER NOT NULL DEFAULT 0,
            relation_source TEXT NOT NULL DEFAULT 'legacy',relation_confidence REAL,
            relation_evidence_json TEXT NOT NULL DEFAULT '{}',relation_verified INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(question_id,target_plan_id,node_key)
        );
        CREATE INDEX IF NOT EXISTS practice_question_nodes_target ON practice_question_nodes(target_plan_id,node_key);
        CREATE TABLE IF NOT EXISTS practice_bank_difficulty_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            item_id INTEGER NOT NULL REFERENCES practice_bank_items(id) ON DELETE CASCADE,
            old_p REAL,new_p REAL,old_star INTEGER,new_star INTEGER,
            reason_code TEXT NOT NULL,reason_text TEXT NOT NULL,source_ref TEXT,changed_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS practice_bank_minhash_bands (
            item_id INTEGER NOT NULL REFERENCES practice_bank_items(id) ON DELETE CASCADE,
            band_index INTEGER NOT NULL,band_hash TEXT NOT NULL,
            PRIMARY KEY(item_id,band_index)
        );
        CREATE INDEX IF NOT EXISTS practice_bank_minhash_lookup ON practice_bank_minhash_bands(band_index,band_hash);",
    )?;
    Ok(())
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BankNodeInput {
    pub target_plan_id: Option<String>,
    pub node_key: String,
    pub weight: f64,
    pub role: Option<String>,
    pub provisional: Option<bool>,
    pub relation_source: Option<String>,
    pub relation_confidence: Option<f64>,
    pub relation_verified: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_weight: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weight_basis: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BankItemInput {
    pub plan_id: String,
    pub subject: String,
    pub stage: String,
    pub kind: String,
    pub prompt: String,
    pub hint: Option<String>,
    pub explanation: Option<String>,
    pub options: Option<Value>,
    pub answer: Option<Value>,
    pub rubric: Option<Value>,
    pub citations: Option<Value>,
    pub difficulty_star: Option<i64>,
    pub difficulty_p: Option<f64>,
    pub difficulty_p_source: Option<String>,
    pub external_label: Option<String>,
    pub source_type: Option<String>,
    pub source_ref: Option<String>,
    pub source_license: Option<String>,
    pub nodes: Vec<BankNodeInput>,
    pub valid_until: Option<String>,
    pub review_cycle_days: Option<i64>,
}

fn normalized(value: &str) -> String {
    let mut output = String::new();
    let mut spacing = false;
    for character in value.chars().flat_map(char::to_lowercase) {
        let character = if ('\u{FF01}'..='\u{FF5E}').contains(&character) {
            char::from_u32(character as u32 - 0xFEE0).unwrap_or(character)
        } else {
            character
        };
        if character.is_whitespace() {
            spacing = true;
            continue;
        }
        if spacing && !output.is_empty() {
            output.push(' ');
        }
        spacing = false;
        output.push(character);
    }
    output.trim().to_string()
}

fn shingles(value: &str) -> HashSet<String> {
    let chars = normalized(value).chars().take(5000).collect::<Vec<_>>();
    if chars.len() <= 3 {
        return HashSet::from([chars.into_iter().collect()]);
    }
    chars
        .windows(3)
        .map(|window| window.iter().collect())
        .collect()
}

fn seeded_hash(value: &str, seed: usize) -> u64 {
    let mut hash = 0xcbf29ce484222325u64 ^ (seed as u64).wrapping_mul(0x9e3779b97f4a7c15);
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
        hash ^= hash >> 29;
    }
    hash
}

fn signature(shingles: &HashSet<String>) -> Vec<u64> {
    (0..NUM_PERM)
        .map(|seed| {
            shingles
                .iter()
                .map(|value| seeded_hash(value, seed))
                .min()
                .unwrap_or(u64::MAX)
        })
        .collect()
}

fn jaccard(left: &HashSet<String>, right: &HashSet<String>) -> f64 {
    if left.is_empty() && right.is_empty() {
        return 1.0;
    }
    let intersection = left.intersection(right).count();
    let union = left.union(right).count();
    if union == 0 {
        0.0
    } else {
        intersection as f64 / union as f64
    }
}

fn validate_item(input: &BankItemInput) -> Result<()> {
    if input.prompt.trim().is_empty()
        || input.prompt.len() > 30_000
        || !["choice", "fill", "short", "essay"].contains(&input.kind.as_str())
        || input.subject.len() > 100
        || input.stage.len() > 100
    {
        return Err(BackendError::new(
            "invalid_bank_item",
            "题库题干、题型或学科字段无效",
        ));
    }
    if input.nodes.is_empty() {
        return Err(BackendError::new(
            "knowledge_mapping_required",
            "题库题必须关联至少一个知识点",
        ));
    }
    let options = input.options.clone().unwrap_or_else(|| json!([]));
    if input.kind == "choice" {
        let options = options
            .as_array()
            .ok_or_else(|| BackendError::new("invalid_bank_options", "选择题选项必须是数组"))?;
        let unique: HashSet<String> = options
            .iter()
            .filter_map(Value::as_str)
            .map(normalized)
            .collect();
        if !(2..=6).contains(&options.len())
            || unique.len() != options.len()
            || unique.iter().any(|value| value.is_empty())
        {
            return Err(BackendError::new(
                "invalid_bank_options",
                "选择题须含 2–6 个互不相同选项",
            ));
        }
    }
    Ok(())
}

fn normalized_nodes(
    conn: &Connection,
    plan: i64,
    input: &BankItemInput,
) -> Result<Vec<BankNodeInput>> {
    let sum: f64 = input.nodes.iter().map(|node| node.weight).sum();
    if !sum.is_finite()
        || sum <= 0.0
        || input
            .nodes
            .iter()
            .any(|node| !node.weight.is_finite() || node.weight <= 0.0)
    {
        return Err(BackendError::new(
            "invalid_knowledge_weight",
            "知识点权重必须为正数",
        ));
    }
    let mut nodes = input.nodes.clone();
    let mut keys = HashSet::new();
    for node in &mut nodes {
        let target = node
            .target_plan_id
            .clone()
            .unwrap_or_else(|| format!("plan-{plan}"));
        let target = learning::plan_id(&target)?;
        let exists:bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM learning_knowledge_nodes WHERE plan_id=?1 AND node_key=?2 AND level=3)",params![target,node.node_key],|row|row.get(0))?;
        if !exists || !keys.insert((target, node.node_key.clone())) {
            return Err(BackendError::new(
                "invalid_knowledge_target",
                "目标知识点不存在、不是三级节点或重复",
            ));
        }
        node.target_plan_id = Some(format!("plan-{target}"));
        node.raw_weight = Some(node.weight);
        node.weight_basis = Some(if (sum - 1.0).abs() <= 0.01 {
            "model".into()
        } else {
            "normalized".into()
        });
        node.weight /= sum;
    }
    nodes.sort_by(|left, right| right.weight.total_cmp(&left.weight));
    if nodes
        .first()
        .is_some_and(|node| node.role.as_deref() == Some("support"))
    {
        nodes[0].role = Some("core".into());
    }
    Ok(nodes)
}

pub fn add_item(
    store: &Store,
    conn: &Connection,
    input: &BankItemInput,
    source_id: Option<i64>,
) -> Result<Value> {
    validate_item(input)?;
    let plan = learning::plan_id(&input.plan_id)?;
    let nodes = normalized_nodes(conn, plan, input)?;
    let hash = format!(
        "{:x}",
        Sha256::digest(
            format!(
                "{}:{}:{}",
                input.kind,
                normalized(&input.prompt),
                input.options.clone().unwrap_or_else(|| json!([]))
            )
            .as_bytes()
        )
    );
    if let Some(existing) = conn
        .query_row(
            "SELECT id FROM practice_bank_items WHERE plan_id=?1 AND normalized_hash=?2",
            params![plan, hash],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
    {
        return Ok(json!({"id":existing,"status":"exact_duplicate"}));
    }
    let bytes = serde_json::to_vec(input)?.len() as u64;
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM practice_bank_items", [], |row| {
        row.get(0)
    })?;
    if count >= MAX_BANK_ITEMS {
        return Err(BackendError::new(
            "quota_exceeded_bank_items",
            "题库已达到 50000 条上限",
        ));
    }
    let used_bytes: i64 = conn.query_row(
        "SELECT COALESCE(SUM(length(prompt)+length(hint)+length(explanation)+length(options_json)+length(answer_json)+length(COALESCE(rubric_json,''))+length(citations_json)),0) FROM practice_bank_items",
        [],
        |row| row.get(0),
    )?;
    if u64::try_from(used_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(bytes)
        > MAX_BANK_BYTES
    {
        return Err(BackendError::new(
            "quota_exceeded_bank_bytes",
            "题库正文已达到 200 MiB 上限",
        ));
    }
    store.ensure_quota_in_tx(conn, "practice_bank_items", 1)?;
    store.ensure_quota_in_tx(conn, "practice_bank_bytes", bytes)?;
    let shingle_set = shingles(&input.prompt);
    let signature = signature(&shingle_set);
    let mut candidates = HashMap::<i64, HashSet<String>>::new();
    for band in 0..BANDS {
        let band_hash = format!(
            "{:016x}",
            seeded_hash(
                &format!(
                    "{:?}",
                    &signature[band * ROWS_PER_BAND..(band + 1) * ROWS_PER_BAND]
                ),
                band,
            ),
        );
        let mut statement = conn.prepare("SELECT practice_bank_items.id,practice_bank_items.prompt FROM practice_bank_minhash_bands JOIN practice_bank_items ON practice_bank_items.id=practice_bank_minhash_bands.item_id WHERE band_index=?1 AND band_hash=?2 AND plan_id=?3 AND review_status!='rejected' LIMIT 50")?;
        let rows = statement.query_map(params![band as i64, band_hash, plan], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (id, prompt) = row?;
            candidates.entry(id).or_insert_with(|| shingles(&prompt));
        }
    }
    let candidate = candidates
        .into_iter()
        .map(|(id, set)| (id, jaccard(&shingle_set, &set)))
        .filter(|(_, score)| *score >= DEDUP_THRESHOLD)
        .max_by(|left, right| left.1.total_cmp(&right.1));
    let pending = candidate.is_some();
    let timestamp = now()?;
    let review_status = if pending {
        "pending_dedup"
    } else if input.kind == "choice" || input.kind == "fill" {
        "reviewed_by_program_only"
    } else {
        "draft"
    };
    conn.execute("INSERT INTO practice_bank_items(plan_id,subject,stage,kind,prompt,hint,explanation,options_json,answer_json,rubric_json,citations_json,difficulty_star,difficulty_p,difficulty_p_source,external_label,source_id,source_type,source_ref,source_license,source_hash,review_status,duplicate_of,dedup_score,pending_since,normalized_hash,minhash_json,valid_until,review_cycle_days,created_at,updated_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29,?29)",
        params![plan,input.subject,input.stage,input.kind,input.prompt,input.hint.clone().unwrap_or_default(),input.explanation.clone().unwrap_or_default(),serde_json::to_string(&input.options.clone().unwrap_or_else(||json!([])))?,serde_json::to_string(&input.answer.clone().unwrap_or(Value::Null))?,input.rubric.as_ref().map(serde_json::to_string).transpose()?,serde_json::to_string(&input.citations.clone().unwrap_or_else(||json!([])))?,input.difficulty_star.unwrap_or(3),input.difficulty_p,input.difficulty_p_source.clone().unwrap_or_else(||"agent_judged".into()),input.external_label,source_id,input.source_type.clone().unwrap_or_else(||"manual".into()),input.source_ref,input.source_license,input.source_ref.as_ref().map(|value|format!("{:x}",Sha256::digest(value.as_bytes()))),review_status,candidate.map(|value|value.0),candidate.map(|value|value.1),if pending{Some(timestamp.clone())}else{None},hash,serde_json::to_string(&signature)?,input.valid_until,input.review_cycle_days,timestamp])?;
    let id = conn.last_insert_rowid();
    for (rank, node) in nodes.iter().enumerate() {
        conn.execute("INSERT INTO practice_bank_item_nodes(item_id,target_plan_id,node_key,weight,raw_weight,weight_basis,rank,role,provisional,relation_source,relation_confidence,relation_verified,created_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",params![id,learning::plan_id(node.target_plan_id.as_deref().unwrap())?,node.node_key,node.weight,node.raw_weight.unwrap_or(node.weight),node.weight_basis.clone().unwrap_or_else(||"model".into()),rank as i64+1,node.role.clone().unwrap_or_else(||if rank==0{"core".into()}else{"support".into()}),node.provisional.unwrap_or(false),node.relation_source.clone().unwrap_or_else(||"model".into()),node.relation_confidence,node.relation_verified.unwrap_or(false),timestamp])?;
    }
    for band in 0..BANDS {
        let band_hash = format!(
            "{:016x}",
            seeded_hash(
                &format!(
                    "{:?}",
                    &signature[band * ROWS_PER_BAND..(band + 1) * ROWS_PER_BAND]
                ),
                band,
            ),
        );
        conn.execute(
            "INSERT INTO practice_bank_minhash_bands(item_id,band_index,band_hash) VALUES (?1,?2,?3)",
            params![id, band as i64, band_hash],
        )?;
    }
    Ok(
        json!({"id":id,"status":review_status,"duplicateOf":candidate.map(|value|value.0),"dedupScore":candidate.map(|value|value.1)}),
    )
}

pub fn list(
    state: &PracticeState,
    subject: Option<String>,
    stage: Option<String>,
    difficulty: Option<i64>,
    target_plan_id: Option<String>,
    node_key: Option<String>,
    cursor: Option<i64>,
    limit: Option<i64>,
) -> Result<Value> {
    let store = state.store()?;
    let limit = limit.unwrap_or(50).clamp(1, 200);
    let sql="SELECT id,plan_id,subject,stage,kind,prompt,difficulty_star,difficulty_p,difficulty_p_source,source_type,source_ref,source_license,review_status,duplicate_of,dedup_score,valid_until FROM practice_bank_items WHERE (?1 IS NULL OR subject=?1) AND (?2 IS NULL OR stage=?2) AND (?3 IS NULL OR difficulty_star=?3) AND (?4 IS NULL OR id>?4) AND (?5 IS NULL OR EXISTS(SELECT 1 FROM practice_bank_item_nodes WHERE item_id=practice_bank_items.id AND target_plan_id=?5 AND node_key=?6)) ORDER BY id LIMIT ?7".to_string();
    let target = target_plan_id
        .as_deref()
        .map(learning::plan_id)
        .transpose()?;
    let mut statement = store.conn.prepare(&sql)?;
    let rows=statement.query_map(params![subject,stage,difficulty,cursor,target,node_key,limit+1],|row|Ok(json!({"id":row.get::<_,i64>(0)?,"planId":format!("plan-{}",row.get::<_,i64>(1)?),"subject":row.get::<_,String>(2)?,"stage":row.get::<_,String>(3)?,"kind":row.get::<_,String>(4)?,"prompt":row.get::<_,String>(5)?,"difficultyStar":row.get::<_,i64>(6)?,"difficultyP":row.get::<_,Option<f64>>(7)?,"difficultySource":row.get::<_,String>(8)?,"sourceType":row.get::<_,String>(9)?,"sourceRef":row.get::<_,Option<String>>(10)?,"sourceLicense":row.get::<_,Option<String>>(11)?,"reviewStatus":row.get::<_,String>(12)?,"duplicateOf":row.get::<_,Option<i64>>(13)?,"dedupScore":row.get::<_,Option<f64>>(14)?,"validUntil":row.get::<_,Option<String>>(15)?})))?;
    let mut items = rows.collect::<std::result::Result<Vec<_>, _>>()?;
    let next = if items.len() > limit as usize {
        items.pop().and_then(|item| item["id"].as_i64())
    } else {
        None
    };
    Ok(json!({"items":items,"nextCursor":next}))
}

pub fn cleanup_pending(conn: &Connection) -> Result<Value> {
    let retention: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key='practice.dedup_retention_days'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let days = retention
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|days| [7, 30, 90].contains(days))
        .unwrap_or(30);
    let cutoff = OffsetDateTime::now_utc() - Duration::days(days);
    let cutoff = cutoff.format(&Rfc3339)?;
    let mut statement=conn.prepare("SELECT id,length(prompt)+length(options_json)+length(answer_json) FROM practice_bank_items WHERE review_status='pending_dedup' AND pending_since<?1 ORDER BY pending_since LIMIT 500")?;
    let rows = statement.query_map(params![cutoff], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
    })?;
    let items = rows.collect::<std::result::Result<Vec<_>, _>>()?;
    let mut bytes = 0i64;
    for (id, size) in &items {
        conn.execute(
            "DELETE FROM practice_bank_items WHERE id=?1 AND review_status='pending_dedup'",
            params![id],
        )?;
        bytes += size;
    }
    Ok(json!({"deleted":items.len(),"freedBytes":bytes,"remaining":items.len()==500}))
}

pub fn resolve_all<R: Runtime>(
    app: &AppHandle<R>,
    state: &PracticeState,
    keep: bool,
) -> Result<Value> {
    let store = state.store()?;
    let tx = store.conn.unchecked_transaction()?;
    let count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM practice_bank_items WHERE review_status='pending_dedup'",
        [],
        |row| row.get(0),
    )?;
    if keep {
        tx.execute("UPDATE practice_bank_items SET review_status='reviewed_by_program_only',pending_since=NULL,updated_at=?1 WHERE review_status='pending_dedup'",params![now()?])?;
    } else {
        tx.execute(
            "DELETE FROM practice_bank_items WHERE review_status='pending_dedup'",
            [],
        )?;
    }
    let event = Store::event(
        &tx,
        "practice.bank_dedup_resolved",
        json!({"count":count,"keep":keep}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok(json!({"count":count,"keep":keep}))
}

pub fn create_set<R: Runtime>(
    app: &AppHandle<R>,
    state: &PracticeState,
    plan_id: &str,
    item_ids: Vec<i64>,
    feedback_mode: Option<String>,
) -> Result<PracticeSetDetail> {
    if item_ids.is_empty() || item_ids.len() > 20 {
        return Err(BackendError::new(
            "invalid_practice_count",
            "题库抽题数量须为 1–20 道",
        ));
    }
    let plan = learning::plan_id(plan_id)?;
    let store = state.store()?;
    let tx = store.conn.unchecked_transaction()?;
    let timestamp = now()?;
    let kinds=tx.query_row("SELECT json_group_array(DISTINCT kind) FROM practice_bank_items WHERE id IN (SELECT value FROM json_each(?1))",params![serde_json::to_string(&item_ids)?],|row|row.get::<_,String>(0))?;
    tx.execute("INSERT INTO practice_sets(mode,status,plan_id,provider_id,difficulty,feedback_mode,kinds_json,total_questions,max_score,created_at,updated_at) VALUES ('plan','ready',?1,'bank','bank',?2,?3,?4,?4,?5,?5)",params![plan,feedback_mode.unwrap_or_else(||"immediate".into()),kinds,item_ids.len() as i64,timestamp])?;
    let set_id = tx.last_insert_rowid();
    for (position, item) in item_ids.iter().enumerate() {
        let row=tx.query_row("SELECT kind,prompt,options_json,answer_json,hint,explanation,citations_json,difficulty_star,rubric_json,review_status,valid_until FROM practice_bank_items WHERE id=?1 AND plan_id=?2",params![item,plan],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,String>(3)?,row.get::<_,String>(4)?,row.get::<_,String>(5)?,row.get::<_,String>(6)?,row.get::<_,i64>(7)?,row.get::<_,Option<String>>(8)?,row.get::<_,String>(9)?,row.get::<_,Option<String>>(10)?))).optional()?.ok_or_else(||BackendError::new("not_found","题库题不存在"))?;
        if ["pending_dedup", "rejected", "draft"].contains(&row.9.as_str()) {
            return Err(BackendError::new(
                "bank_item_not_ready",
                "题库题尚未通过去重或审核",
            ));
        }
        if row
            .10
            .as_deref()
            .is_some_and(|valid| valid < timestamp.as_str())
        {
            return Err(BackendError::new(
                "bank_item_expired",
                "题库题已过有效期，请先复审",
            ));
        }
        let node_ids: Vec<String> = tx
            .prepare(
                "SELECT node_key FROM practice_bank_item_nodes WHERE item_id=?1 ORDER BY rank",
            )?
            .query_map(params![item], |row| row.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        tx.execute("INSERT INTO practice_questions(set_id,position,kind,prompt,options_json,answer_json,hint,explanation,citations_json,node_ids_json,difficulty,rubric_json) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",params![set_id,position as i64,row.0,row.1,row.2,row.3,row.4,row.5,row.6,serde_json::to_string(&node_ids)?,row.7,row.8.unwrap_or_else(||"[]".into())])?;
        let question_id = tx.last_insert_rowid();
        let mut nodes=tx.prepare("SELECT target_plan_id,node_key,weight,raw_weight,weight_basis,rank,role,provisional,relation_source,relation_confidence,relation_verified FROM practice_bank_item_nodes WHERE item_id=?1")?;
        let mappings = nodes
            .query_map(params![item], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, f64>(2)?,
                    row.get::<_, f64>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, Option<f64>>(9)?,
                    row.get::<_, i64>(10)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for node in mappings {
            let path:Option<String>=tx.query_row("SELECT json_group_array(title) FROM learning_knowledge_nodes WHERE plan_id=?1 AND (node_key=?2 OR node_key=(SELECT parent_key FROM learning_knowledge_nodes WHERE plan_id=?1 AND node_key=?2) OR level=1)",params![node.0,node.1],|row|row.get(0)).optional()?.flatten();
            tx.execute("INSERT INTO practice_question_nodes(question_id,target_plan_id,node_key,target_path_json,weight,raw_weight,weight_basis,rank,role,provisional,relation_source,relation_confidence,relation_verified) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",params![question_id,node.0,node.1,path.unwrap_or_else(||json!([node.1.clone()]).to_string()),node.2,node.3,node.4,node.5,node.6,node.7,node.8,node.9,node.10])?;
        }
    }
    let event = Store::event(
        &tx,
        "practice.bank_set_created",
        json!({"setId":set_id,"count":item_ids.len()}),
    )?;
    tx.commit()?;
    emit(app, &event);
    super::detail(state, set_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalization_preserves_math_semantics() {
        assert_ne!(normalized("x+1"), normalized("x-1"));
        assert_eq!(normalized("Ａ  Ｂ"), "a b");
    }
    #[test]
    fn minhash_detects_small_edits_not_opposites() {
        let left = shingles("求解方程 x+1=2");
        let right = shingles("请求解方程 x+1 = 2");
        assert!(jaccard(&left, &right) > 0.4);
        assert!(jaccard(&left, &shingles("完全无关的历史题")) < 0.2);
        assert_eq!(signature(&left).len(), 128);
    }

    fn fixture() -> (PracticeState, tauri::App<tauri::test::MockRuntime>) {
        let state = PracticeState::for_tests().unwrap();
        let store = state.store().unwrap();
        store.conn.execute("INSERT INTO learning_plans(id,status,provider_id,input_json,created_at,updated_at) VALUES(1,'done','p','{\"goal\":\"数学\"}','now','now')",[]).unwrap();
        store.conn.execute("INSERT INTO learning_knowledge_nodes(plan_id,parent_key,level,node_key,title,source,created_at,updated_at) VALUES(1,NULL,1,'subject','数学','system','now','now'),(1,'subject',2,'section','代数','system','now','now'),(1,'section',3,'node','方程','plan','now','now')",[]).unwrap();
        (state, tauri::test::mock_app())
    }
    fn input() -> BankItemInput {
        BankItemInput {
            plan_id: "plan-1".into(),
            subject: "数学".into(),
            stage: "高中".into(),
            kind: "fill".into(),
            prompt: "1+1=?".into(),
            hint: None,
            explanation: None,
            options: None,
            answer: Some(json!("2")),
            rubric: None,
            citations: None,
            difficulty_star: Some(1),
            difficulty_p: None,
            difficulty_p_source: Some("manual".into()),
            external_label: None,
            source_type: Some("manual".into()),
            source_ref: None,
            source_license: None,
            nodes: vec![BankNodeInput {
                target_plan_id: None,
                node_key: "node".into(),
                weight: 2.0,
                role: None,
                provisional: None,
                relation_source: Some("manual".into()),
                relation_confidence: None,
                relation_verified: Some(true),
                raw_weight: None,
                weight_basis: None,
            }],
            valid_until: None,
            review_cycle_days: None,
        }
    }

    #[test]
    fn bank_set_copies_weighted_snapshot_and_preserves_history() {
        let (state, app) = fixture();
        let store = state.store().unwrap();
        let outcome = add_item(&store, &store.conn, &input(), None).unwrap();
        let item = outcome["id"].as_i64().unwrap();
        assert_eq!(
            add_item(&store, &store.conn, &input(), None).unwrap()["status"],
            "exact_duplicate"
        );
        let detail = create_set(app.handle(), &state, "plan-1", vec![item], None).unwrap();
        let set_id = detail.set.id;
        store
            .conn
            .execute(
                "UPDATE practice_bank_items SET prompt='9+9=?' WHERE id=?1",
                params![item],
            )
            .unwrap();
        let historical = crate::backend::practice::detail(&state, set_id).unwrap();
        assert_eq!(historical.questions[0].prompt, "1+1=?");
        let (raw, basis): (f64, String) = store
            .conn
            .query_row(
                "SELECT raw_weight,weight_basis FROM practice_question_nodes WHERE question_id=?1",
                params![historical.questions[0].id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(raw, 2.0);
        assert_eq!(basis, "normalized");
        store
            .conn
            .execute("DELETE FROM practice_sets WHERE id=?1", params![set_id])
            .unwrap();
        assert!(store
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM practice_bank_items WHERE id=?1)",
                params![item],
                |row| row.get::<_, bool>(0)
            )
            .unwrap());
    }

    #[test]
    fn pending_cleanup_only_deletes_expired_candidates() {
        let (state, _app) = fixture();
        let store = state.store().unwrap();
        let item = add_item(&store, &store.conn, &input(), None).unwrap()["id"]
            .as_i64()
            .unwrap();
        store.conn.execute("UPDATE practice_bank_items SET review_status='pending_dedup',pending_since='2000-01-01T00:00:00Z' WHERE id=?1",params![item]).unwrap();
        let result = cleanup_pending(&store.conn).unwrap();
        assert_eq!(result["deleted"], 1);
        assert_eq!(cleanup_pending(&store.conn).unwrap()["deleted"], 0);
    }
}

pub fn register_source(state: &PracticeState, input: Value) -> Result<Value> {
    let name = input["name"].as_str().unwrap_or("").trim();
    let license = input["license"].as_str().unwrap_or("").trim();
    let allowed = input["allowedUse"].as_str().unwrap_or("");
    if name.is_empty()
        || name.len() > 200
        || license.is_empty()
        || license.len() > 200
        || !["personal", "noncommercial", "commercial"].contains(&allowed)
    {
        return Err(BackendError::new(
            "invalid_bank_source",
            "题库来源名称、许可或使用范围无效",
        ));
    }
    let store = state.store()?;
    store.conn.execute("INSERT INTO practice_bank_sources(name,url,license,license_url,allowed_use,retrieved_at,sha256,notes,mapping_json) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,'{}')",params![name,input["url"].as_str(),license,input["licenseUrl"].as_str(),allowed,now()?,input["sha256"].as_str(),input["notes"].as_str().unwrap_or("")])?;
    Ok(
        json!({"id":store.conn.last_insert_rowid(),"name":name,"license":license,"allowedUse":allowed}),
    )
}

pub fn sources(state: &PracticeState) -> Result<Value> {
    let store = state.store()?;
    let mut statement=store.conn.prepare("SELECT id,name,url,license,license_url,allowed_use,retrieved_at,sha256,notes,mapping_json FROM practice_bank_sources ORDER BY id DESC")?;
    let rows=statement.query_map([],|row|Ok(json!({"id":row.get::<_,i64>(0)?,"name":row.get::<_,String>(1)?,"url":row.get::<_,Option<String>>(2)?,"license":row.get::<_,String>(3)?,"licenseUrl":row.get::<_,Option<String>>(4)?,"allowedUse":row.get::<_,String>(5)?,"retrievedAt":row.get::<_,String>(6)?,"sha256":row.get::<_,Option<String>>(7)?,"notes":row.get::<_,String>(8)?,"mapping":serde_json::from_str::<Value>(&row.get::<_,String>(9)?).unwrap_or(json!({}))})))?;
    Ok(json!({"sources":rows.collect::<std::result::Result<Vec<_>,_>>()?}))
}

fn parse_import(raw: &str) -> Result<Vec<BankItemInput>> {
    let value = serde_json::from_str::<Value>(raw)
        .map_err(|_| BackendError::new("invalid_bank_import", "题库文件不是有效 JSON"))?;
    let items = value
        .as_array()
        .cloned()
        .or_else(|| value["items"].as_array().cloned())
        .ok_or_else(|| {
            BackendError::new(
                "invalid_bank_import",
                "题库 JSON 必须是数组或包含 items 数组",
            )
        })?;
    items
        .into_iter()
        .map(|item| serde_json::from_value(item).map_err(Into::into))
        .collect()
}

pub fn import<R: Runtime>(
    app: &AppHandle<R>,
    state: &PracticeState,
    path: &str,
    source_id: i64,
) -> Result<Value> {
    let path = Path::new(path);
    let metadata = std::fs::metadata(path)
        .map_err(|_| BackendError::new("invalid_bank_import", "题库文件不可读"))?;
    if !metadata.is_file() || metadata.len() > 50 * 1024 * 1024 {
        return Err(BackendError::new(
            "invalid_bank_import",
            "题库文件须为不超过 50 MB 的 JSON 或 ZIP",
        ));
    }
    let store = state.store()?;
    let source = store
        .conn
        .query_row(
            "SELECT name,license FROM practice_bank_sources WHERE id=?1",
            params![source_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?
        .ok_or_else(|| BackendError::new("not_found", "题库来源不存在"))?;
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut documents = Vec::new();
    if extension == "json" {
        let raw = std::fs::read_to_string(path)?;
        documents.push(raw);
    } else if extension == "zip" {
        let file = std::fs::File::open(path)?;
        let mut archive = zip::ZipArchive::new(file)?;
        if archive.len() > 64 {
            return Err(BackendError::new(
                "invalid_bank_import",
                "题库 ZIP 最多包含 64 个文件",
            ));
        }
        let mut total = 0u64;
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index)?;
            if entry.is_dir() {
                continue;
            }
            if entry.name().ends_with('/')
                || entry.name().contains("..")
                || entry.name().to_ascii_lowercase().ends_with(".zip")
            {
                return Err(BackendError::new(
                    "invalid_bank_import",
                    "题库 ZIP 含危险路径或嵌套压缩包",
                ));
            }
            if entry.size() > 50 * 1024 * 1024
                || entry.size().saturating_div(entry.compressed_size().max(1)) > 200
            {
                return Err(BackendError::new(
                    "invalid_bank_import",
                    "题库 ZIP 条目超限",
                ));
            }
            let mut raw = String::new();
            let taken = (&mut entry)
                .take(50 * 1024 * 1024 + 1)
                .read_to_string(&mut raw)?;
            total = total.saturating_add(taken as u64);
            if taken as u64 > 50 * 1024 * 1024 || total > 200 * 1024 * 1024 {
                return Err(BackendError::new(
                    "invalid_bank_import",
                    "题库 ZIP 解压总量超限",
                ));
            }
            if entry.name().to_ascii_lowercase().ends_with(".json") {
                documents.push(raw);
            }
        }
    } else {
        return Err(BackendError::new(
            "invalid_bank_import",
            "仅支持 JSON 或 ZIP 题库",
        ));
    }
    let mut items = Vec::new();
    for raw in documents {
        items.extend(parse_import(&raw)?);
        if items.len() > MAX_IMPORT_ITEMS {
            return Err(BackendError::new(
                "quota_exceeded_bank_import",
                "单次最多导入 10000 道题",
            ));
        }
    }
    let tx = store.conn.unchecked_transaction()?;
    cleanup_pending(&tx)?;
    let mut outcomes = Vec::new();
    for mut item in items {
        item.source_type = Some("open_bank".into());
        item.source_ref = Some(item.source_ref.clone().unwrap_or_else(|| source.0.clone()));
        item.source_license = Some(
            item.source_license
                .clone()
                .unwrap_or_else(|| source.1.clone()),
        );
        outcomes.push(add_item(&store, &tx, &item, Some(source_id))?);
    }
    tx.execute(
        "UPDATE practice_bank_sources SET sha256=?1,retrieved_at=?2 WHERE id=?3",
        params![
            format!("{:x}", Sha256::digest(std::fs::read(path)?)),
            now()?,
            source_id
        ],
    )?;
    let event = Store::event(
        &tx,
        "practice.bank_imported",
        json!({"sourceId":source_id,"count":outcomes.len()}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok(json!({"outcomes":outcomes,"count":outcomes.len()}))
}

pub fn promote_set<R: Runtime>(
    app: &AppHandle<R>,
    state: &PracticeState,
    set_id: i64,
) -> Result<Value> {
    let store = state.store()?;
    let tx = store.conn.unchecked_transaction()?;
    let plan: i64 = tx
        .query_row(
            "SELECT plan_id FROM practice_sets WHERE id=?1 AND plan_id IS NOT NULL",
            params![set_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| {
            BackendError::new("invalid_practice_plan", "只有绑定方案的题组可提升进题库")
        })?;
    let mut statement=tx.prepare("SELECT id,kind,prompt,options_json,answer_json,hint,explanation,citations_json,node_ids_json,difficulty,rubric_json FROM practice_questions WHERE set_id=?1 ORDER BY position")?;
    let rows = statement
        .query_map(params![set_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, String>(8)?,
                row.get::<_, i64>(9)?,
                row.get::<_, Option<String>>(10)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    let mut outcomes = Vec::new();
    for row in rows {
        let node_ids: Vec<String> = serde_json::from_str(&row.7).unwrap_or_default();
        if node_ids.is_empty() {
            continue;
        }
        let weight = 1.0 / node_ids.len() as f64;
        let nodes = node_ids
            .into_iter()
            .map(|node| BankNodeInput {
                target_plan_id: Some(format!("plan-{plan}")),
                node_key: node,
                weight,
                role: None,
                provisional: Some(false),
                relation_source: Some("legacy".into()),
                relation_confidence: None,
                relation_verified: Some(false),
                raw_weight: None,
                weight_basis: Some("legacy_equal".into()),
            })
            .collect();
        let input = BankItemInput {
            plan_id: format!("plan-{plan}"),
            subject: "方案".into(),
            stage: "通用".into(),
            kind: row.1,
            prompt: row.2,
            hint: Some(row.5),
            explanation: Some(row.6),
            options: Some(serde_json::from_str(&row.3)?),
            answer: Some(serde_json::from_str(&row.4)?),
            rubric: row.10.as_deref().map(serde_json::from_str).transpose()?,
            citations: Some(serde_json::from_str(&row.8)?),
            difficulty_star: Some(row.9),
            difficulty_p: None,
            difficulty_p_source: Some("agent_judged".into()),
            external_label: None,
            source_type: Some("ai_generated".into()),
            source_ref: Some(format!("practice-set-{set_id}")),
            source_license: None,
            nodes,
            valid_until: None,
            review_cycle_days: None,
        };
        let outcome = add_item(&store, &tx, &input, None)?;
        let item_id = outcome["id"].as_i64().unwrap();
        let mappings=tx.prepare("SELECT target_plan_id,node_key,weight,raw_weight,weight_basis,rank,role,provisional,relation_source,relation_confidence,relation_verified FROM practice_bank_item_nodes WHERE item_id=?1")?.query_map(params![item_id],|row|Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?,row.get::<_,f64>(2)?,row.get::<_,f64>(3)?,row.get::<_,String>(4)?,row.get::<_,i64>(5)?,row.get::<_,String>(6)?,row.get::<_,i64>(7)?,row.get::<_,String>(8)?,row.get::<_,Option<f64>>(9)?,row.get::<_,i64>(10)?)))?.collect::<std::result::Result<Vec<_>,_>>()?;
        for node in mappings {
            tx.execute("INSERT OR IGNORE INTO practice_question_nodes(question_id,target_plan_id,node_key,target_path_json,weight,raw_weight,weight_basis,rank,role,provisional,relation_source,relation_confidence,relation_verified) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",params![row.0,node.0,node.1,json!([node.1.clone()]).to_string(),node.2,node.3,node.4,node.5,node.6,node.7,node.8,node.9,node.10])?;
        }
        outcomes.push(outcome);
    }
    let event = Store::event(
        &tx,
        "practice.bank_promoted",
        json!({"setId":set_id,"count":outcomes.len()}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok(json!({"outcomes":outcomes,"count":outcomes.len()}))
}

pub fn set_difficulty<R: Runtime>(
    app: &AppHandle<R>,
    state: &PracticeState,
    item_id: i64,
    star: i64,
    p: Option<f64>,
    reason: String,
) -> Result<Value> {
    if !(1..=5).contains(&star)
        || p.is_some_and(|value| !(0.0..=1.0).contains(&value))
        || reason.trim().is_empty()
    {
        return Err(BackendError::new(
            "invalid_difficulty",
            "难度星级、系数或原因无效",
        ));
    }
    let store = state.store()?;
    let tx = store.conn.unchecked_transaction()?;
    let old = tx
        .query_row(
            "SELECT difficulty_p,difficulty_star FROM practice_bank_items WHERE id=?1",
            params![item_id],
            |row| Ok((row.get::<_, Option<f64>>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()?
        .ok_or_else(|| BackendError::new("not_found", "题库题不存在"))?;
    tx.execute("UPDATE practice_bank_items SET difficulty_star=?1,difficulty_p=?2,difficulty_p_source='manual',updated_at=?3 WHERE id=?4",params![star,p,now()?,item_id])?;
    tx.execute("INSERT INTO practice_bank_difficulty_log(item_id,old_p,new_p,old_star,new_star,reason_code,reason_text,changed_at) VALUES (?1,?2,?3,?4,?5,'manual_override',?6,?7)",params![item_id,old.0,p,old.1,star,reason,now()?])?;
    let event = Store::event(
        &tx,
        "practice.bank_difficulty_changed",
        json!({"itemId":item_id,"star":star}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok(json!({"itemId":item_id,"star":star,"p":p}))
}

pub fn set_retention(state: &PracticeState, days: i64) -> Result<Value> {
    if ![7, 30, 90].contains(&days) {
        return Err(BackendError::new(
            "invalid_dedup_retention",
            "去重候选保留期只支持 7、30 或 90 天",
        ));
    }
    let store = state.store()?;
    store.conn.execute("INSERT INTO meta(key,value) VALUES('practice.dedup_retention_days',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",params![days.to_string()])?;
    Ok(json!({"days":days}))
}
