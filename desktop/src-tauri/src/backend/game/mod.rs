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
use tauri::Runtime;
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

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
        "SELECT line, active, level, hunger, cleanliness, mood, career FROM game_pets ORDER BY id",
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
    let pets = read_pets(conn)?;
    let currencies = read_currencies(conn)?;
    Ok(GameOverview { pets, currencies })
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
