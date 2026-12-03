pub mod commands;
pub mod config;
#[cfg(test)]
mod tests;

use super::commands::emit;
use super::error::{BackendError, Result};
use super::learning::LearningState;
use super::store::Store;
use rusqlite::{params, Connection, TransactionBehavior};
use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, Runtime};
use time::{format_description::well_known::Rfc3339, Duration, OffsetDateTime};

pub struct GameState {
    learning: LearningState,
}

impl GameState {
    pub fn new(learning: &LearningState) -> Self {
        Self {
            learning: learning.shared(),
        }
    }

    fn store(&self) -> Result<Store> {
        self.learning.store()
    }
}

pub fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS game_pets (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            line TEXT NOT NULL UNIQUE,
            active INTEGER NOT NULL DEFAULT 0,
            level INTEGER NOT NULL DEFAULT 1,
            hunger INTEGER NOT NULL DEFAULT 80,
            cleanliness INTEGER NOT NULL DEFAULT 80,
            mood INTEGER NOT NULL DEFAULT 80,
            career TEXT,
            last_settled_at TEXT NOT NULL DEFAULT '',
            weakened_since TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS game_currency_ledger (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            kind TEXT NOT NULL CHECK (kind IN ('essence', 'vitality')),
            amount INTEGER NOT NULL,
            source_type TEXT NOT NULL,
            ref_id TEXT NOT NULL,
            created_at TEXT NOT NULL,
            UNIQUE (source_type, ref_id)
        );
        CREATE INDEX IF NOT EXISTS game_ledger_kind
            ON game_currency_ledger(kind, created_at);",
    )?;
    Ok(())
}

pub fn clear_all(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM game_pets", [])?;
    conn.execute("DELETE FROM game_currency_ledger", [])?;
    Ok(())
}

fn now() -> Result<OffsetDateTime> {
    Ok(OffsetDateTime::now_utc())
}

fn timestamp(time: OffsetDateTime) -> Result<String> {
    time.format(&Rfc3339)
        .map_err(|_| BackendError::new("internal_error", "激励层时间格式化失败"))
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GamePet {
    pub line: String,
    pub active: bool,
    pub level: i64,
    pub hunger: i64,
    pub cleanliness: i64,
    pub mood: i64,
    pub career: Option<String>,
    pub weakened_since: Option<String>,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GameCurrencies {
    pub essence: i64,
    pub vitality: i64,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GameOverview {
    pub pets: Vec<GamePet>,
    pub currencies: GameCurrencies,
}

/// 图鉴惰性播种：已齐全时是纯读路径，避免高频读命令反复写库
fn ensure_pets(conn: &Connection) -> Result<()> {
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM game_pets", [], |row| row.get(0))?;
    if count >= config::ATTRIBUTE_LINES.len() as i64 {
        return Ok(());
    }
    let now = timestamp(now()?)?;
    for (index, line) in config::ATTRIBUTE_LINES.iter().enumerate() {
        conn.execute(
            "INSERT OR IGNORE INTO game_pets (line, active, level, hunger, cleanliness, mood, career, created_at, updated_at) VALUES (?1, ?2, 1, ?3, ?4, ?5, NULL, ?6, ?6)",
            params![
                line,
                i64::from(index == 0),
                config::INITIAL_HUNGER,
                config::INITIAL_CLEANLINESS,
                config::INITIAL_MOOD,
                now
            ],
        )?;
    }
    Ok(())
}

fn read_pets(conn: &Connection) -> Result<Vec<GamePet>> {
    let mut statement = conn.prepare(
        "SELECT line, active, level, hunger, cleanliness, mood, career, weakened_since FROM game_pets ORDER BY id",
    )?;
    let rows = statement
        .query_map([], |row| {
            Ok(GamePet {
                line: row.get(0)?,
                active: row.get::<_, i64>(1)? != 0,
                level: row.get(2)?,
                hunger: row.get(3)?,
                cleanliness: row.get(4)?,
                mood: row.get(5)?,
                career: row.get(6)?,
                weakened_since: row.get(7)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn read_currencies(conn: &Connection) -> Result<GameCurrencies> {
    let mut statement = conn
        .prepare("SELECT kind, COALESCE(SUM(amount), 0) FROM game_currency_ledger GROUP BY kind")?;
    let mut essence = 0;
    let mut vitality = 0;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for (kind, amount) in rows {
        match kind.as_str() {
            "essence" => essence = amount,
            "vitality" => vitality = amount,
            _ => {}
        }
    }
    Ok(GameCurrencies { essence, vitality })
}

/// 供聚合方（首页 dashboard 等）在既有连接上复用，避免扇出开关连接
pub fn overview_with(conn: &Connection) -> Result<GameOverview> {
    ensure_pets(conn)?;
    settle_pets(conn)?;
    let pets = read_pets(conn)?;
    let currencies = read_currencies(conn)?;
    Ok(GameOverview { pets, currencies })
}

/// 单只宠物的一次惰性结算：按距上次结算的天数衰减（近 24h 有学习入账减半），
/// 任一状态归零进入虚弱、虚弱满 72 小时掉 1 级（保底 1 级）。
/// 返回（饱食，清洁，心情，虚弱标记，等级）
fn settle_pet(
    hunger: i64,
    cleanliness: i64,
    mood: i64,
    level: i64,
    settled_at: &str,
    weakened_since: Option<&str>,
    halved: bool,
    now: OffsetDateTime,
) -> Result<(i64, i64, i64, Option<String>, i64)> {
    let factor = if halved { 0.5 } else { 1.0 };
    // 解析失败（含空串的新宠）视为刚结算，不衰减，只补记结算时间
    let days = OffsetDateTime::parse(settled_at, &Rfc3339)
        .map(|past| (now - past).as_seconds_f64() / 86_400.0)
        .unwrap_or(0.0);
    let decay = |rate: f64| (rate * days * factor).floor() as i64;
    let new_hunger = (hunger - decay(config::DECAY_HUNGER_PER_DAY)).max(0);
    let new_cleanliness = (cleanliness - decay(config::DECAY_CLEANLINESS_PER_DAY)).max(0);
    let new_mood = (mood - decay(config::DECAY_MOOD_PER_DAY)).max(0);
    let mut new_level = level;
    let mut weakened = weakened_since.map(str::to_owned);
    if new_hunger == 0 || new_cleanliness == 0 || new_mood == 0 {
        let marked_at = weakened
            .as_deref()
            .and_then(|mark| OffsetDateTime::parse(mark, &Rfc3339).ok())
            .unwrap_or(now);
        if now - marked_at >= Duration::hours(config::WEAKEN_LEVEL_DOWN_HOURS) {
            new_level = (level - 1).max(1);
            weakened = Some(timestamp(now)?);
        } else if weakened.is_none() {
            weakened = Some(timestamp(now)?);
        }
    } else {
        weakened = None;
    }
    Ok((new_hunger, new_cleanliness, new_mood, weakened, new_level))
}

/// 惰性结算：距上次结算满 1 小时才写库，避免高频读路径写放大
fn settle_pets(conn: &Connection) -> Result<()> {
    let now = now()?;
    // 近 24 小时内有任何学习入账 → 当轮衰减减半（宽限）
    let recent_activity: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM game_currency_ledger WHERE created_at >= ?1)",
        params![timestamp(now - Duration::hours(24))?],
        |row| row.get(0),
    )?;
    let due: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM game_pets WHERE last_settled_at = '' OR last_settled_at < ?1)",
        params![timestamp(
            now - Duration::hours(config::SETTLE_MIN_INTERVAL_HOURS)
        )?],
        |row| row.get(0),
    )?;
    if !due {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    ensure_pets(&tx)?;
    let mut statement = tx.prepare(
        "SELECT id, level, hunger, cleanliness, mood, last_settled_at, weakened_since FROM game_pets",
    )?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, Option<String>>(6)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    for (id, level, hunger, cleanliness, mood, settled_at, weakened_since) in rows {
        let (hunger, cleanliness, mood, weakened, level) = settle_pet(
            hunger,
            cleanliness,
            mood,
            level,
            &settled_at,
            weakened_since.as_deref(),
            recent_activity,
            now,
        )?;
        tx.execute(
            "UPDATE game_pets SET hunger = ?1, cleanliness = ?2, mood = ?3, weakened_since = ?4, level = ?5, last_settled_at = ?6, updated_at = ?6 WHERE id = ?7",
            params![hunger, cleanliness, mood, weakened, level, timestamp(now)?, id],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// 照看动作：喂食/清洁/哄慰各耗 5 能量，对应状态 +40/+40/+30（上限 100）；
/// 全部状态恢复正值时清除虚弱标记（掉级计时重置）
pub fn care_for_pet<R: Runtime>(
    app: &AppHandle<R>,
    state: &GameState,
    line: &str,
    action: &str,
) -> Result<GameOverview> {
    if !config::ATTRIBUTE_LINES.contains(&line) {
        return Err(BackendError::new(
            "invalid_attribute_line",
            "未知的宠物属性线",
        ));
    }
    let amount = match action {
        "feed" => config::CARE_FEED_AMOUNT,
        "clean" => config::CARE_CLEAN_AMOUNT,
        "comfort" => config::CARE_COMFORT_AMOUNT,
        _ => {
            return Err(BackendError::new(
                "invalid_care_action",
                "照看动作必须为喂食、清洁或哄慰",
            ))
        }
    };
    let mut store = state.store()?;
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure_pets(&tx)?;
    let (hunger, cleanliness, mood, vitality): (i64, i64, i64, i64) = tx.query_row(
        "SELECT hunger, cleanliness, mood, (SELECT COALESCE(SUM(amount), 0) FROM game_currency_ledger WHERE kind = 'vitality') FROM game_pets WHERE line = ?1",
        params![line],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    if vitality < config::CARE_COST_VITALITY {
        return Err(BackendError::new(
            "insufficient_vitality",
            "能量不足，无法照看宠物",
        ));
    }
    let now = now()?;
    let ref_id = format!(
        "care-{line}-{action}-{}",
        now.unix_timestamp_nanos() / 1_000_000
    );
    grant(
        &tx,
        "vitality",
        -config::CARE_COST_VITALITY,
        "care",
        &ref_id,
    )?;
    let new_hunger = if action == "feed" {
        (hunger + amount).min(config::STAT_CAP)
    } else {
        hunger
    };
    let new_cleanliness = if action == "clean" {
        (cleanliness + amount).min(config::STAT_CAP)
    } else {
        cleanliness
    };
    let new_mood = if action == "comfort" {
        (mood + amount).min(config::STAT_CAP)
    } else {
        mood
    };
    tx.execute(
        "UPDATE game_pets SET hunger = ?1, cleanliness = ?2, mood = ?3, weakened_since = CASE WHEN ?1 > 0 AND ?2 > 0 AND ?3 > 0 THEN NULL ELSE weakened_since END, updated_at = ?4 WHERE line = ?5",
        params![new_hunger, new_cleanliness, new_mood, timestamp(now)?, line],
    )?;
    let event = Store::event(
        &tx,
        "game.pet_cared",
        json!({ "line": line, "action": action }),
    )?;
    tx.commit()?;
    emit(app, &event);
    overview(state)
}

pub fn overview(state: &GameState) -> Result<GameOverview> {
    let store = state.store()?;
    overview_with(&store.conn)
}

pub fn activate_pet<R: Runtime>(
    app: &tauri::AppHandle<R>,
    state: &GameState,
    line: &str,
) -> Result<GameOverview> {
    if !config::ATTRIBUTE_LINES.contains(&line) {
        return Err(BackendError::new(
            "invalid_attribute_line",
            "未知的宠物属性线",
        ));
    }
    let mut store = state.store()?;
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure_pets(&tx)?;
    tx.execute(
        "UPDATE game_pets SET active = CASE WHEN line = ?1 THEN 1 ELSE 0 END, updated_at = ?2 WHERE active = 1 OR line = ?1",
        params![line, timestamp(now()?)?],
    )?;
    let event = Store::event(&tx, "game.pet_activated", json!({ "line": line }))?;
    tx.commit()?;
    emit(app, &event);
    overview(state)
}

pub fn level_up<R: Runtime>(
    app: &tauri::AppHandle<R>,
    state: &GameState,
    line: &str,
) -> Result<GameOverview> {
    if !config::ATTRIBUTE_LINES.contains(&line) {
        return Err(BackendError::new(
            "invalid_attribute_line",
            "未知的宠物属性线",
        ));
    }
    let mut store = state.store()?;
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure_pets(&tx)?;
    let level: i64 = tx.query_row(
        "SELECT level FROM game_pets WHERE line = ?1",
        params![line],
        |row| row.get(0),
    )?;
    if level >= config::PRE_UNIVERSITY_LEVEL_CAP {
        return Err(BackendError::new(
            "level_cap",
            "预大学段等级已到上限，转职（化形）尚未开放",
        ));
    }
    let cost = config::level_up_cost(level);
    let balance: i64 = tx.query_row(
        "SELECT COALESCE(SUM(amount), 0) FROM game_currency_ledger WHERE kind = 'essence'",
        [],
        |row| row.get(0),
    )?;
    if balance < cost {
        return Err(BackendError::new(
            "insufficient_essence",
            "源能不足，无法升级",
        ));
    }
    // 账本即余额唯一来源：升级消耗以负入账登记，(source_type, ref_id) 幂等
    // 挡住同目标等级重复扣费
    tx.execute(
        "INSERT OR IGNORE INTO game_currency_ledger (kind, amount, source_type, ref_id, created_at) VALUES ('essence', ?1, 'level_up', ?2, ?3)",
        params![-cost, format!("{line}:{}", level + 1), timestamp(now()?)?],
    )?;
    let inserted = tx.last_insert_rowid();
    let changed = tx.execute(
        "UPDATE game_pets SET level = level + 1, updated_at = ?1 WHERE line = ?2 AND level = ?3",
        params![timestamp(now()?)?, line, level],
    )?;
    if inserted == 0 || changed == 0 {
        return Err(BackendError::new("level_up_race", "升级并发冲突，请重试"));
    }
    let event = Store::event(
        &tx,
        "game.pet_level_up",
        json!({ "line": line, "level": level + 1, "cost": cost }),
    )?;
    tx.commit()?;
    emit(app, &event);
    overview(state)
}

/// 单币种入账——供来源域在同一事务内调用；(source_type, ref_id) 幂等去重，
/// 同一行为重复提交不会二次发币
pub(crate) fn grant(
    conn: &Connection,
    kind: &str,
    amount: i64,
    source_type: &str,
    ref_id: &str,
) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO game_currency_ledger (kind, amount, source_type, ref_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![kind, amount, source_type, ref_id, timestamp(now()?)?],
    )?;
    Ok(())
}

/// 专注奖励：实际秒数每满 30 分钟一档，受当日已发额度与上限约束，不为负
pub(crate) fn focus_reward_vitality(actual_seconds: i64, already_today: i64, cap: i64) -> i64 {
    let earned = actual_seconds.div_euclid(1800);
    (cap - already_today).min(earned).max(0)
}
