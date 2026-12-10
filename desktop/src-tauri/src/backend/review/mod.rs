pub mod commands;

use super::commands::emit;
use super::error::{BackendError, Result};
use super::learning::{self, LearningState};
use super::store::{BackendEvent, Store};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Runtime};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};

pub struct ReviewState {
    database_path: PathBuf,
    learning: LearningState,
}

impl ReviewState {
    pub fn new(path: &Path, learning: &LearningState) -> Self {
        Self {
            database_path: path.to_path_buf(),
            learning: learning.shared(),
        }
    }

    #[cfg(test)]
    pub fn for_tests() -> Result<Self> {
        let learning = LearningState::for_tests()?;
        let path = learning.database_path().to_path_buf();
        Ok(Self {
            database_path: path,
            learning,
        })
    }

    // P-069：评分命令移后台需要与练习域同款的 owned 副本（LearningState
    // 内的共享句柄随之克隆）——原先仅测试构建可用
    pub fn shared(&self) -> Self {
        Self {
            database_path: self.database_path.clone(),
            learning: self.learning.shared(),
        }
    }

    pub fn store(&self) -> Result<Store> {
        Store::new(self.database_path.clone())
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewCard {
    pub id: i64,
    pub plan_id: Option<String>,
    pub node_id: Option<String>,
    pub front: String,
    pub back: String,
    pub tag: String,
    pub due_at: String,
    pub interval_days: f64,
    pub ease: f64,
    pub repetitions: u32,
    pub lapses: u32,
    pub suspended: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDay {
    pub date: String,
    pub label: String,
    pub count: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewStats {
    pub due_today: u32,
    pub retention: Option<u8>,
    pub estimated_minutes: u32,
    pub tomorrow: u32,
    pub calendar: Vec<ReviewDay>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewHistoryEntry {
    pub id: i64,
    pub grade: String,
    pub previous_interval: f64,
    pub next_interval: f64,
    pub ease: f64,
    pub reviewed_at: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GradeResult {
    pub card: ReviewCard,
    pub history_id: i64,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CardInput {
    pub front: String,
    pub back: String,
    pub tag: Option<String>,
    pub plan_id: Option<String>,
    pub node_id: Option<String>,
}

fn now() -> Result<String> {
    Ok(OffsetDateTime::now_utc().format(&Rfc3339)?)
}

fn timestamp(value: OffsetDateTime) -> Result<String> {
    Ok(value.format(&Rfc3339)?)
}

fn day_start(date: time::Date, offset: time::UtcOffset) -> Result<String> {
    // 统一转 UTC 后再格式化：due_at 以 UTC 存储，字符串（字典序）比较要求两侧时区后缀一致。
    // 135#8：显式补零纳秒小数位——due_at 带亚秒小数时，无小数边界的 'Z'(0x5A)
    // 大于 '.'(0x2E)，午夜后亚秒到期的卡会被字符串比较计入前一日桶；补
    // ".000000000" 后任意带/不带小数的 due_at 与边界的字典序都与时间序一致
    let mut boundary = timestamp(
        date.with_time(time::Time::MIDNIGHT)
            .assume_offset(offset)
            .to_offset(time::UtcOffset::UTC),
    )?;
    if let Some(position) = boundary.rfind('Z') {
        boundary.insert_str(position, ".000000000");
    }
    Ok(boundary)
}

fn parse_time(value: &str) -> Result<OffsetDateTime> {
    OffsetDateTime::parse(value, &Rfc3339)
        .map_err(|_| BackendError::new("invalid_persisted_time", "复习时间格式无效"))
}

pub fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS review_cards (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            plan_id TEXT,
            node_id TEXT,
            front TEXT NOT NULL,
            back TEXT NOT NULL,
            tag TEXT NOT NULL,
            due_at TEXT NOT NULL,
            interval_days REAL NOT NULL DEFAULT 0,
            ease REAL NOT NULL DEFAULT 2.5,
            repetitions INTEGER NOT NULL DEFAULT 0,
            lapses INTEGER NOT NULL DEFAULT 0,
            suspended INTEGER NOT NULL DEFAULT 0,
            deleted INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS review_due_cards ON review_cards(deleted, suspended, due_at);
        CREATE TABLE IF NOT EXISTS review_history (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            card_id INTEGER NOT NULL REFERENCES review_cards(id) ON DELETE CASCADE,
            grade TEXT NOT NULL,
            previous_interval REAL NOT NULL,
            next_interval REAL NOT NULL,
            ease REAL NOT NULL,
            reviewed_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS review_history_card ON review_history(card_id, id);
        -- 53#5：stats()/报表按 reviewed_at 窗口过滤复习历史，表只增不减
        CREATE INDEX IF NOT EXISTS review_history_reviewed ON review_history(reviewed_at);",
    )?;
    Ok(())
}

pub fn clear_all(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM review_history", [])?;
    conn.execute("DELETE FROM review_cards", [])?;
    conn.execute(
        "DELETE FROM learning_node_evidence WHERE kind = 'review'",
        [],
    )?;
    Ok(())
}

fn validate_scope(
    input: &CardInput,
    state: &ReviewState,
    current_plan_id: Option<&str>,
) -> Result<(Option<String>, Option<String>)> {
    if input.front.trim().is_empty()
        || input.front.len() > 8000
        || input.back.trim().is_empty()
        || input.back.len() > 20_000
    {
        return Err(BackendError::new(
            "invalid_card_content",
            "记忆卡正面须为 1 到 8000 字节，背面须为 1 到 20000 字节",
        ));
    }
    if input.tag.as_deref().is_some_and(|tag| tag.len() > 100) {
        return Err(BackendError::new(
            "invalid_card_tag",
            "记忆卡标签不能超过 100 字节",
        ));
    }
    if input.node_id.is_some() && input.plan_id.is_none() {
        return Err(BackendError::new(
            "invalid_card_scope",
            "关联知识点必须同时选择学习方案",
        ));
    }
    if let Some(id) = &input.plan_id {
        let plan = learning::get(&state.learning, id)?;
        // P-045：项目删除后 learning_plan_adoptions 的采用记录被 GC
        // （store.rs 按项目 GC），方案回到未采用态，但记忆卡仍指向该
        // 方案——原先任何编辑都被「只能关联已采用的学习方案」拒绝，
        // 用户连改个错别字都做不到，界面下拉还显示空白。已关联且本次
        // 未改选的方案允许保留（评分路径 grade_review_card 同样不做
        // 采用校验，两条路径口径一致）；改选到未采用方案仍拒绝。
        if plan.adopted_project_id.is_none() && current_plan_id != Some(id.as_str()) {
            return Err(BackendError::new(
                "invalid_card_scope",
                "只能关联已采用的学习方案",
            ));
        }
        if let Some(node) = &input.node_id {
            let result = plan
                .result
                .ok_or_else(|| BackendError::new("invalid_card_scope", "方案尚未形成知识图谱"))?;
            if !result.graph.nodes.iter().any(|item| item.id == *node) {
                return Err(BackendError::new(
                    "invalid_card_scope",
                    "关联知识点不在当前方案中",
                ));
            }
        }
    }
    Ok((input.plan_id.clone(), input.node_id.clone()))
}

fn card(row: &rusqlite::Row<'_>) -> rusqlite::Result<ReviewCard> {
    Ok(ReviewCard {
        id: row.get(0)?,
        plan_id: row.get(1)?,
        node_id: row.get(2)?,
        front: row.get(3)?,
        back: row.get(4)?,
        tag: row.get(5)?,
        due_at: row.get(6)?,
        interval_days: row.get(7)?,
        ease: row.get(8)?,
        repetitions: row.get::<_, i64>(9)?.clamp(0, u32::MAX as i64) as u32,
        lapses: row.get::<_, i64>(10)?.clamp(0, u32::MAX as i64) as u32,
        suspended: row.get(11)?,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
    })
}

const CARD_COLUMNS: &str = "id, plan_id, node_id, front, back, tag, due_at, interval_days, ease, repetitions, lapses, suspended, created_at, updated_at";

fn get_card(conn: &Connection, id: i64) -> Result<ReviewCard> {
    conn.query_row(
        &format!("SELECT {CARD_COLUMNS} FROM review_cards WHERE id = ?1 AND deleted = 0"),
        params![id],
        card,
    )
    .optional()?
    .ok_or_else(|| BackendError::new("not_found", "记忆卡不存在或已删除"))
}

fn event(conn: &Connection, kind: &str, card_id: i64) -> Result<super::store::BackendEvent> {
    Store::event(conn, kind, json!({"cardId": card_id}))
}

pub(in crate::backend) fn create_from_mistake(
    conn: &Connection,
    question_id: i64,
    timestamp: &str,
) -> Result<Option<BackendEvent>> {
    let source = conn.query_row(
        "SELECT questions.prompt, questions.kind, questions.options_json, questions.answer_json, questions.explanation, questions.node_ids_json, sets.plan_id, sets.variant_of, mistakes.wrong_count
         FROM practice_questions AS questions
         JOIN practice_sets AS sets ON sets.id = questions.set_id
         JOIN practice_mistakes AS mistakes ON mistakes.question_id = questions.id
         WHERE questions.id = ?1",
        params![question_id],
        |row| Ok((
            row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?,
            row.get::<_, String>(3)?, row.get::<_, String>(4)?, row.get::<_, String>(5)?,
            row.get::<_, Option<i64>>(6)?, row.get::<_, Option<i64>>(7)?, row.get::<_, i64>(8)?,
        )),
    ).optional()?;
    let Some((front, kind, options, answer, explanation, nodes, plan_id, variant_of, wrong_count)) =
        source
    else {
        return Ok(None);
    };
    if variant_of.is_none() && wrong_count < 2 {
        return Ok(None);
    }
    let answer: serde_json::Value = serde_json::from_str(&answer)?;
    let options: Vec<String> = serde_json::from_str(&options)?;
    let answer = if kind == "choice" {
        answer
            .as_u64()
            .and_then(|index| options.get(index as usize))
            .cloned()
            .unwrap_or_else(|| answer.to_string())
    } else {
        answer
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| answer.to_string())
    };
    let back = if explanation.trim().is_empty() {
        format!("答案：{answer}")
    } else {
        format!("答案：{answer}\n\n解析：{explanation}")
    };
    if front.trim().is_empty() || front.len() > 8000 || back.len() > 20_000 {
        eprintln!("automatic review card skipped for question {question_id}: content exceeds review limits");
        return Ok(None);
    }
    let nodes: Vec<String> = serde_json::from_str(&nodes)?;
    let node_id = nodes.first().cloned();
    let plan_id = plan_id.map(|id| format!("plan-{id}"));
    let mut tag = if plan_id.is_some() {
        "错题复习".to_string()
    } else {
        "随机错题".to_string()
    };
    if let (Some(plan), Some(node)) = (&plan_id, &node_id) {
        let result_json: Option<String> = conn
            .query_row(
                "SELECT result_json FROM learning_plans WHERE id = ?1",
                params![plan.trim_start_matches("plan-")],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        if let Some(result_json) = result_json {
            let result: learning::PlanResult = serde_json::from_str(&result_json)?;
            if let Some(title) = result
                .graph
                .nodes
                .iter()
                .find(|item| item.id == *node)
                .map(|item| item.title.clone())
            {
                tag = title;
            }
        }
    }
    tag = tag.chars().take(100).collect();
    let existing: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM review_cards WHERE plan_id IS ?1 AND node_id IS ?2 AND front = ?3 AND back = ?4 AND tag = ?5 AND deleted = 0)",
        params![plan_id, node_id, front, back, tag],
        |row| row.get(0),
    )?;
    if existing {
        return Ok(None);
    }
    conn.execute(
        "INSERT INTO review_cards (plan_id, node_id, front, back, tag, due_at, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?6)",
        params![plan_id, node_id, front, back, tag, timestamp],
    )?;
    let id = conn.last_insert_rowid();
    Ok(Some(event(conn, "review.card_created", id)?))
}

pub fn create<R: Runtime>(
    app: &AppHandle<R>,
    state: &ReviewState,
    input: CardInput,
) -> Result<ReviewCard> {
    let (plan_id, node_id) = validate_scope(&input, state, None)?;
    let store = state.store()?;
    let timestamp = now()?;
    let tx = store.conn.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO review_cards (plan_id, node_id, front, back, tag, due_at, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?6)",
        params![plan_id, node_id, input.front.trim(), input.back.trim(), input.tag.as_deref().map(str::trim).filter(|tag| !tag.is_empty()).unwrap_or("手动创建"), timestamp],
    )?;
    let id = tx.last_insert_rowid();
    let event = event(&tx, "review.card_created", id)?;
    tx.commit()?;
    emit(app, &event);
    get_card(&store.conn, id)
}

pub fn update<R: Runtime>(
    app: &AppHandle<R>,
    state: &ReviewState,
    id: i64,
    input: CardInput,
) -> Result<ReviewCard> {
    if id <= 0 {
        return Err(BackendError::new("invalid_card_id", "记忆卡标识无效"));
    }
    let store = state.store()?;
    // P-045：取出卡片当前关联的方案——项目删除后方案回到未采用态，
    // validate_scope 需要据此放行「未变更的关联」，否则任何编辑都被拒
    let current = get_card(&store.conn, id)?;
    let (plan_id, node_id) = validate_scope(&input, state, current.plan_id.as_deref())?;
    let tx = store.conn.unchecked_transaction()?;
    let changed = tx.execute(
        "UPDATE review_cards SET plan_id = ?1, node_id = ?2, front = ?3, back = ?4, tag = ?5, updated_at = ?6 WHERE id = ?7 AND deleted = 0",
        params![plan_id, node_id, input.front.trim(), input.back.trim(), input.tag.as_deref().map(str::trim).filter(|tag| !tag.is_empty()).unwrap_or("手动创建"), now()?, id],
    )?;
    if changed == 0 {
        return Err(BackendError::new("not_found", "记忆卡不存在或已删除"));
    }
    let event = event(&tx, "review.card_updated", id)?;
    tx.commit()?;
    emit(app, &event);
    get_card(&store.conn, id)
}

pub fn delete<R: Runtime>(app: &AppHandle<R>, state: &ReviewState, id: i64) -> Result<()> {
    let store = state.store()?;
    let tx = store.conn.unchecked_transaction()?;
    let changed = tx.execute(
        "UPDATE review_cards SET deleted = 1, updated_at = ?1 WHERE id = ?2 AND deleted = 0",
        params![now()?, id],
    )?;
    if changed == 0 {
        return Err(BackendError::new("not_found", "记忆卡不存在或已删除"));
    }
    let event = event(&tx, "review.card_deleted", id)?;
    tx.commit()?;
    emit(app, &event);
    Ok(())
}

pub fn set_suspended<R: Runtime>(
    app: &AppHandle<R>,
    state: &ReviewState,
    id: i64,
    suspended: bool,
) -> Result<ReviewCard> {
    let store = state.store()?;
    let tx = store.conn.unchecked_transaction()?;
    let changed = tx.execute(
        "UPDATE review_cards SET suspended = ?1, updated_at = ?2 WHERE id = ?3 AND deleted = 0",
        params![suspended, now()?, id],
    )?;
    if changed == 0 {
        return Err(BackendError::new("not_found", "记忆卡不存在或已删除"));
    }
    let event = event(&tx, "review.card_suspended", id)?;
    tx.commit()?;
    emit(app, &event);
    get_card(&store.conn, id)
}

pub fn list(state: &ReviewState) -> Result<Vec<ReviewCard>> {
    let store = state.store()?;
    let mut statement = store.conn.prepare(&format!(
        "SELECT {CARD_COLUMNS} FROM review_cards WHERE deleted = 0 ORDER BY due_at, id LIMIT 200"
    ))?;
    let rows = statement.query_map([], card)?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

pub fn export_cards(state: &ReviewState) -> Result<Vec<ReviewCard>> {
    let store = state.store()?;
    let mut statement = store.conn.prepare(&format!(
        "SELECT {CARD_COLUMNS} FROM review_cards WHERE deleted = 0 ORDER BY due_at, id"
    ))?;
    let rows = statement.query_map([], card)?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

pub fn next(state: &ReviewState) -> Result<Option<ReviewCard>> {
    let store = state.store()?;
    store
        .conn
        .query_row(
            &format!("SELECT {CARD_COLUMNS} FROM review_cards WHERE deleted = 0 AND suspended = 0 AND due_at <= ?1 ORDER BY due_at, id LIMIT 1"),
            params![now()?],
            card,
        )
        .optional()
        .map_err(Into::into)
}

pub fn history(state: &ReviewState, card_id: i64) -> Result<Vec<ReviewHistoryEntry>> {
    let store = state.store()?;
    let exists: bool = store.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM review_cards WHERE id = ?1)",
        params![card_id],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(BackendError::new("not_found", "记忆卡不存在"));
    }
    let mut statement = store.conn.prepare("SELECT id, grade, previous_interval, next_interval, ease, reviewed_at FROM review_history WHERE card_id = ?1 ORDER BY id DESC LIMIT 100")?;
    let rows = statement.query_map(params![card_id], |row| {
        Ok(ReviewHistoryEntry {
            id: row.get(0)?,
            grade: row.get(1)?,
            previous_interval: row.get(2)?,
            next_interval: row.get(3)?,
            ease: row.get(4)?,
            reviewed_at: row.get(5)?,
        })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

pub fn grade<R: Runtime>(
    app: &AppHandle<R>,
    state: &ReviewState,
    id: i64,
    grade: &str,
) -> Result<GradeResult> {
    if !["again", "hard", "good", "easy"].contains(&grade) {
        return Err(BackendError::new(
            "invalid_review_grade",
            "复习反馈必须为再来一次、困难、良好或轻松",
        ));
    }
    let mut store = state.store()?;
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let card = get_card(&tx, id)?;
    if parse_time(&card.due_at)? > OffsetDateTime::now_utc() {
        return Err(BackendError::new(
            "card_not_due",
            "这张记忆卡尚未到复习时间",
        ));
    }
    let previous_interval = card.interval_days;
    // 47#3：ease/间隔为库内 f64，被外部改库成 NaN/巨值时直接参与乘法会经
    // seconds_f64 与日期加法 panic——先校验有限与合法域（ease 更新规则本就
    // 收敛到 1.3..=3.0），毒数据显式报错而非让 panic 逃出命令体。P-069 起
    // grade_review_card 是 #[tauri::command(async)]，命令体在阻塞线程执行，
    // panic 只会变成笼统的 internal_error（见 commands.rs 的 background），
    // 不再直接终止主线程——校验的收益从「不崩窗口」变为「错误可定位」
    if !previous_interval.is_finite()
        || previous_interval < 0.0
        || !card.ease.is_finite()
        || !(1.3..=3.0).contains(&card.ease)
    {
        return Err(BackendError::new(
            "invalid_record",
            "记忆卡间隔或难度系数无效，请删除后重建",
        ));
    }
    let next_interval = match grade {
        "again" => 10.0 / 1440.0,
        "hard" if card.repetitions == 0 => 2.0,
        "good" if card.repetitions == 0 => 5.0,
        "easy" if card.repetitions == 0 => 12.0,
        "hard" => (previous_interval * 1.2).max(1.0),
        "good" => previous_interval * card.ease,
        "easy" => previous_interval * card.ease * 1.3,
        _ => unreachable!(),
    }
    // 47#3：复利增长无封顶时连续 good/easy 约 11–15 次后 now+interval 会
    // 越过 time crate 最大年份 9999 使加法 panic——对齐 Anki 36500 天上限
    .min(36500.0);
    let ease = match grade {
        "again" => (card.ease - 0.2).max(1.3),
        "hard" => (card.ease - 0.15).max(1.3),
        "good" => card.ease,
        "easy" => (card.ease + 0.15).min(3.0),
        _ => unreachable!(),
    };
    let due_at =
        timestamp(OffsetDateTime::now_utc() + Duration::seconds_f64(next_interval * 86_400.0))?;
    // P-144：条件 UPDATE 的判据是「due_at <= 当前时刻」（?8 取本次写事务的
    // now()），不是与读取到的原 due_at 比对；并发重复评分由 IMMEDIATE 写事务
    // 串行化与读取阶段的 card_not_due 早检查挡住，本条件是第二道兜底
    let changed = tx.execute(
        "UPDATE review_cards SET due_at = ?1, interval_days = ?2, ease = ?3, repetitions = ?4, lapses = ?5, updated_at = ?6 WHERE id = ?7 AND deleted = 0 AND suspended = 0 AND due_at <= ?8",
        params![due_at, next_interval, ease, if grade == "again" { 0 } else { card.repetitions + 1 }, if grade == "again" { card.lapses + 1 } else { card.lapses }, now()?, id, now()?],
    )?;
    if changed == 0 {
        // 25#3：区分"已暂停"与"已被其他操作复习"——管理弹窗暂停同卡后、
        // 队列刷新前评分命中此处，统一报"已被复习"会误导用户
        if card.suspended {
            return Err(BackendError::new(
                "card_suspended",
                "这张记忆卡已暂停，暂停期间不参与复习",
            ));
        }
        return Err(BackendError::new(
            "card_not_due",
            "这张记忆卡已被其他操作复习",
        ));
    }
    tx.execute(
        "INSERT INTO review_history (card_id, grade, previous_interval, next_interval, ease, reviewed_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![id, grade, previous_interval, next_interval, ease, now()?],
    )?;
    let history_id = tx.last_insert_rowid();
    // 激励层：复习判卡 good/easy 发少量能量（巩固非新知，不发源能）
    let mut reward_events = Vec::new();
    if grade == "good" || grade == "easy" {
        reward_events.extend(crate::backend::game::grant_relaxed(
            &tx,
            "vitality",
            crate::backend::game::config::GRANT_REVIEW_REWARD_VITALITY,
            "review_reward",
            &format!("review-history-{history_id}"),
        )?);
    }
    if let (Some(plan_id), Some(node_id)) = (&card.plan_id, &card.node_id) {
        let score = match grade {
            "again" => 0.0,
            "hard" => 0.6,
            "good" => 0.8,
            "easy" => 1.0,
            _ => unreachable!(),
        };
        tx.execute(
            "INSERT INTO learning_node_evidence (plan_id, node_id, kind, score, max_score, details_json, created_at, evidence_key) VALUES (?1, ?2, 'review', ?3, 1, ?4, ?5, ?6) ON CONFLICT(plan_id, node_id, evidence_key) DO UPDATE SET score = excluded.score, max_score = excluded.max_score, details_json = excluded.details_json, created_at = excluded.created_at",
            params![learning::plan_id(plan_id)?, node_id, score, serde_json::to_string(&json!({"historyId": history_id, "cardId": id}))?, now()?, format!("review-history-{history_id}")],
        )?;
    }
    let event = Store::event(
        &tx,
        "review.graded",
        json!({"cardId": id, "historyId": history_id, "grade": grade, "dueAt": due_at, "intervalDays": next_interval}),
    )?;
    tx.commit()?;
    emit(app, &event);
    for event in reward_events {
        emit(app, &event);
    }
    Ok(GradeResult {
        card: get_card(&store.conn, id)?,
        history_id,
    })
}

pub fn stats(state: &ReviewState) -> Result<ReviewStats> {
    stats_with(&state.store()?)
}

/// 73#13a：dashboard 扇出方复用调用方连接（同 learning::list_with 口径）
pub(crate) fn stats_with(store: &super::store::Store) -> Result<ReviewStats> {
    let local = super::store::now_local();
    let today = local.date();
    let tomorrow = today
        .next_day()
        .ok_or_else(|| BackendError::new("invalid_persisted_time", "无法计算明日复习日期"))?;
    let end = day_start(tomorrow, local.offset())?;
    let due_today: u32 = store.conn.query_row(
        "SELECT COUNT(*) FROM review_cards WHERE deleted = 0 AND suspended = 0 AND due_at < ?1",
        params![end],
        |row| row.get(0),
    )?;
    let tomorrow_start = end.clone();
    // 47#3：next_day 在 9999-12-31 边界返回 None——同明日边界显式转类型化
    // 错误，不让 panic 逃出命令体（P-069 起命令体在阻塞线程执行，panic
    // 只会变成笼统的 internal_error，类型化错误才能定位到「持久化时间非法」）
    let day_after = day_start(
        tomorrow
            .next_day()
            .ok_or_else(|| BackendError::new("invalid_persisted_time", "无法计算后日复习日期"))?,
        local.offset(),
    )?;
    let tomorrow_count: u32 = store.conn.query_row(
        "SELECT COUNT(*) FROM review_cards WHERE deleted = 0 AND suspended = 0 AND due_at >= ?1 AND due_at < ?2",
        params![tomorrow_start, day_after],
        |row| row.get(0),
    )?;
    // 13#16：again 显式计 0%，未知/异常档位不再被 ELSE 吞成 0 拉低均值
    //（NULL 使其退出 AVG）
    let retention: Option<f64> = store.conn.query_row(
        "SELECT AVG(CASE grade WHEN 'good' THEN 0.8 WHEN 'easy' THEN 1.0 WHEN 'hard' THEN 0.6 WHEN 'again' THEN 0.0 ELSE NULL END) FROM review_history",
        [],
        |row| row.get(0),
    )?;
    let mut calendar = Vec::new();
    for offset in 0..7 {
        // 77#8：边界日期类型化报错（47#3 同型）——不再 unwrap panic
        let date = today
            .checked_add(Duration::days(offset))
            .ok_or_else(|| BackendError::new("invalid_persisted_time", "无法计算复习日历日期"))?;
        let next_date = date
            .next_day()
            .ok_or_else(|| BackendError::new("invalid_persisted_time", "无法计算复习日历日期"))?;
        // 13#17：“今天”桶与 dueToday 同口径（含全部逾期），复习页两数字不再矛盾
        let count: u32 = if offset == 0 {
            store.conn.query_row(
                "SELECT COUNT(*) FROM review_cards WHERE deleted = 0 AND suspended = 0 AND due_at < ?1",
                params![day_start(next_date, local.offset())?],
                |row| row.get(0),
            )?
        } else {
            store.conn.query_row(
                "SELECT COUNT(*) FROM review_cards WHERE deleted = 0 AND suspended = 0 AND due_at >= ?1 AND due_at < ?2",
                params![day_start(date, local.offset())?, day_start(next_date, local.offset())?],
                |row| row.get(0),
            )?
        };
        let label = if offset == 0 {
            "今天".into()
        } else {
            match date.weekday().number_from_monday() {
                1 => "周一".into(),
                2 => "周二".into(),
                3 => "周三".into(),
                4 => "周四".into(),
                5 => "周五".into(),
                6 => "周六".into(),
                _ => "周日".into(),
            }
        };
        calendar.push(ReviewDay {
            date: date.to_string(),
            label,
            count,
        });
    }
    Ok(ReviewStats {
        due_today,
        retention: retention.map(|value| (value * 100.0).round() as u8),
        estimated_minutes: (due_today as f64 * 40.0 / 60.0).ceil() as u32,
        tomorrow: tomorrow_count,
        calendar,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::BackendState;
    use std::sync::Mutex;

    fn setup() -> (tauri::App<tauri::test::MockRuntime>, ReviewState) {
        let state = ReviewState::for_tests().unwrap();
        let learning = state.learning.shared();
        let app = tauri::test::mock_builder()
            .manage(BackendState {
                store: Mutex::new(state.store().unwrap()),
                materials: learning.material_state().shared(),
                providers: learning.provider_state(),
                learning: learning.shared(),
                agent: crate::backend::agent::AgentState::for_tests().unwrap(),
                practice: crate::backend::practice::PracticeState::for_tests().unwrap(),
                review: state.shared(),
                knowledge: crate::backend::knowledge::KnowledgeState::for_tests().unwrap(),
                community: crate::backend::community::CommunityState::for_tests().unwrap(),
                plugins: crate::backend::plugins::PluginState::for_tests().unwrap(),
                sharing: crate::backend::sharing::SharingState::new(&learning),
            })
            .invoke_handler(tauri::generate_handler![
                super::commands::create_review_card,
                super::commands::update_review_card,
                super::commands::delete_review_card,
                super::commands::set_review_card_suspended,
                super::commands::list_review_cards,
                super::commands::next_review_card,
                super::commands::grade_review_card,
                super::commands::get_review_stats,
                super::commands::list_review_history,
            ])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        (app, state)
    }

    fn ipc(
        window: &tauri::WebviewWindow<tauri::test::MockRuntime>,
        command: &str,
        arguments: serde_json::Value,
    ) -> std::result::Result<serde_json::Value, serde_json::Value> {
        tauri::test::get_ipc_response(
            window,
            tauri::webview::InvokeRequest {
                cmd: command.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: "http://tauri.localhost".parse().unwrap(),
                body: tauri::ipc::InvokeBody::Json(arguments),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.into(),
            },
        )
        .map(|body| body.deserialize::<serde_json::Value>().unwrap())
    }

    fn seed_plan(state: &ReviewState) {
        let result = json!({
            "goal": "真实复习测试", "level": "基础", "deadline": "2099-01-01", "milestone": null, "milestoneDate": null,
            "graph": {"nodes": [{"id": "prob", "title": "概率", "summary": "真实节点", "difficulty": 1, "required": true, "estimatedMinutes": 15, "citations": []}], "edges": []},
            "stages": [],
            "schedule": {"startDate": "2026-01-01", "endDate": "2026-01-02", "totalMinutes": 0, "days": 0, "withinDeadline": true, "milestoneDate": null, "withinMilestone": null, "entries": []},
            "resources": {},
            "validation": {
                "dependencyClosure": {"status": "pass", "details": ""}, "difficultyStep": {"status": "pass", "details": ""},
                "cognitiveLoad": {"status": "pass", "details": ""}, "milestoneFeasibility": {"status": "pass", "details": ""},
                "gapAnalysis": {"status": "pass", "details": ""}, "passed": true, "fixes": []
            },
            "warnings": []
        });
        let store = state.store().unwrap();
        let input = json!({"goal": "真实复习测试", "level": "基础", "dailyMinutes": 45, "deadline": "2099-01-01", "materialIds": [], "providerId": null, "milestone": null, "milestoneDate": null});
        store.conn.execute(
            "INSERT INTO learning_plans (id, status, provider_id, input_json, artifacts_json, result_json, current_step, version, created_at, updated_at) VALUES (1, 'done', 'p1', ?1, '{}', ?2, 8, 1, 'now', 'now')",
            params![input.to_string(), result.to_string()],
        ).unwrap();
        store.conn.execute("INSERT INTO learning_plan_adoptions (plan_id, project_id, created_at) VALUES (1, 1, 'now')", []).unwrap();
    }

    fn input() -> CardInput {
        CardInput {
            front: "P(A) 是什么？".into(),
            back: "先验概率".into(),
            tag: Some("概率".into()),
            plan_id: Some("plan-1".into()),
            node_id: Some("prob".into()),
        }
    }

    fn force_due(state: &ReviewState, id: i64) {
        state
            .store()
            .unwrap()
            .conn
            .execute(
                "UPDATE review_cards SET due_at = '2000-01-01T00:00:00Z' WHERE id = ?1",
                params![id],
            )
            .unwrap();
    }

    #[test]
    fn review_cards_crud_schedule_stats_and_evidence_are_real() {
        let (app, state) = setup();
        seed_plan(&state);
        let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let created = ipc(&window, "create_review_card", json!({"input": input()})).unwrap();
        let id = created["id"].as_i64().unwrap();
        assert_eq!(created["ease"], 2.5);
        assert_eq!(created["repetitions"], 0);
        assert_eq!(
            ipc(&window, "next_review_card", json!({})).unwrap()["id"],
            id
        );
        let initial = ipc(&window, "get_review_stats", json!({})).unwrap();
        assert_eq!(initial["dueToday"], 1);
        assert_eq!(initial["retention"], serde_json::Value::Null);
        assert_eq!(initial["estimatedMinutes"], 1);
        let invalid = ipc(&window, "create_review_card", json!({"input": {"front": "错误节点", "back": "不会创建", "planId": "plan-1", "nodeId": "missing"}})).unwrap_err();
        assert_eq!(invalid["code"], "invalid_card_scope");
        let updated = ipc(&window, "update_review_card", json!({"id": id, "input": {"front": "新的问题", "back": "新的答案", "tag": "概率", "planId": "plan-1", "nodeId": "prob"}})).unwrap();
        assert_eq!(updated["front"], "新的问题");
        let good = ipc(
            &window,
            "grade_review_card",
            json!({"id": id, "grade": "good"}),
        )
        .unwrap();
        assert_eq!(good["card"]["intervalDays"], 5.0);
        assert_eq!(good["card"]["repetitions"], 1);
        assert!(ipc(&window, "next_review_card", json!({}))
            .unwrap()
            .is_null());
        assert_eq!(
            ipc(
                &window,
                "grade_review_card",
                json!({"id": id, "grade": "good"})
            )
            .unwrap_err()["code"],
            "card_not_due"
        );
        assert_eq!(
            ipc(&window, "get_review_stats", json!({})).unwrap()["retention"],
            80
        );
        force_due(&state, id);
        let again = ipc(
            &window,
            "grade_review_card",
            json!({"id": id, "grade": "again"}),
        )
        .unwrap();
        assert_eq!(again["card"]["repetitions"], 0);
        assert_eq!(again["card"]["lapses"], 1);
        assert!(again["card"]["intervalDays"].as_f64().unwrap() < 0.007);
        force_due(&state, id);
        let hard = ipc(
            &window,
            "grade_review_card",
            json!({"id": id, "grade": "hard"}),
        )
        .unwrap();
        assert_eq!(hard["card"]["intervalDays"], 2.0);
        assert_eq!(hard["card"]["ease"], 2.15);
        force_due(&state, id);
        let easy = ipc(
            &window,
            "grade_review_card",
            json!({"id": id, "grade": "easy"}),
        )
        .unwrap();
        assert_eq!(easy["card"]["intervalDays"], 5.59);
        assert_eq!(easy["card"]["ease"], 2.3);
        assert_eq!(
            ipc(&window, "get_review_stats", json!({})).unwrap()["retention"],
            60
        );
        let history = ipc(&window, "list_review_history", json!({"cardId": id})).unwrap();
        assert_eq!(history.as_array().unwrap().len(), 4);
        let store = state.store().unwrap();
        let (score, key): (f64, String) = store.conn.query_row("SELECT score, evidence_key FROM learning_node_evidence WHERE kind = 'review' AND node_id = 'prob' ORDER BY id DESC LIMIT 1", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
        assert_eq!(score, 1.0);
        assert_eq!(key, "review-history-4");
        drop(store);
        ipc(
            &window,
            "set_review_card_suspended",
            json!({"id": id, "suspended": true}),
        )
        .unwrap();
        assert!(ipc(&window, "next_review_card", json!({}))
            .unwrap()
            .is_null());
        ipc(
            &window,
            "set_review_card_suspended",
            json!({"id": id, "suspended": false}),
        )
        .unwrap();
        force_due(&state, id);
        assert_eq!(
            ipc(&window, "next_review_card", json!({})).unwrap()["id"],
            id
        );
        ipc(&window, "delete_review_card", json!({"id": id})).unwrap();
        assert!(ipc(&window, "next_review_card", json!({}))
            .unwrap()
            .is_null());
        assert_eq!(
            ipc(&window, "list_review_cards", json!({}))
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            0
        );
        let history = ipc(&window, "list_review_history", json!({"cardId": id})).unwrap();
        assert_eq!(history.as_array().unwrap().len(), 4);
    }

    #[test]
    fn concurrent_grade_is_applied_once_and_reset_clears_review_evidence() {
        let (app, state) = setup();
        seed_plan(&state);
        let card = create(app.handle(), &state, input()).unwrap();
        let mut workers = Vec::new();
        for _ in 0..2 {
            let app = app.handle().clone();
            let state = state.shared();
            workers.push(std::thread::spawn(move || {
                grade(&app, &state, card.id, "good")
            }));
        }
        let outcomes = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(
            outcomes
                .iter()
                .filter(|result| result
                    .as_ref()
                    .is_err_and(|error| error.code == "card_not_due"))
                .count(),
            1
        );
        assert_eq!(history(&state, card.id).unwrap().len(), 1);
        let store = state.store().unwrap();
        let evidence: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM learning_node_evidence WHERE kind = 'review'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(evidence, 1);
        clear_all(&store.conn).unwrap();
        let remaining: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM learning_node_evidence WHERE kind = 'review'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 0);
        assert!(next(&state).unwrap().is_none());
    }

    // P-045：项目删除后 store.rs 按项目 GC 删除 learning_plan_adoptions，
    // 方案回到未采用态但记忆卡仍指向它——原先任何编辑都被「只能关联已采用
    // 的学习方案」拒绝，用户连改错别字都做不到。已关联且未改选的方案必须
    // 允许保留；改选到未采用方案仍拒绝。
    #[test]
    fn review_card_edit_survives_the_plan_losing_its_adoption() {
        let (app, state) = setup();
        seed_plan(&state);
        let card = create(app.handle(), &state, input()).unwrap();
        // 项目删除 → 采用记录被 GC，方案回到未采用态
        state
            .store()
            .unwrap()
            .conn
            .execute("DELETE FROM learning_plan_adoptions WHERE plan_id = 1", [])
            .unwrap();
        // 未变更关联的编辑必须成功，且关联保持不变
        let updated = update(
            app.handle(),
            &state,
            card.id,
            CardInput {
                front: "改过的正面".into(),
                back: "先验概率".into(),
                tag: Some("概率".into()),
                plan_id: Some("plan-1".into()),
                node_id: Some("prob".into()),
            },
        )
        .unwrap();
        assert_eq!(updated.front, "改过的正面");
        assert_eq!(updated.plan_id.as_deref(), Some("plan-1"));
        assert_eq!(updated.node_id.as_deref(), Some("prob"));
        // 改选到未采用方案仍被拒绝
        let rejected = create(
            app.handle(),
            &state,
            CardInput {
                front: "新卡正面".into(),
                back: "新卡答案".into(),
                tag: Some("概率".into()),
                plan_id: Some("plan-1".into()),
                node_id: Some("prob".into()),
            },
        )
        .unwrap_err();
        assert_eq!(rejected.code, "invalid_card_scope");
    }

    // P-069：评分写事务用 BEGIN IMMEDIATE 取写锁——备份导入/VACUUM/重置
    // 的长写事务期间，同步命令在主线程上等待 busy_timeout（10 秒），
    // 窗口被系统标记「未响应」。回归守卫盯住命令声明本身（运行时无法从
    // 返回值观察执行线程）。
    #[test]
    fn review_grade_command_is_declared_async() {
        let source = include_str!("commands.rs");
        let declaration = source
            .split("#[tauri::command")
            .find(|chunk| chunk.contains("pub async fn grade_review_card"))
            .unwrap_or_else(|| panic!("未找到 grade_review_card 的命令声明"));
        assert!(
            declaration.starts_with("(async)]"),
            "grade_review_card 必须标注 #[tauri::command(async)]，否则按 Tauri 2 语义在主线程同步执行，实际：{declaration}"
        );
    }
}
