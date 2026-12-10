pub mod commands;
pub mod config;
#[cfg(test)]
mod tests;

use super::commands::emit;
use super::error::{BackendError, Result};
use super::learning::LearningState;
use super::store::{BackendEvent, Store};
use crate::backend::practice::GenerateInput;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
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
            level INTEGER NOT NULL DEFAULT 1 CHECK (level BETWEEN 1 AND 100),
            hunger INTEGER NOT NULL DEFAULT 80 CHECK (hunger BETWEEN 0 AND 100),
            cleanliness INTEGER NOT NULL DEFAULT 80 CHECK (cleanliness BETWEEN 0 AND 100),
            mood INTEGER NOT NULL DEFAULT 80 CHECK (mood BETWEEN 0 AND 100),
            career TEXT,
            appearance_json TEXT NOT NULL DEFAULT '{}',
            carried_skills TEXT NOT NULL DEFAULT '[]',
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
            ON game_currency_ledger(kind, created_at);
        CREATE TABLE IF NOT EXISTS game_dungeon_runs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            line TEXT NOT NULL,
            stage TEXT NOT NULL CHECK (stage IN ('junior', 'senior')),
            status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'completed', 'failed', 'abandoned')),
            current_layer INTEGER NOT NULL DEFAULT 1,
            total_layers INTEGER NOT NULL CHECK (total_layers > 0),
            lives INTEGER NOT NULL CHECK (lives >= 0),
            layer_kind TEXT NOT NULL DEFAULT 'normal' CHECK (layer_kind IN ('normal', 'reward', 'punish', 'absolute')),
            layer_set_id INTEGER,
            reward_essence INTEGER NOT NULL DEFAULT 0,
            reward_vitality INTEGER NOT NULL DEFAULT 0,
            absolute_hit INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS game_inventory (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            item_id TEXT NOT NULL,
            carried INTEGER NOT NULL DEFAULT 0,
            acquired_via TEXT NOT NULL,
            count INTEGER NOT NULL DEFAULT 1,
            created_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS game_gacha_state (
            pool TEXT PRIMARY KEY,
            five_pity INTEGER NOT NULL DEFAULT 0,
            four_pity INTEGER NOT NULL DEFAULT 0,
            guaranteed_up INTEGER NOT NULL DEFAULT 0,
            fate_point INTEGER NOT NULL DEFAULT 0,
            user_seed TEXT NOT NULL DEFAULT '',
            total_pulls INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS game_gacha_history (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            pool TEXT NOT NULL,
            seed TEXT NOT NULL,
            item_id TEXT NOT NULL,
            stars INTEGER NOT NULL,
            is_up INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS game_skills (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            line TEXT NOT NULL,
            skill_id TEXT NOT NULL UNIQUE,
            unlocked_at TEXT NOT NULL
        );",
    )?;
    migrate_v11(conn)?;
    // v14（S8/⑤）：降难重试标记——该层奖励减半（幂等补列，先于 ensure 使用）
    crate::backend::store::ensure_column(
        conn,
        "game_dungeon_runs",
        "reward_halved",
        "reward_halved INTEGER NOT NULL DEFAULT 0",
    )?;
    Ok(())
}

/// v11 迁移（计划 §10.3）：给既有库补 CHECK 约束、单活跃秘境部分唯一索引、
/// 库存同名聚合；并把「遇过绝对限定层且已结算」的运行补发绝·星陨核（S3）。
/// 重建表按官方 12 步包进一个事务（§7.2/§10.3 三条硬规则）：关外键在
/// 事务之外、`foreign_key_check` 在提交之前、顺序为建新表→拷数据→删旧表→
/// 改名（v7 的「先建新表」顺序是对的，这里沿用并补上它缺的事务与检查）
fn migrate_v11(conn: &Connection) -> Result<()> {
    let pets_has_check: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'game_pets' AND sql LIKE '%CHECK%level BETWEEN 1 AND 100%')",
        [],
        |row| row.get(0),
    )?;
    let runs_has_check: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'game_dungeon_runs' AND sql LIKE '%CHECK%status%')",
        [],
        |row| row.get(0),
    )?;
    if !pets_has_check || !runs_has_check {
        // 空库（首启）由上面的 CREATE IF NOT EXISTS 直接建成新形态，无需重建
        let pets = format!(
            "CREATE TABLE game_pets_v11 (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                line TEXT NOT NULL UNIQUE,
                active INTEGER NOT NULL DEFAULT 0,
                level INTEGER NOT NULL DEFAULT 1 CHECK (level BETWEEN 1 AND 100),
                hunger INTEGER NOT NULL DEFAULT 80 CHECK (hunger BETWEEN 0 AND 100),
                cleanliness INTEGER NOT NULL DEFAULT 80 CHECK (cleanliness BETWEEN 0 AND 100),
                mood INTEGER NOT NULL DEFAULT 80 CHECK (mood BETWEEN 0 AND 100),
                career TEXT,
                appearance_json TEXT NOT NULL DEFAULT '{{}}',
                carried_skills TEXT NOT NULL DEFAULT '[]',
                last_settled_at TEXT NOT NULL DEFAULT '',
                weakened_since TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            INSERT INTO game_pets_v11 (
                id, line, active, level, hunger, cleanliness, mood, career,
                appearance_json, carried_skills, last_settled_at, weakened_since, created_at, updated_at
            )
            SELECT id, line, active,
                MIN(MAX(level, 1), 100),
                MIN(MAX(hunger, 0), 100),
                MIN(MAX(cleanliness, 0), 100),
                MIN(MAX(mood, 0), 100),
                career, appearance_json, carried_skills, last_settled_at, weakened_since, created_at, updated_at
            FROM game_pets;
            DROP TABLE game_pets;
            ALTER TABLE game_pets_v11 RENAME TO game_pets;"
        );
        let runs = String::from(
            "CREATE TABLE game_dungeon_runs_v11 (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                line TEXT NOT NULL,
                stage TEXT NOT NULL CHECK (stage IN ('junior', 'senior')),
                status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'completed', 'failed', 'abandoned')),
                current_layer INTEGER NOT NULL DEFAULT 1,
                total_layers INTEGER NOT NULL CHECK (total_layers > 0),
                lives INTEGER NOT NULL CHECK (lives >= 0),
                layer_kind TEXT NOT NULL DEFAULT 'normal' CHECK (layer_kind IN ('normal', 'reward', 'punish', 'absolute')),
                layer_set_id INTEGER,
                reward_essence INTEGER NOT NULL DEFAULT 0,
                reward_vitality INTEGER NOT NULL DEFAULT 0,
                absolute_hit INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            INSERT INTO game_dungeon_runs_v11 (
                id, line, stage, status, current_layer, total_layers, lives, layer_kind,
                layer_set_id, reward_essence, reward_vitality, absolute_hit, created_at, updated_at
            )
            SELECT id, line, stage, status,
                MIN(MAX(current_layer, 1), total_layers + 1),
                total_layers,
                MAX(lives, 0),
                layer_kind,
                layer_set_id, reward_essence, reward_vitality, absolute_hit, created_at, updated_at
            FROM game_dungeon_runs;
            DROP TABLE game_dungeon_runs;
            ALTER TABLE game_dungeon_runs_v11 RENAME TO game_dungeon_runs;",
        );
        let mut batch = String::from("PRAGMA foreign_keys = OFF;\nBEGIN IMMEDIATE;\n");
        if !pets_has_check {
            batch.push_str(&pets);
            batch.push('\n');
        }
        if !runs_has_check {
            batch.push_str(&runs);
            batch.push('\n');
        }
        // 官方第 10 步：提交前核验外键（game 表没有入向外键，此处为护栏）
        batch.push_str("PRAGMA foreign_key_check;\nCOMMIT;\nPRAGMA foreign_keys = ON;");
        conn.execute_batch(&batch)?;
        let violations: i64 =
            conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })?;
        if violations > 0 {
            return Err(BackendError::new(
                "migration_failed",
                "数据库迁移后的外键校验未通过，请从备份恢复后重试",
            ));
        }
    }
    // 单活跃秘境：先把多余 active（保留最新一条）标记为放弃，再由数据库兜底
    conn.execute(
        "UPDATE game_dungeon_runs SET status = 'abandoned', updated_at = ?1 WHERE status = 'active' AND id NOT IN (SELECT MAX(id) FROM game_dungeon_runs WHERE status = 'active')",
        params![timestamp(now()?)?],
    )?;
    conn.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS game_one_active_dungeon
            ON game_dungeon_runs(status) WHERE status = 'active';",
    )?;
    // 库存同名聚合：仅在存在重名行时合并一次（保留最早行，计数求和、携带取或）
    let has_duplicates: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM game_inventory GROUP BY item_id HAVING COUNT(*) > 1)",
        [],
        |row| row.get(0),
    )?;
    if has_duplicates {
        conn.execute_batch(
            "UPDATE game_inventory SET
                count = (SELECT COALESCE(SUM(d.count), 0) FROM game_inventory d WHERE d.item_id = game_inventory.item_id),
                carried = (SELECT MAX(d.carried) FROM game_inventory d WHERE d.item_id = game_inventory.item_id)
             WHERE id IN (SELECT MIN(id) FROM game_inventory GROUP BY item_id);
             DELETE FROM game_inventory WHERE id NOT IN (SELECT MIN(id) FROM game_inventory GROUP BY item_id);",
        )?;
    }
    // S3：为「遇过绝对限定层且该层已结算」的运行补发绝·星陨核；账本标记
    // absolute-drop-{run_id} 是「每安装一次」的持久判定（与运行期同一口径）
    let missed: Vec<i64> = {
        let mut statement = conn.prepare(
            "SELECT id FROM game_dungeon_runs WHERE absolute_hit = 1 AND status != 'active'",
        )?;
        let rows = statement
            .query_map([], |row| row.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows
    };
    for run_id in missed {
        let marker = format!("absolute-drop-{run_id}");
        let inserted = conn.execute(
            "INSERT OR IGNORE INTO game_currency_ledger (kind, amount, source_type, ref_id, created_at) VALUES ('vitality', 0, 'absolute_drop', ?1, ?2)",
            params![marker, timestamp(now()?)?],
        )?;
        if inserted > 0 {
            insert_inventory(conn, "eq-absolute", "absolute-compensation")?;
        }
    }
    Ok(())
}

pub fn clear_all(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM game_pets", [])?;
    conn.execute("DELETE FROM game_currency_ledger", [])?;
    conn.execute("DELETE FROM game_dungeon_runs", [])?;
    conn.execute("DELETE FROM game_inventory", [])?;
    conn.execute("DELETE FROM game_gacha_state", [])?;
    conn.execute("DELETE FROM game_gacha_history", [])?;
    // D-09（S1）：技能表一并清空——此前漏掉，重置后 1 级宠物仍可携带高级技能
    conn.execute("DELETE FROM game_skills", [])?;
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
    /// G-17（S2）：当前捏脸参数（appearance_json 解析），养成所标当前选中态
    pub appearance: serde_json::Value,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GameCurrencies {
    pub essence: i64,
    pub vitality: i64,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GameLedgerEntry {
    pub id: i64,
    pub kind: String,
    pub amount: i64,
    pub source_type: String,
    pub ref_id: String,
    pub created_at: String,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GameAchievementEvidence {
    pub dungeon_runs: i64,
    pub completed_dungeons: i64,
    pub five_star_pulls: i64,
    pub essence_earned: i64,
    pub vitality_earned: i64,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GameOverview {
    pub pets: Vec<GamePet>,
    pub currencies: GameCurrencies,
    /// G-17（S2）：捏脸白名单与中文标签由后端下发，前端不再硬编码英文键值
    pub appearance_rules: serde_json::Value,
    pub achievement_evidence: GameAchievementEvidence,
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
        "SELECT line, active, level, hunger, cleanliness, mood, career, weakened_since, appearance_json FROM game_pets ORDER BY id",
    )?;
    let rows = statement
        .query_map([], |row| {
            let appearance_json: String = row.get(8)?;
            Ok(GamePet {
                line: row.get(0)?,
                active: row.get::<_, i64>(1)? != 0,
                level: row.get(2)?,
                hunger: row.get(3)?,
                cleanliness: row.get(4)?,
                mood: row.get(5)?,
                career: row.get(6)?,
                weakened_since: row.get(7)?,
                appearance: serde_json::from_str(&appearance_json)
                    .unwrap_or(serde_json::Value::Null),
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

fn read_achievement_evidence(conn: &Connection) -> Result<GameAchievementEvidence> {
    conn.query_row(
        "SELECT
            (SELECT COUNT(*) FROM game_dungeon_runs),
            (SELECT COUNT(*) FROM game_dungeon_runs WHERE status = 'completed'),
            (SELECT COUNT(*) FROM game_gacha_history WHERE stars >= 5),
            (SELECT COALESCE(SUM(amount), 0) FROM game_currency_ledger WHERE kind = 'essence' AND amount > 0),
            (SELECT COALESCE(SUM(amount), 0) FROM game_currency_ledger WHERE kind = 'vitality' AND amount > 0)",
        [],
        |row| {
            Ok(GameAchievementEvidence {
                dungeon_runs: row.get(0)?,
                completed_dungeons: row.get(1)?,
                five_star_pulls: row.get(2)?,
                essence_earned: row.get(3)?,
                vitality_earned: row.get(4)?,
            })
        },
    )
    .map_err(Into::into)
}

/// 供聚合方（首页 dashboard 等）在既有连接上复用，避免扇出开关连接
pub fn overview_with(conn: &Connection) -> Result<GameOverview> {
    ensure_pets(conn)?;
    settle_pets(conn)?;
    let pets = read_pets(conn)?;
    let currencies = read_currencies(conn)?;
    let appearance_rules = serde_json::json!(config::APPEARANCE_KEYS
        .iter()
        .map(|(key, values)| {
            serde_json::json!({
                "key": key,
                "label": config::appearance_key_label(key),
                "values": values
                    .iter()
                    .map(|value| serde_json::json!({
                        "id": value,
                        "label": config::appearance_value_label(key, value),
                    }))
                    .collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>());
    Ok(GameOverview {
        pets,
        currencies,
        appearance_rules,
        achievement_evidence: read_achievement_evidence(conn)?,
    })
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
    decay_factor: f64,
    now: OffsetDateTime,
) -> Result<(i64, i64, i64, Option<String>, i64)> {
    settle_pet_with_delay(
        hunger,
        cleanliness,
        mood,
        level,
        settled_at,
        weakened_since,
        decay_factor,
        now,
        0,
    )
}

/// ⑤/G-09（S4）：同上，另接受携带的 DelayBonusHours（虚弱掉级延缓）。
/// decay_factor：①/S4 采用 0（当天有入账，不衰减）或 1（全额衰减）
fn settle_pet_with_delay(
    hunger: i64,
    cleanliness: i64,
    mood: i64,
    level: i64,
    settled_at: &str,
    weakened_since: Option<&str>,
    decay_factor: f64,
    now: OffsetDateTime,
    delay_hours: i64,
) -> Result<(i64, i64, i64, Option<String>, i64)> {
    let factor = decay_factor;
    // 解析失败（含空串的新宠）视为刚结算，不衰减，只补记结算时间。
    // D-07（S1）：时钟回拨使 past 晚于 now 时 days 必须钳到 0——负天数会让
    // 衰减反向增涨且无上限；大幅前拨按单次计入上限收敛（§7.4，可配置）
    let days = OffsetDateTime::parse(settled_at, &Rfc3339)
        .map(|past| {
            ((now - past).as_seconds_f64() / 86_400.0)
                .max(0.0)
                .min(config::SETTLE_MAX_CATCHUP_DAYS as f64)
        })
        .unwrap_or(0.0);
    let decay = |rate: f64| (rate * days * factor).floor() as i64;
    let new_hunger = (hunger - decay(config::DECAY_HUNGER_PER_DAY)).clamp(0, config::STAT_CAP);
    let new_cleanliness =
        (cleanliness - decay(config::DECAY_CLEANLINESS_PER_DAY)).clamp(0, config::STAT_CAP);
    let new_mood = (mood - decay(config::DECAY_MOOD_PER_DAY)).clamp(0, config::STAT_CAP);
    let mut new_level = level;
    let mut weakened = weakened_since.map(str::to_owned);
    if new_hunger == 0 || new_cleanliness == 0 || new_mood == 0 {
        let marked_at = weakened
            .as_deref()
            .and_then(|mark| OffsetDateTime::parse(mark, &Rfc3339).ok())
            .unwrap_or(now);
        // G-09（S4）：携带的延缓效果加到虚弱计时上
        if now - marked_at >= Duration::hours(config::WEAKEN_LEVEL_DOWN_HOURS + delay_hours.max(0))
        {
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
    // ①（S4/B 方案）：当天（本地日历日，§7.5）有学习入账则当天不衰减；否则
    // 全额衰减——门槛更低、惩罚不再叠加（多邻国门槛降低 → 七日连胜 +40%）
    let local = crate::backend::store::now_local();
    let local_midnight_utc = local
        .replace_time(time::Time::MIDNIGHT)
        .to_offset(time::UtcOffset::UTC);
    let today_threshold = timestamp(local_midnight_utc)?;
    let _ = &today_threshold;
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
        // ①：当天有入账 → 不衰减（factor 0）；结算上限 7 天已进 settle_pet。
        // created_at 为 UTC，比较基准用本地零点的 UTC 时点
        let today_income: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM game_currency_ledger WHERE created_at >= ?1 AND amount > 0)",
                params![today_threshold],
                |row| row.get(0),
            )
            .unwrap_or(false);
        let decay_factor = if today_income { 0.0 } else { 1.0 };
        let (hunger, cleanliness, mood, weakened, level) = settle_pet(
            hunger,
            cleanliness,
            mood,
            level,
            &settled_at,
            weakened_since.as_deref(),
            decay_factor,
            now,
        )?;
        tx.execute(
            // D-07（S1）：last_settled_at 只增不减——时钟回拨后回写更早的
            // 时间戳会让下一轮把「倒流区间」重新衰减一遍
            "UPDATE game_pets SET hunger = ?1, cleanliness = ?2, mood = ?3, weakened_since = ?4, level = ?5, last_settled_at = MAX(last_settled_at, ?6), updated_at = MAX(updated_at, ?6) WHERE id = ?7",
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
    request_id: Option<String>,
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
    // B-s8（S1）：状态已满是预期结果（stat_full），不扣费——旧实现先扣 5 能量
    // 再把已经满的状态加到上限，白扣
    let full = match action {
        "feed" => hunger >= config::STAT_CAP,
        "clean" => cleanliness >= config::STAT_CAP,
        _ => mood >= config::STAT_CAP,
    };
    if full {
        return Err(BackendError::new("stat_full", "该项状态已满，无需照看"));
    }
    if vitality < config::CARE_COST_VITALITY {
        return Err(BackendError::new(
            "insufficient_vitality",
            "能量不足，无法照看宠物",
        ));
    }
    let now = now()?;
    // S1：requestId 幂等键——同一请求重试不再二次扣费；缺省回退时间戳
    // （旧客户端/测试口径）
    let ref_id = format!(
        "care-{line}-{action}-{}",
        request_id
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| (now.unix_timestamp_nanos() / 1_000_000).to_string())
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
    app: &AppHandle<R>,
    state: &GameState,
    line: &str,
    times: i64,
    request_id: Option<String>,
) -> Result<GameOverview> {
    if !config::ATTRIBUTE_LINES.contains(&line) {
        return Err(BackendError::new(
            "invalid_attribute_line",
            "未知的宠物属性线",
        ));
    }
    if !(1..=config::LEVEL_UP_MAX_TIMES).contains(&times) {
        return Err(BackendError::new(
            "invalid_level_up_times",
            "单次升级的级数必须在 1 到 10 之间",
        ));
    }
    let mut store = state.store()?;
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure_pets(&tx)?;
    let mut level: i64 = tx.query_row(
        "SELECT level FROM game_pets WHERE line = ?1",
        params![line],
        |row| row.get(0),
    )?;
    // S1（§6.2.2/§7.8）：批量升级在同一个事务内逐级推进，每级一个独立幂等键
    // `level-up-{line}-{目标级}-{批次}`——同批次重放不重复扣费，直接跳到下一级
    let batch = match request_id.filter(|value| !value.is_empty()) {
        Some(value) => value,
        None => format!("ts-{}", timestamp(now()?)?),
    };
    let batch_ref = format!("level-up-batch-{line}-{batch}");
    // 批次完成标记：重试整批时直接返回现状。没有这层标记，重放会从「新等级」
    // 继续往上升级（第一次成功把等级抬高，重放按新等级再计费）
    let batch_done: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM game_currency_ledger WHERE source_type = 'level_up_batch' AND ref_id = ?1)",
        params![batch_ref],
        |row| row.get(0),
    )?;
    if batch_done {
        drop(tx);
        drop(store);
        return overview(state);
    }
    // ⑭（S6）：转职后上限 100（CAREER_LEVEL_CAP）；未转职 60
    // （PRE_UNIVERSITY_LEVEL_CAP，level_cap 指引转职）
    let career: Option<String> = tx.query_row(
        "SELECT career FROM game_pets WHERE line = ?1",
        params![line],
        |row| row.get(0),
    )?;
    let level_cap = if career.is_some() {
        config::CAREER_LEVEL_CAP
    } else {
        config::PRE_UNIVERSITY_LEVEL_CAP
    };
    // 起步就在上限：返回 level_cap（指引转职）；部分升级后触顶则算成功，
    // 下一次调用自然返回 level_cap
    if level >= level_cap {
        return Err(BackendError::new(
            "level_cap",
            if career.is_some() {
                "已到门类等级上限（100 级）"
            } else {
                // D-01/S0：转职已开放，上限文案必须指引到真实出口，不再写「尚未开放」
                "已到预大学段上限，请前往养成所转职"
            },
        ));
    }
    let mut last_cost = 0;
    let mut unlocked_names: Vec<String> = Vec::new();
    for _step in 0..times {
        if level >= level_cap {
            break;
        }
        let target = level + 1;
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
        // 挡住同批次内同目标级重复扣费
        tx.execute(
            "INSERT OR IGNORE INTO game_currency_ledger (kind, amount, source_type, ref_id, created_at) VALUES ('essence', ?1, 'level_up', ?2, ?3)",
            params![-cost, format!("level-up-{line}-{target}-{batch}"), timestamp(now()?)?],
        )?;
        let inserted = tx.last_insert_rowid();
        let changed = tx.execute(
            "UPDATE game_pets SET level = level + 1, updated_at = ?1 WHERE line = ?2 AND level = ?3",
            params![timestamp(now()?)?, line, level],
        )?;
        if inserted == 0 {
            // 同批次重放：该目标级已在先前请求里扣过费、升过级，跳过
            continue;
        }
        if changed == 0 {
            return Err(BackendError::new("level_up_race", "升级并发冲突，请重试"));
        }
        unlocked_names.extend(unlock_skills_for_level(&tx, line, target)?);
        level = target;
        last_cost = cost;
    }
    if level >= level_cap && career.is_none() {
        return Err(BackendError::new(
            "level_cap",
            "已到预大学段上限，请前往养成所转职",
        ));
    }
    // 批次完成标记（与升级同事务）：整批重试时在函数入口直接返回现状
    tx.execute(
        "INSERT OR IGNORE INTO game_currency_ledger (kind, amount, source_type, ref_id, created_at) VALUES ('vitality', 0, 'level_up_batch', ?1, ?2)",
        params![batch_ref, timestamp(now()?)?],
    )?;
    let event = Store::event(
        &tx,
        "game.pet_level_up",
        json!({ "line": line, "level": level, "cost": last_cost, "unlockedSkills": unlocked_names }),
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
) -> Result<Option<BackendEvent>> {
    let inserted = conn.execute(
        "INSERT OR IGNORE INTO game_currency_ledger (kind, amount, source_type, ref_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![kind, amount, source_type, ref_id, timestamp(now()?)?],
    )?;
    // G-10（S2）：真正入账的「收入」写 game.reward_granted 并把事件返回给
    // 调用方——事件随调用方自己的事件在 commit 后一起 emit（终态先落盘再
    // 发送）；被幂等去重的调用不写事件；扣费（负额）不发
    if inserted > 0 && amount > 0 {
        return Ok(Some(Store::event(
            conn,
            "game.reward_granted",
            json!({ "kind": kind, "amount": amount, "sourceType": source_type }),
        )?));
    }
    Ok(None)
}

/// 激励层「收入」入账的降级封装（§7.7/D-12）：入账失败不传播到学习调用方
/// ——复习、练习、打卡、专注的学习事务照常提交；缺失的奖励记
/// `game.reward_missed` 事件（尽力而为，事件写失败同样不传播）。
/// 只用于收入入账；扣费类必须用严格的 grant 保证账目一致
pub(crate) fn grant_relaxed(
    conn: &Connection,
    kind: &str,
    amount: i64,
    source_type: &str,
    ref_id: &str,
) -> Result<Vec<crate::backend::store::BackendEvent>> {
    match grant(conn, kind, amount, source_type, ref_id) {
        Ok(Some(event)) => Ok(vec![event]),
        Ok(None) => Ok(Vec::new()),
        Err(error) => {
            eprintln!(
                "grant_relaxed: {source_type}/{ref_id} 入账失败（{}：{}）",
                error.code, error.message
            );
            let missed = Store::event(
                conn,
                "game.reward_missed",
                json!({
                    "sourceType": source_type,
                    "refId": ref_id,
                    "kind": kind,
                    "amount": amount,
                }),
            )?;
            Ok(vec![missed])
        }
    }
}

/// 专注奖励：实际秒数每满 30 分钟一档（速率取配置 GRANT_FOCUS_PER30_VITALITY，
/// G-20/S4 修正——原先速率硬编码 1，配置调了没效果），受当日已发额度与上限
/// 约束，不为负
pub(crate) fn focus_reward_vitality(
    actual_seconds: i64,
    already_today: i64,
    cap: i64,
    per30: i64,
) -> i64 {
    let earned = actual_seconds.div_euclid(1800) * per30;
    (cap - already_today).min(earned).max(0)
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DungeonRun {
    pub id: i64,
    pub line: String,
    pub stage: String,
    pub status: String,
    pub current_layer: i64,
    pub total_layers: i64,
    pub lives: i64,
    pub layer_kind: String,
    pub layer_set_id: Option<i64>,
    pub reward_essence: i64,
    pub reward_vitality: i64,
    pub absolute_hit: bool,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DungeonState {
    pub run: Option<DungeonRun>,
    /// G-12（S2）：最近 10 次秘境（含本次），按时间倒序
    pub history: Vec<DungeonRun>,
}

fn roll_u64() -> Result<u64> {
    // CSPRNG 批次标识取 48 bit 做层类型掷签；秘境奖励按层固定公式，不依赖可复现种子
    let token = crate::backend::random::token("")?;
    let mut value = 0u64;
    for (index, byte) in token.as_bytes().iter().take(8).enumerate() {
        value |= (((*byte as u16) % 64) as u64) << (index * 6);
    }
    Ok(value)
}

fn roll_layer_kind(seed: u64, layer: i64) -> &'static str {
    if layer == 1 {
        return "normal";
    }
    let roll = (seed % 10_000) as f64 / 10_000.0;
    let absolute = config::DUNGEON_ABSOLUTE_LAYER_CHANCE;
    let punish = absolute + config::DUNGEON_PUNISH_LAYER_CHANCE;
    let reward = punish + config::DUNGEON_REWARD_LAYER_CHANCE;
    if roll < absolute {
        "absolute"
    } else if roll < punish {
        "punish"
    } else if roll < reward {
        "reward"
    } else {
        "normal"
    }
}

/// 层类型 → 随机出题难度档（提示词口径，登记表第八节）
fn layer_difficulty(kind: &str) -> &'static str {
    match kind {
        "punish" | "absolute" => "comprehensive",
        "reward" => "advanced",
        _ => "adaptive",
    }
}

fn dungeon_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DungeonRun> {
    Ok(DungeonRun {
        id: row.get(0)?,
        line: row.get(1)?,
        stage: row.get(2)?,
        status: row.get(3)?,
        current_layer: row.get(4)?,
        total_layers: row.get(5)?,
        lives: row.get(6)?,
        layer_kind: row.get(7)?,
        layer_set_id: row.get(8)?,
        reward_essence: row.get(9)?,
        reward_vitality: row.get(10)?,
        absolute_hit: row.get::<_, i64>(11)? != 0,
    })
}

const DUNGEON_RUN_COLUMNS: &str =
    "id, line, stage, status, current_layer, total_layers, lives, layer_kind, layer_set_id, reward_essence, reward_vitality, absolute_hit";

pub fn dungeon_state(state: &GameState) -> Result<DungeonState> {
    let store = state.store()?;
    let run = store
        .conn
        .query_row(
            &format!(
                "SELECT {DUNGEON_RUN_COLUMNS} FROM game_dungeon_runs ORDER BY id DESC LIMIT 1"
            ),
            [],
            dungeon_row,
        )
        .optional()?;
    let mut history_statement = store.conn.prepare(&format!(
        "SELECT {DUNGEON_RUN_COLUMNS} FROM game_dungeon_runs ORDER BY id DESC LIMIT 10"
    ))?;
    let history = history_statement
        .query_map([], dungeon_row)?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(DungeonState { run, history })
}

/// 开启秘境：同一时刻只允许一个进行中的秘境；首层固定普通层并同步生成
/// 随机题组（5 题，宽限难度档）
pub fn start_dungeon<R: Runtime>(
    app: &AppHandle<R>,
    practice: &crate::backend::practice::PracticeState,
    state: &GameState,
    line: &str,
    stage: &str,
) -> Result<DungeonState> {
    if !config::ATTRIBUTE_LINES.contains(&line) {
        return Err(BackendError::new(
            "invalid_attribute_line",
            "未知的宠物属性线",
        ));
    }
    // B-s4（S1）：学段白名单——此前原样进入出题提示词；practice 侧已有
    // 同口径白名单（S0-②），这里是命令边界的第一道
    if !["junior", "senior"].contains(&stage) {
        return Err(BackendError::new(
            "invalid_dungeon_stage",
            "秘境学段只能是 junior（初中）或 senior（高中）",
        ));
    }
    let store = state.store()?;
    // §7.8（S1）：历史上有 failed 的旧运行时先自动标记为放弃，让用户直接
    // 开新秘境（失败态的「放弃」在 S0-③ 已放开，这里消灭开启前的手动一步）
    store.conn.execute(
        "UPDATE game_dungeon_runs SET status = 'abandoned', updated_at = ?1 WHERE status = 'failed'",
        params![timestamp(now()?)?],
    )?;
    let active: bool = store.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM game_dungeon_runs WHERE status = 'active')",
        [],
        |row| row.get(0),
    )?;
    if active {
        return Err(BackendError::new(
            "dungeon_active",
            "已有进行中的秘境，请先完成或放弃",
        ));
    }
    let now = timestamp(now()?)?;
    // 携带技能的秘境生命加成计入初始生命
    let lives = config::DUNGEON_LIVES + carry_effects(&store.conn, line)?.dungeon_life_bonus;
    let layer_kind = roll_layer_kind(roll_u64()?, 1);
    // 原子性：先出题后建行——无可用供应商时 generate 报错，不残留孤儿秘境行
    let detail = crate::backend::practice::generate(
        app,
        practice,
        // 运行行尚未创建，归属在建行后回填（见下方 UPDATE）
        random_layer_input(line, stage, layer_kind, 0, false),
    )?;
    store.conn.execute(
        "INSERT INTO game_dungeon_runs (line, stage, status, current_layer, total_layers, lives, layer_kind, layer_set_id, created_at, updated_at) VALUES (?1, ?2, 'active', 1, ?3, ?4, 'normal', ?5, ?6, ?6)",
        params![
            line,
            stage,
            config::DUNGEON_TOTAL_LAYERS,
            lives,
            detail.set.id,
            now
        ],
    )?;
    let run_id = store.conn.last_insert_rowid();
    // D-14（S1）：首层题组的归属在建行后回填（出题先于建行，见上方原子性注释）
    store.conn.execute(
        "UPDATE practice_sets SET dungeon_run_id = ?1 WHERE id = ?2",
        params![run_id, detail.set.id],
    )?;
    let event = Store::event(
        &store.conn,
        "game.dungeon_started",
        json!({ "runId": run_id, "line": line, "setId": detail.set.id }),
    )?;
    drop(store);
    emit(app, &event);
    dungeon_state(state)
}

fn random_layer_input(
    line: &str,
    stage: &str,
    kind: &str,
    run_id: i64,
    retry_lower: bool,
) -> GenerateInput {
    GenerateInput {
        plan_id: None,
        stage_id: None,
        node_id: None,
        count: Some(config::DUNGEON_QUESTIONS_PER_LAYER),
        // ⑤（S8）：降难重试层固定基础难度；普通层按层型档位
        difficulty: Some(if retry_lower {
            "basic".into()
        } else {
            layer_difficulty(kind).into()
        }),
        feedback_mode: Some("immediate".into()),
        kinds: Some(vec![
            "choice".into(),
            "fill".into(),
            "short".into(),
            "essay".into(),
        ]),
        mode: Some("random".into()),
        variant_of: None,
        time_limit_minutes: None,
        pass_score_percent: None,
        subject_line: Some(line.to_owned()),
        subject_stage: Some(stage.to_owned()),
        // D-14（S1）：题组归属——练习页据此把它隔离出历史，作答校验据此
        // 限制「所属运行正在进行且是当前层」
        dungeon_run_id: Some(run_id),
    }
}

/// 层结算：答错题数扣生命；生命归零秘境失败（已得奖励保留）；
/// 通关到顶层外则秘境完成。逐层奖励即时入账；下一层题组由 ensure 命令生成
pub fn settle_dungeon_layer<R: Runtime>(
    app: &AppHandle<R>,
    state: &GameState,
    run_id: i64,
) -> Result<DungeonState> {
    let mut store = state.store()?;
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let run = tx
        .query_row(
            &format!(
                "SELECT {DUNGEON_RUN_COLUMNS} FROM game_dungeon_runs WHERE id = ?1 AND status = 'active'"
            ),
            params![run_id],
            dungeon_row,
        )
        .optional()?
        .ok_or_else(|| BackendError::new("dungeon_not_active", "秘境不在进行中"))?;
    let set_id = run
        .layer_set_id
        .ok_or_else(|| BackendError::new("dungeon_no_layer", "当前层尚未生成题组"))?;
    let (set_status, _score, _max, _total): (String, f64, f64, i64) = tx.query_row(
        "SELECT status, score, max_score, total_questions FROM practice_sets WHERE id = ?1",
        params![set_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    if set_status != "completed" {
        return Err(BackendError::new(
            "dungeon_layer_incomplete",
            "当前层题组尚未完成",
        ));
    }
    let wrong: i64 = tx.query_row(
        "SELECT COUNT(*) FROM practice_answers WHERE set_id = ?1 AND status = 'done' AND correct = 0",
        params![set_id],
        |row| row.get(0),
    )?;
    let base_lives = (run.lives - wrong).max(0);
    // ④（S8）：连对回护——本层最长连对 ≥ 阈值（默认 3）时结算回 1 生命，
    // 每层至多一次（本题组逐答顺序判定）
    let streak: i64 = tx.query_row(
        "SELECT COUNT(*) FROM practice_answers WHERE set_id = ?1 AND status = 'done'",
        params![set_id],
        |row| row.get(0),
    )?;
    let _ = streak;
    let max_streak: i64 = tx.query_row(
        "SELECT COALESCE(MAX(streak), 0) FROM (
            SELECT correct, COUNT(*) FILTER (WHERE correct) AS streak FROM (
                SELECT correct, ROW_NUMBER() OVER (ORDER BY id) - ROW_NUMBER() OVER (PARTITION BY correct ORDER BY id) AS grp
                FROM practice_answers WHERE set_id = ?1 AND status = 'done' AND question_id IN (SELECT id FROM practice_questions WHERE set_id = ?1)
            ) GROUP BY correct, grp
        ) WHERE correct = 1",
        params![set_id],
        |row| row.get(0),
    )?;
    // 回护仅在本层有扣命时生效（wrong > 0），恢复 1 点、每层至多一次
    let streak_guard = max_streak >= config::DUNGEON_STREAK_GUARD_THRESHOLD && wrong > 0;
    let lives = if streak_guard {
        base_lives + 1
    } else {
        base_lives
    };
    // ⑰（S4/C 方案）：秘境不发源能——「源能只来自学习新知识」的产品规则
    // 保住；等值并入能量（G-19）
    let essence_fold = config::DUNGEON_LAYER_ESSENCE_BASE
        + config::DUNGEON_LAYER_ESSENCE_PER_LAYER * run.current_layer;
    let mut vitality = run.reward_vitality
        + config::DUNGEON_LAYER_VITALITY_BASE
        + config::DUNGEON_LAYER_VITALITY_PER_LAYER * run.current_layer
        + essence_fold;
    let essence = run.reward_essence;
    if run.layer_kind == "reward" {
        vitality += config::DUNGEON_REWARD_LAYER_BONUS_VITALITY;
    }
    // ⑯（S8）：惩罚关改「挑战关」——更难且奖励更高，不做剥夺
    if run.layer_kind == "punish" {
        vitality += config::DUNGEON_CHALLENGE_LAYER_BONUS_VITALITY;
    }
    // ⑤（S8）：降难重试的层奖励减半
    let reward_halved: i64 = tx.query_row(
        "SELECT reward_halved FROM game_dungeon_runs WHERE id = ?1",
        params![run.id],
        |row| row.get(0),
    )?;
    if reward_halved != 0 {
        vitality /= 2;
    }
    if run.layer_kind == "reward" {
        // 奖励关掉落 4★ 季节限定装备（池内随机）
        let pick = config::GACHA_FOUR_POOL[(roll_u64()? as usize) % config::GACHA_FOUR_POOL.len()];
        insert_inventory(&tx, pick, "reward-layer")?;
    }
    if run.layer_kind == "absolute" {
        // S3/D-06：以账本标记判定「每安装一次」。旧条件 `!run.absolute_hit`
        // 恒假——≥2 层的绝对限定在上一层结算掷签时已把 absolute_hit 置 1
        let marker = format!("absolute-drop-{}", run.id);
        let marked: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM game_currency_ledger WHERE source_type = 'absolute_drop' AND ref_id = ?1)",
            params![marker],
            |row| row.get(0),
        )?;
        if !marked {
            insert_inventory(&tx, "eq-absolute", "absolute-layer")?;
            tx.execute(
                "INSERT OR IGNORE INTO game_currency_ledger (kind, amount, source_type, ref_id, created_at) VALUES ('vitality', 0, 'absolute_drop', ?1, ?2)",
                params![marker, timestamp(now()?)?],
            )?;
        }
    }
    grant(
        &tx,
        "vitality",
        vitality - run.reward_vitality,
        "dungeon_layer",
        &format!("dungeon-{0}-layer-{1}-vitality", run.id, run.current_layer),
    )?;
    let next_layer = run.current_layer + 1;
    let finished = next_layer > run.total_layers;
    if lives <= 0 {
        tx.execute(
            "UPDATE game_dungeon_runs SET status = 'failed', lives = 0, layer_set_id = NULL, reward_essence = ?1, reward_vitality = ?2, updated_at = ?3 WHERE id = ?4",
            params![essence, vitality, timestamp(now()?)?, run.id],
        )?;
        let event = Store::event(
            &tx,
            "game.dungeon_failed",
            json!({ "runId": run.id, "layer": run.current_layer }),
        )?;
        tx.commit()?;
        emit(app, &event);
        return dungeon_state(state);
    }
    if finished {
        tx.execute(
            "UPDATE game_dungeon_runs SET status = 'completed', current_layer = ?1, layer_set_id = NULL, lives = ?2, reward_essence = ?3, reward_vitality = ?4, updated_at = ?5 WHERE id = ?6",
            params![next_layer, lives, essence, vitality, timestamp(now()?)?, run.id],
        )?;
        let event = Store::event(
            &tx,
            "game.dungeon_completed",
            json!({ "runId": run.id, "essence": essence, "vitality": vitality, "absoluteHit": run.absolute_hit }),
        )?;
        tx.commit()?;
        emit(app, &event);
        return dungeon_state(state);
    }
    let kind = roll_layer_kind(roll_u64()?, next_layer);
    let absolute = i64::from(run.absolute_hit || kind == "absolute");
    tx.execute(
        "UPDATE game_dungeon_runs SET current_layer = ?1, lives = ?2, layer_kind = ?3, layer_set_id = NULL, reward_essence = ?4, reward_vitality = ?5, absolute_hit = ?6, reward_halved = 0, updated_at = ?7 WHERE id = ?8",
        params![next_layer, lives, kind, essence, vitality, absolute, timestamp(now()?)?, run.id],
    )?;
    let event = Store::event(
        &tx,
        "game.dungeon_settled",
        json!({ "runId": run.id, "layer": run.current_layer, "wrong": wrong, "lives": lives, "nextKind": kind }),
    )?;
    tx.commit()?;
    emit(app, &event);
    dungeon_state(state)
}

/// 为进行中的秘境补齐当前层题组（layer_set_id 为空时生成并绑定）。
/// 生成与奖励事务解耦：供应商缺失时报错可重试，不污染已入账奖励
pub fn ensure_dungeon_layer<R: Runtime>(
    app: &AppHandle<R>,
    practice: &crate::backend::practice::PracticeState,
    state: &GameState,
    run_id: i64,
) -> Result<DungeonState> {
    let store = state.store()?;
    // D-18（S0-③）：不按状态过滤——已通关/失败/放弃的运行返回现状，
    // 让「结算后误调生成」这类前端时序问题不再弹「秘境不在进行中」
    let run = store
        .conn
        .query_row(
            &format!("SELECT {DUNGEON_RUN_COLUMNS} FROM game_dungeon_runs WHERE id = ?1"),
            params![run_id],
            dungeon_row,
        )
        .optional()?
        .ok_or_else(|| BackendError::new("dungeon_not_active", "秘境不在进行中"))?;
    if run.status != "active" {
        return dungeon_state(state);
    }
    // D-16（S0-③）：已绑定的题组处于失败/取消/被打断状态时重新出题并替换绑定，
    // 不再把「有绑定」当作「可用」；生成中或可用则保持现状
    if let Some(set_id) = run.layer_set_id {
        let status: String = store.conn.query_row(
            "SELECT status FROM practice_sets WHERE id = ?1",
            params![set_id],
            |row| row.get(0),
        )?;
        if ["ready", "generating", "cancelling", "completed"].contains(&status.as_str()) {
            return dungeon_state(state);
        }
    }
    // ⑤（S8）：降难重试层按基础难度重出题组
    let retry_halved: i64 = store.conn.query_row(
        "SELECT reward_halved FROM game_dungeon_runs WHERE id = ?1",
        params![run_id],
        |row| row.get(0),
    )?;
    let detail = crate::backend::practice::generate(
        app,
        practice,
        random_layer_input(
            &run.line,
            &run.stage,
            &run.layer_kind,
            run.id,
            retry_halved != 0,
        ),
    )?;
    store.conn.execute(
        "UPDATE game_dungeon_runs SET layer_set_id = ?1, updated_at = ?2 WHERE id = ?3 AND status = 'active'",
        params![detail.set.id, timestamp(now()?)?, run.id],
    )?;
    dungeon_state(state)
}

/// 复活：失败秘境消耗 50 能量恢复生命与进行状态；随后立即补齐当前层题组
/// （D-17/S0-③：原实现把生成留给前端追加调用，前端没接，复活后卡在
/// 「下一层题组生成中」且没有任何生成动作）
pub fn revive_dungeon<R: Runtime>(
    app: &AppHandle<R>,
    practice: &crate::backend::practice::PracticeState,
    state: &GameState,
    run_id: i64,
    request_id: Option<String>,
    retry_mode: Option<String>,
) -> Result<DungeonState> {
    let store = state.store()?;
    // 折扣在开事务前结算：先取失败秘境的领域，再读携带技能聚合
    let run_line: String = store
        .conn
        .query_row(
            "SELECT line FROM game_dungeon_runs WHERE id = ?1",
            params![run_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| BackendError::new("dungeon_not_failed", "秘境不在失败状态"))?;
    let retry_lower = retry_mode.as_deref() == Some("retry_lower");
    // ⑤（S8）：降难重试免费——恢复 1 点生命（非满额）、该层奖励减半、
    // 题组按基础难度重出；复活照旧满生命全额奖励
    let discount = if retry_lower {
        100
    } else {
        carry_effects(&store.conn, &run_line)?
            .revive_discount_pct
            .min(50)
    };
    let restore_lives = if retry_lower {
        1
    } else {
        config::DUNGEON_LIVES
    };
    let revive_cost = if retry_lower {
        0
    } else {
        config::DUNGEON_REVIVE_COST_VITALITY * (100 - discount) / 100
    };
    let tx = store.conn.unchecked_transaction()?;
    let run = tx
        .query_row(
            &format!(
                "SELECT {DUNGEON_RUN_COLUMNS} FROM game_dungeon_runs WHERE id = ?1 AND status = 'failed'"
            ),
            params![run_id],
            dungeon_row,
        )
        .optional()?
        .ok_or_else(|| BackendError::new("dungeon_not_failed", "秘境不在失败状态"))?;
    let vitality: i64 = tx.query_row(
        "SELECT COALESCE(SUM(amount), 0) FROM game_currency_ledger WHERE kind = 'vitality'",
        [],
        |row| row.get(0),
    )?;
    if vitality < revive_cost {
        return Err(BackendError::new(
            "insufficient_vitality",
            "能量不足，无法复活",
        ));
    }
    let now = now()?;
    // S1（§7.8）：requestId 幂等——同一请求重试不重复扣费，复活已生效时
    // 直接返回现状；缺省回退时间戳（旧客户端/测试口径）
    let revive_ref = format!(
        "dungeon-revive-{}-{}-{}",
        run.id,
        if retry_lower { "retry" } else { "revive" },
        request_id
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| (now.unix_timestamp_nanos() / 1_000_000).to_string())
    );
    let already_revived: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM game_currency_ledger WHERE source_type = 'dungeon_revive' AND ref_id = ?1)",
        params![revive_ref],
        |row| row.get(0),
    )?;
    if already_revived {
        drop(tx);
        drop(store);
        return dungeon_state(state);
    }
    if revive_cost > 0 {
        grant(&tx, "vitality", -revive_cost, "dungeon_revive", &revive_ref)?;
    }
    tx.execute(
        "UPDATE game_dungeon_runs SET status = 'active', lives = ?1, reward_halved = ?2, updated_at = ?3 WHERE id = ?4",
        params![restore_lives, i64::from(retry_lower), timestamp(now)?, run.id],
    )?;
    let event = Store::event(&tx, "game.dungeon_revived", json!({ "runId": run.id }))?;
    tx.commit()?;
    emit(app, &event);
    // 复活即生成；生成失败不推翻复活本身（能量已扣、运行已回到进行中）——
    // 失败的题组状态由界面按 D-16 口径提供「重新生成」
    if ensure_dungeon_layer(app, practice, state, run_id).is_ok() {
        ensure_dungeon_layer(app, practice, state, run_id)
    } else {
        dungeon_state(state)
    }
}

pub fn abandon_dungeon<R: Runtime>(
    app: &AppHandle<R>,
    state: &GameState,
    run_id: i64,
) -> Result<DungeonState> {
    let mut store = state.store()?;
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    // D-04（S0-③）：失败态同样可放弃——失败页此前只有复活一条路，
    // 能量不足时用户被困死
    let changed = tx.execute(
        "UPDATE game_dungeon_runs SET status = 'abandoned', updated_at = ?1 WHERE id = ?2 AND status IN ('active', 'failed')",
        params![timestamp(now()?)?, run_id],
    )?;
    if changed == 0 {
        // 已终态（completed/abandoned）重复放弃返回现状，不报错（幂等语义）
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM game_dungeon_runs WHERE id = ?1)",
            params![run_id],
            |row| row.get(0),
        )?;
        if exists {
            drop(tx);
            drop(store);
            return dungeon_state(state);
        }
        return Err(BackendError::new("dungeon_not_active", "秘境不存在"));
    }
    let event = Store::event(&tx, "game.dungeon_abandoned", json!({ "runId": run_id }))?;
    tx.commit()?;
    emit(app, &event);
    dungeon_state(state)
}

// ── 祈愿与装备（Phase 4）────────────────────────────────────────────

/// xorshift64*：种子确定性 RNG——种子链逐抽落 game_gacha_history，可前向复现
fn xorshift64_star(mut state: u64) -> u64 {
    state ^= state >> 12;
    state ^= state << 25;
    state ^= state >> 27;
    state.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

/// [0,1) 均匀分布
fn seed_to_f64(state: u64) -> f64 {
    (state >> 11) as f64 / (1u64 << 53) as f64
}

fn seed_from_token(token: &str) -> u64 {
    let mut value = 0x9E37_79B9_7F4A_7C15u64;
    for byte in token.as_bytes() {
        value ^= *byte as u64;
        value = value.wrapping_mul(0x100_0000_01B3);
    }
    value
}

#[derive(Debug, Clone)]
struct GachaCounters {
    five_pity: i64,
    four_pity: i64,
    guaranteed_up: bool,
    fate_point: i64,
}

/// 单抽星级判定（纯函数）：5★ 硬保底 90、软保底 74 抽起线性提升、
/// 4★ 硬保底 10；抽数在判定前自增（与原神口径一致）
fn roll_stars(counters: &mut GachaCounters, rng_five: f64, rng_four: f64) -> i64 {
    counters.five_pity += 1;
    counters.four_pity += 1;
    let five_rate = if counters.five_pity >= config::GACHA_FIVE_HARD_PITY {
        1.0
    } else if counters.five_pity >= config::GACHA_FIVE_SOFT_PITY_FROM {
        config::GACHA_FIVE_BASE
            + config::GACHA_FIVE_SOFT_PITY_STEP
                * ((counters.five_pity - config::GACHA_FIVE_SOFT_PITY_FROM + 1) as f64)
    } else {
        config::GACHA_FIVE_BASE
    };
    if rng_five < five_rate {
        counters.five_pity = 0;
        counters.four_pity = 0;
        return 5;
    }
    if counters.four_pity >= config::GACHA_FOUR_HARD_PITY || rng_four < config::GACHA_FOUR_BASE {
        counters.four_pity = 0;
        return 4;
    }
    1
}

/// UP 判定（纯函数）：大保底必中 UP；歪则下一次必中。5★ 限定池歪时
/// 命定值 +1，满 2 后下一次 5★ 强制 UP（神铸定轨）。返回 (道具, 是否 UP)
fn pick_item(stars: i64, counters: &mut GachaCounters, rng_up: f64) -> (&'static str, bool) {
    if stars == 5 {
        if counters.guaranteed_up || counters.fate_point >= 2 {
            counters.guaranteed_up = false;
            counters.fate_point = 0;
            return (config::GACHA_FIVE_UP, true);
        }
        if rng_up < 0.5 {
            return (config::GACHA_FIVE_UP, true);
        }
        // 歪到常驻 5★：限定池积累命定值
        counters.guaranteed_up = true;
        counters.fate_point += 1;
        (config::GACHA_FIVE_POOL[1], false)
    } else if stars == 4 {
        if rng_up < 0.5 {
            (config::GACHA_FOUR_UP, true)
        } else {
            (config::GACHA_FOUR_POOL[1], false)
        }
    } else {
        (config::SHOP_EQUIPMENT[2], false)
    }
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct InventoryItem {
    pub id: i64,
    pub item_id: String,
    pub name: String,
    pub stars: i64,
    pub carried: bool,
    pub acquired_via: String,
    /// 同名聚合后的件数（S1/G-11）
    pub count: i64,
    pub created_at: String,
    pub effect_text: String,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GachaHistoryEntry {
    pub id: i64,
    pub pool: String,
    pub seed: String,
    pub item_id: String,
    pub name: String,
    pub stars: i64,
    pub is_up: bool,
    pub created_at: String,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ShopEntry {
    pub item_id: String,
    pub name: String,
    pub stars: i64,
    pub cost: i64,
    pub effect_text: String,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ShopView {
    pub balance_vitality: i64,
    pub entries: Vec<ShopEntry>,
    /// G-04（S2）：两个卡池的保底进度与规则版本（界面直出，用户可核对）
    pub pools: Vec<GachaPoolView>,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GachaPoolView {
    pub pool: String,
    pub five_pity: i64,
    pub four_pity: i64,
    pub guaranteed_up: bool,
    pub fate_point: i64,
    pub total_pulls: i64,
    /// §6.5.1（T9）：规则版本——参数调整时递增，公示文本随之重生成
    pub rule_version: i64,
}

fn catalog_name(item_id: &str) -> String {
    config::equipment_by_id(item_id)
        .map(|item| item.name.to_owned())
        .unwrap_or_else(|| item_id.to_owned())
}

fn catalog_stars(item_id: &str) -> i64 {
    config::equipment_by_id(item_id)
        .map(|item| item.stars)
        .unwrap_or(1)
}

fn insert_inventory(conn: &Connection, item_id: &str, acquired_via: &str) -> Result<()> {
    // S1 聚合口径：同名装备计数 +1（保留最早的获得来源与携带标记），没有
    // 同名行才插入新行——陪跑逐件入库不再让背包无限增长（G-11 的聚合部分）
    let updated = conn.execute(
        "UPDATE game_inventory SET count = count + 1 WHERE item_id = ?1",
        params![item_id],
    )?;
    if updated == 0 {
        conn.execute(
            "INSERT INTO game_inventory (item_id, carried, acquired_via, count, created_at) VALUES (?1, 0, ?2, 1, ?3)",
            params![item_id, acquired_via, timestamp(now()?)?],
        )?;
    }
    Ok(())
}

pub fn list_inventory(state: &GameState) -> Result<Vec<InventoryItem>> {
    let store = state.store()?;
    let mut statement = store.conn.prepare(
        "SELECT id, item_id, carried, acquired_via, count, created_at FROM game_inventory ORDER BY id DESC",
    )?;
    let rows = statement
        .query_map([], |row| {
            let item_id: String = row.get(1)?;
            Ok(InventoryItem {
                id: row.get(0)?,
                name: catalog_name(&item_id).to_owned(),
                stars: catalog_stars(&item_id),
                item_id: item_id.clone(),
                carried: row.get::<_, i64>(2)? != 0,
                acquired_via: row.get(3)?,
                count: row.get(4)?,
                created_at: row.get(5)?,
                effect_text: config::equipment_by_id(&item_id)
                    .map(|item| item.effect.text())
                    .unwrap_or_default(),
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn list_gacha_history(
    state: &GameState,
    before_id: Option<i64>,
    limit: Option<i64>,
) -> Result<Vec<GachaHistoryEntry>> {
    let store = state.store()?;
    let limit = match limit {
        Some(value) if (1..=200).contains(&value) => value,
        Some(_) => {
            return Err(BackendError::new(
                "invalid_gacha_history_limit",
                "抽卡历史单页上限 200 条",
            ))
        }
        None => 90,
    };
    let mut statement = store.conn.prepare(&format!(
        "SELECT id, pool, seed, item_id, stars, is_up, created_at FROM game_gacha_history {} ORDER BY id DESC LIMIT {limit}",
        match before_id {
            Some(before) => format!("WHERE id < {before}"),
            None => String::new(),
        }
    ))?;
    let rows = statement
        .query_map([], |row| {
            let item_id: String = row.get(3)?;
            Ok(GachaHistoryEntry {
                id: row.get(0)?,
                pool: row.get(1)?,
                seed: row.get(2)?,
                name: catalog_name(&item_id).to_owned(),
                item_id,
                stars: row.get(4)?,
                is_up: row.get::<_, i64>(5)? != 0,
                created_at: row.get(6)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn list_game_ledger(
    state: &GameState,
    before_id: Option<i64>,
    limit: Option<i64>,
) -> Result<Vec<GameLedgerEntry>> {
    let store = state.store()?;
    let limit = match limit {
        Some(value) if (1..=200).contains(&value) => value,
        Some(_) => {
            return Err(BackendError::new(
                "invalid_game_ledger_limit",
                "经济账本单页上限 200 条",
            ))
        }
        None => 90,
    };
    let mut statement = store.conn.prepare(&format!(
        "SELECT id, kind, amount, source_type, ref_id, created_at FROM game_currency_ledger {} ORDER BY id DESC LIMIT {limit}",
        match before_id {
            Some(before) => format!("WHERE id < {before}"),
            None => String::new(),
        }
    ))?;
    let rows = statement
        .query_map([], |row| {
            Ok(GameLedgerEntry {
                id: row.get(0)?,
                kind: row.get(1)?,
                amount: row.get(2)?,
                source_type: row.get(3)?,
                ref_id: row.get(4)?,
                created_at: row.get(5)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn export_gacha_history(state: &GameState) -> Result<Vec<GachaHistoryEntry>> {
    let store = state.store()?;
    let mut statement = store.conn.prepare(
        "SELECT id, pool, seed, item_id, stars, is_up, created_at FROM game_gacha_history ORDER BY id ASC",
    )?;
    let rows = statement
        .query_map([], |row| {
            let item_id: String = row.get(3)?;
            Ok(GachaHistoryEntry {
                id: row.get(0)?,
                pool: row.get(1)?,
                seed: row.get(2)?,
                name: catalog_name(&item_id),
                item_id,
                stars: row.get(4)?,
                is_up: row.get::<_, i64>(5)? != 0,
                created_at: row.get(6)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn get_shop(state: &GameState) -> Result<ShopView> {
    let store = state.store()?;
    let balance_vitality: i64 = store.conn.query_row(
        "SELECT COALESCE(SUM(amount), 0) FROM game_currency_ledger WHERE kind = 'vitality'",
        [],
        |row| row.get(0),
    )?;
    let entries = config::SHOP_EQUIPMENT
        .iter()
        .zip(config::SHOP_EQUIPMENT_COST.iter())
        .map(|(item_id, cost)| ShopEntry {
            item_id: (*item_id).to_owned(),
            name: catalog_name(item_id).to_owned(),
            stars: catalog_stars(item_id),
            cost: *cost,
            effect_text: config::equipment_by_id(item_id)
                .map(|item| item.effect.text())
                .unwrap_or_default(),
        })
        .collect();
    let mut pools = Vec::new();
    for pool in ["standard", "banner"] {
        store.conn.execute(
            "INSERT OR IGNORE INTO game_gacha_state (pool) VALUES (?1)",
            params![pool],
        )?;
        let row: (i64, i64, i64, i64, i64) = store.conn.query_row(
            "SELECT five_pity, four_pity, guaranteed_up, fate_point, total_pulls FROM game_gacha_state WHERE pool = ?1",
            params![pool],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )?;
        pools.push(GachaPoolView {
            pool: pool.to_owned(),
            five_pity: row.0,
            four_pity: row.1,
            guaranteed_up: row.2 != 0,
            fate_point: row.3,
            total_pulls: row.4,
            // 规则版本 v1：初始公示口径（命定值 2、大小保底 50/50；§5.2.8 第 2 条）
            rule_version: 1,
        });
    }
    Ok(ShopView {
        balance_vitality,
        entries,
        pools,
    })
}

/// 商店直购制式装备：能量扣费（requestId 幂等）+ 库存入账
pub fn buy_equipment<R: Runtime>(
    app: &AppHandle<R>,
    state: &GameState,
    item_id: &str,
    request_id: Option<String>,
) -> Result<Vec<InventoryItem>> {
    let index = config::SHOP_EQUIPMENT
        .iter()
        .position(|entry| *entry == item_id)
        .ok_or_else(|| BackendError::new("unknown_shop_item", "商店没有这件装备"))?;
    let cost = config::SHOP_EQUIPMENT_COST[index];
    // S1（§7.8）：requestId 幂等——同一请求重放不重复扣费也不重复入账
    let purchase_ref = request_id
        .filter(|value| !value.is_empty())
        .map(|value| format!("shop-{item_id}-{value}"));
    if let Some(marker) = &purchase_ref {
        let replay: bool = state.store()?.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM game_currency_ledger WHERE source_type = 'shop_purchase' AND ref_id = ?1)",
            params![marker],
            |row| row.get(0),
        )?;
        if replay {
            return list_inventory(state);
        }
    }
    let mut store = state.store()?;
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let vitality: i64 = tx.query_row(
        "SELECT COALESCE(SUM(amount), 0) FROM game_currency_ledger WHERE kind = 'vitality'",
        [],
        |row| row.get(0),
    )?;
    if vitality < cost {
        return Err(BackendError::new(
            "insufficient_vitality",
            "能量不足，无法购买",
        ));
    }
    let now = now()?;
    if let Some(marker) = &purchase_ref {
        grant(&tx, "vitality", -cost, "shop_purchase", marker)?;
    } else {
        grant(
            &tx,
            "vitality",
            -cost,
            "shop_purchase",
            &format!("shop-{item_id}-{}", now.unix_timestamp_nanos() / 1_000_000),
        )?;
    }
    insert_inventory(&tx, item_id, "shop")?;
    let event = Store::event(
        &tx,
        "game.item_bought",
        json!({ "itemId": item_id, "cost": cost }),
    )?;
    tx.commit()?;
    emit(app, &event);
    list_inventory(state)
}

/// 携带标记切换：同队携带上限 4 件；S1 改为显式目标值（幂等）——重试不再
/// 把携带状态翻转回去；不存在的库存 id 返回类型化 item_not_found
pub fn toggle_carry_item<R: Runtime>(
    app: &AppHandle<R>,
    state: &GameState,
    inventory_id: i64,
    carried: bool,
) -> Result<Vec<InventoryItem>> {
    let mut store = state.store()?;
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current: Option<i64> = tx
        .query_row(
            "SELECT carried FROM game_inventory WHERE id = ?1",
            params![inventory_id],
            |row| row.get(0),
        )
        .optional()?;
    let current = current
        .ok_or_else(|| BackendError::new("item_not_found", "这件装备不在背包里，可能已被清理"))?;
    if current == i64::from(carried) {
        // 幂等：已是目标状态，直接返回现状
        drop(tx);
        drop(store);
        return list_inventory(state);
    }
    if carried {
        let carrying: i64 = tx.query_row(
            "SELECT COUNT(*) FROM game_inventory WHERE carried = 1",
            [],
            |row| row.get(0),
        )?;
        if carrying >= 4 {
            return Err(BackendError::new(
                "carry_limit_reached",
                "最多携带 4 件装备，请先取消其他携带",
            ));
        }
    }
    tx.execute(
        "UPDATE game_inventory SET carried = ?1 WHERE id = ?2",
        params![i64::from(carried), inventory_id],
    )?;
    let event = Store::event(
        &tx,
        "game.item_carried",
        json!({ "inventoryId": inventory_id, "carried": carried }),
    )?;
    tx.commit()?;
    emit(app, &event);
    list_inventory(state)
}

/// 祈愿：单抽/十连（能量计费）；种子链逐抽落历史可复现。
/// 返回本次全部抽卡历史条目（含道具名）
pub fn gacha_pull<R: Runtime>(
    app: &AppHandle<R>,
    state: &GameState,
    pool: &str,
    pulls: i64,
    request_id: Option<String>,
) -> Result<Vec<GachaHistoryEntry>> {
    if !["standard", "banner"].contains(&pool) {
        return Err(BackendError::new("invalid_gacha_pool", "祈愿卡池无效"));
    }
    let cost = match pulls {
        1 => config::GACHA_COST_SINGLE,
        10 => config::GACHA_COST_TEN,
        _ => {
            return Err(BackendError::new(
                "invalid_gacha_pulls",
                "祈愿次数必须为 1 或 10",
            ))
        }
    };
    // S1（§7.8）：requestId 幂等——同一请求重放不重复扣费也不重复出卡，
    // 返回空列表（前端按「本次没有新结果」处理）
    let pull_ref = request_id
        .filter(|value| !value.is_empty())
        .map(|value| format!("gacha-{pool}-{pulls}-{value}"));
    if let Some(marker) = &pull_ref {
        let replay: bool = state.store()?.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM game_currency_ledger WHERE source_type = 'gacha_pull' AND ref_id = ?1)",
            params![marker],
            |row| row.get(0),
        )?;
        if replay {
            return Ok(Vec::new());
        }
    }
    let mut store = state.store()?;
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "INSERT OR IGNORE INTO game_gacha_state (pool) VALUES (?1)",
        params![pool],
    )?;
    let vitality: i64 = tx.query_row(
        "SELECT COALESCE(SUM(amount), 0) FROM game_currency_ledger WHERE kind = 'vitality'",
        [],
        |row| row.get(0),
    )?;
    if vitality < cost {
        return Err(BackendError::new(
            "insufficient_vitality",
            "能量不足，无法祈愿",
        ));
    }
    if let Some(marker) = &pull_ref {
        grant(&tx, "vitality", -cost, "gacha_pull", marker)?;
    } else {
        let now = now()?;
        grant(
            &tx,
            "vitality",
            -cost,
            "gacha_pull",
            &format!(
                "gacha-{pool}-{pulls}-{}",
                now.unix_timestamp_nanos() / 1_000_000
            ),
        )?;
    }
    let (mut five_pity, mut four_pity, mut guaranteed_up, mut fate_point, mut user_seed, total_pulls): (
        i64,
        i64,
        i64,
        i64,
        String,
        i64,
    ) = tx.query_row(
        "SELECT five_pity, four_pity, guaranteed_up, fate_point, user_seed, total_pulls FROM game_gacha_state WHERE pool = ?1",
        params![pool],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        },
    )?;
    if user_seed.is_empty() {
        user_seed = crate::backend::random::token("")?;
        tx.execute(
            "UPDATE game_gacha_state SET user_seed = ?1 WHERE pool = ?2",
            params![user_seed, pool],
        )?;
    }
    let mut seed = seed_from_token(&user_seed).wrapping_add(total_pulls as u64);
    let mut counters = GachaCounters {
        five_pity,
        four_pity,
        guaranteed_up: guaranteed_up != 0,
        fate_point,
    };
    let now = now()?;
    for _index in 0..pulls {
        seed = xorshift64_star(seed);
        let rng_five = seed_to_f64(seed);
        seed = xorshift64_star(seed);
        let rng_four = seed_to_f64(seed);
        seed = xorshift64_star(seed);
        let rng_up = seed_to_f64(seed);
        let stars = roll_stars(&mut counters, rng_five, rng_four);
        let (item_id, is_up) = pick_item(stars, &mut counters, rng_up);
        let seed_text = format!("{seed:016x}");
        tx.execute(
            "INSERT INTO game_gacha_history (pool, seed, item_id, stars, is_up, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![pool, seed_text, item_id, stars, i64::from(is_up), timestamp(now)?],
        )?;
        // ⑦（S4）：1★ 陪跑自动折算为能量（默认开启，每件 10 能量，
        // 数值可调）——背包不再堆积无效果低星件
        if stars <= 1 {
            grant(
                &tx,
                "vitality",
                10,
                "gacha_low_star_fold",
                &format!("gacha-fold-{seed_text}"),
            )?;
        } else {
            insert_inventory(&tx, item_id, &format!("gacha-{pool}"))?;
        }
    }
    // 扣费已在祈愿前置检查处按 requestId 幂等完成（见上），不再二次扣费
    tx.execute(
        "UPDATE game_gacha_state SET five_pity = ?1, four_pity = ?2, guaranteed_up = ?3, fate_point = ?4, total_pulls = total_pulls + ?5 WHERE pool = ?6",
        params![
            counters.five_pity,
            counters.four_pity,
            i64::from(counters.guaranteed_up),
            counters.fate_point,
            pulls,
            pool
        ],
    )?;
    let event = Store::event(
        &tx,
        "game.gacha_pulled",
        json!({ "pool": pool, "pulls": pulls, "cost": cost }),
    )?;
    tx.commit()?;
    emit(app, &event);
    // 返回本次条目（G-03）：pull 已返回全部历史，此处刷新页面顶部的最近列表
    list_gacha_history(state, None, None)
}

/// 携带技能聚合效果（同类相加）：供秘境/判分奖励等接入点读取
#[derive(Debug, Default, Clone, Copy)]
pub struct SkillAggregates {
    pub objective_vitality_bonus_pct: i64,
    pub subjective_vitality_bonus_pct: i64,
    pub checkin_vitality_bonus: i64,
    pub dungeon_life_bonus: i64,
    pub revive_discount_pct: i64,
    pub delay_bonus_hours: i64,
}

/// ⑬（S4/G-02）：携带装备的聚合效果——同名聚合行 count × 每件效果，
/// 与技能聚合相加后供各接入点消费
pub(crate) fn carried_equipment_effects(
    conn: &Connection,
    aggregates: &mut SkillAggregates,
) -> Result<()> {
    let mut statement =
        conn.prepare("SELECT item_id, count FROM game_inventory WHERE carried = 1")?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for (item_id, count) in rows {
        if let Some(def) = config::EQUIPMENT_CATALOG
            .iter()
            .find(|item| item.id == item_id)
        {
            for _ in 0..count.max(0) {
                match def.effect {
                    config::SkillEffect::ObjectiveVitalityBonusPct(value) => {
                        aggregates.objective_vitality_bonus_pct += value;
                    }
                    config::SkillEffect::SubjectiveVitalityBonusPct(value) => {
                        aggregates.subjective_vitality_bonus_pct += value;
                    }
                    config::SkillEffect::CheckinVitalityBonus(value) => {
                        aggregates.checkin_vitality_bonus += value;
                    }
                    config::SkillEffect::DungeonLifeBonus(value) => {
                        aggregates.dungeon_life_bonus += value;
                    }
                    config::SkillEffect::ReviveDiscountPct(value) => {
                        aggregates.revive_discount_pct += value;
                    }
                    config::SkillEffect::DelayBonusHours(value) => {
                        aggregates.delay_bonus_hours += value;
                    }
                }
            }
        }
    }
    Ok(())
}

/// 兼容别名：reports 打卡使用（同 active_carry_effects）
pub(crate) fn overview_carry_bonus(conn: &Connection) -> Result<SkillAggregates> {
    active_carry_effects(conn)
}

/// G-01（S4）：出战宠物的聚合效果（打卡/练习等不携带 line 的接入点使用；
/// 无出战宠物时返回默认值）
pub(crate) fn active_carry_effects(conn: &Connection) -> Result<SkillAggregates> {
    let line: Option<String> = conn
        .query_row(
            "SELECT line FROM game_pets WHERE active = 1 LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    match line.as_deref() {
        Some(line) => carry_effects(conn, line),
        None => Ok(SkillAggregates::default()),
    }
}

/// 读取某领域宠物当前携带技能的聚合效果
pub(crate) fn carry_effects(conn: &Connection, line: &str) -> Result<SkillAggregates> {
    let mut aggregates = SkillAggregates::default();
    // 宠物行可能尚未播种（图鉴惰性播种前）：缺行按空携带处理
    let carried: String = conn
        .query_row(
            "SELECT carried_skills FROM game_pets WHERE line = ?1",
            params![line],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or_else(|| "[]".into());
    let ids: Vec<String> = serde_json::from_str(&carried).unwrap_or_default();
    for skill_id in ids {
        if let Some(def) = config::SKILL_CATALOG
            .iter()
            .find(|def| def.id == skill_id && def.line == line)
        {
            match def.effect {
                config::SkillEffect::ObjectiveVitalityBonusPct(value) => {
                    aggregates.objective_vitality_bonus_pct += value;
                }
                config::SkillEffect::SubjectiveVitalityBonusPct(value) => {
                    aggregates.subjective_vitality_bonus_pct += value;
                }
                config::SkillEffect::CheckinVitalityBonus(value) => {
                    aggregates.checkin_vitality_bonus += value;
                }
                config::SkillEffect::DungeonLifeBonus(value) => {
                    aggregates.dungeon_life_bonus += value;
                }
                config::SkillEffect::ReviveDiscountPct(value) => {
                    aggregates.revive_discount_pct += value;
                }
                config::SkillEffect::DelayBonusHours(value) => {
                    aggregates.delay_bonus_hours += value;
                }
            }
        }
    }
    carried_equipment_effects(conn, &mut aggregates)?;
    Ok(aggregates)
}

/// 等级提升后的技能解锁：把目录中已达标且未解锁的技能写入 game_skills
fn unlock_skills_for_level(conn: &Connection, line: &str, level: i64) -> Result<Vec<String>> {
    unlock_skills_for_level_with_career(conn, line, None, level)
}

/// ⑭/S6：同上，另解锁门类技能线（career 存在时）——门类技能随转职后的
/// 等级节点（Lv 70/90）解锁
fn unlock_skills_for_level_with_career(
    conn: &Connection,
    line: &str,
    career: Option<&str>,
    level: i64,
) -> Result<Vec<String>> {
    let now = timestamp(now()?)?;
    let mut unlocked_names = Vec::new();
    let mut defs: Vec<_> = config::SKILL_CATALOG
        .iter()
        .filter(|def| def.line == line && def.unlock_level <= level)
        .collect();
    if let Some(career_id) = career {
        defs.extend(
            config::CAREER_SKILL_CATALOG
                .iter()
                .filter(|def| def.line == career_id && def.unlock_level <= level),
        );
    }
    for def in defs {
        let inserted = conn.execute(
            "INSERT OR IGNORE INTO game_skills (line, skill_id, unlocked_at) VALUES (?1, ?2, ?3)",
            params![line, def.id, now],
        )?;
        if inserted > 0 {
            unlocked_names.push(def.name.to_owned());
        }
    }
    Ok(unlocked_names)
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PetSkill {
    pub id: String,
    pub name: String,
    pub unlock_level: i64,
    pub unlocked: bool,
    pub carried: bool,
    /// G-17（S2）：由 SkillEffect 生成的效果说明（配置直出）
    pub effect_text: String,
}

pub fn list_pet_skills(state: &GameState, line: &str) -> Result<Vec<PetSkill>> {
    let store = state.store()?;
    let carried: String = store
        .conn
        .query_row(
            "SELECT carried_skills FROM game_pets WHERE line = ?1",
            params![line],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or_else(|| "[]".into());
    let carried_ids: Vec<String> = serde_json::from_str(&carried).unwrap_or_default();
    let mut skills = Vec::new();
    for def in config::SKILL_CATALOG.iter().filter(|def| def.line == line) {
        let unlocked: bool = store.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM game_skills WHERE skill_id = ?1)",
            params![def.id],
            |row| row.get(0),
        )?;
        skills.push(PetSkill {
            id: def.id.to_owned(),
            name: def.name.to_owned(),
            unlock_level: def.unlock_level,
            unlocked,
            carried: carried_ids.iter().any(|id| id == def.id),
            effect_text: def.effect.text(),
        });
    }
    Ok(skills)
}

pub fn set_carried_skills<R: Runtime>(
    app: &AppHandle<R>,
    state: &GameState,
    line: &str,
    ids: &[String],
) -> Result<Vec<PetSkill>> {
    if !config::ATTRIBUTE_LINES.contains(&line) {
        return Err(BackendError::new(
            "invalid_attribute_line",
            "未知的宠物属性线",
        ));
    }
    if ids.len() > config::CARRIED_SKILL_LIMIT {
        return Err(BackendError::new(
            "skill_carry_limit_reached",
            "最多携带 4 个技能",
        ));
    }
    // D-08（S1）：拒绝重复 id——旧实现允许重复 id 进 JSON，
    // carry_effects 按出现次数叠加效果
    let mut seen = std::collections::HashSet::with_capacity(ids.len());
    for skill_id in ids {
        if !seen.insert(skill_id.as_str()) {
            return Err(BackendError::new(
                "duplicate_skill_ids",
                "携带列表里有重复的技能",
            ));
        }
    }
    let mut store = state.store()?;
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    for skill_id in ids {
        let known = config::SKILL_CATALOG
            .iter()
            .any(|def| def.id == skill_id.as_str() && def.line == line);
        if !known {
            return Err(BackendError::new("unknown_skill", "这个技能不属于当前领域"));
        }
        let unlocked: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM game_skills WHERE skill_id = ?1)",
            params![skill_id],
            |row| row.get(0),
        )?;
        if !unlocked {
            return Err(BackendError::new("skill_locked", "这个技能尚未解锁"));
        }
    }
    let payload = serde_json::to_string(ids)?;
    tx.execute(
        "UPDATE game_pets SET carried_skills = ?1, updated_at = ?2 WHERE line = ?3",
        params![payload, timestamp(now()?)?, line],
    )?;
    let event = Store::event(&tx, "game.skills_carried", json!({ "line": line }))?;
    tx.commit()?;
    emit(app, &event);
    list_pet_skills(state, line)
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CareerEntry {
    pub id: String,
    pub name: String,
    pub trait_slots: Vec<String>,
    pub source_lines: Vec<String>,
}

pub fn list_careers(state: &GameState) -> Result<Vec<CareerEntry>> {
    let _store = state.store()?;
    Ok(config::CAREER_CATALOG
        .iter()
        .map(|career| CareerEntry {
            id: career.id.to_owned(),
            name: career.name.to_owned(),
            trait_slots: career
                .trait_slots
                .iter()
                .map(|slot| slot.to_string())
                .collect(),
            source_lines: career
                .source_lines
                .iter()
                .map(|line| line.to_string())
                .collect(),
        })
        .collect())
}

/// 转职：满 60 级的宠物晋升为门类职业线；每次转职以种子确定性参数
/// 生成基础形象（appearance_json），固定特征槽位来自门类目录
pub fn promote_career<R: Runtime>(
    app: &AppHandle<R>,
    state: &GameState,
    line: &str,
    career_id: &str,
    request_id: Option<String>,
) -> Result<GameOverview> {
    let career = config::career_by_id(career_id)
        .ok_or_else(|| BackendError::new("unknown_career", "未知的门类职业线"))?;
    let mut store = state.store()?;
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let level: i64 = tx.query_row(
        "SELECT level FROM game_pets WHERE line = ?1",
        params![line],
        |row| row.get(0),
    )?;
    if level < config::PROMOTE_MIN_LEVEL {
        return Err(BackendError::new(
            "level_below_promotion",
            "宠物等级未满 60 级，无法转职",
        ));
    }
    // §7.8（S1）：重复转职同门类不重掷形象——已是目标门类时直接返回现状；
    // requestId 重放（确认框重试）同样不再重掷
    let current_career: Option<String> = tx.query_row(
        "SELECT career FROM game_pets WHERE line = ?1",
        params![line],
        |row| row.get(0),
    )?;
    let promote_ref = request_id
        .filter(|value| !value.is_empty())
        .map(|value| format!("career-{line}-{}-{value}", career.id));
    if let Some(marker) = &promote_ref {
        let replay: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM game_currency_ledger WHERE source_type = 'career_promote' AND ref_id = ?1)",
            params![marker],
            |row| row.get(0),
        )?;
        if replay || current_career.as_deref() == Some(career.id) {
            drop(tx);
            drop(store);
            return overview(state);
        }
    } else if current_career.as_deref() == Some(career.id) {
        drop(tx);
        drop(store);
        return overview(state);
    }
    // 基础形象：种子确定性参数（表现层由资产渲染；捏脸自由参数随后可改）
    let seed = roll_u64()?;
    let hair_colors = ["black", "silver", "gold"];
    let eye_styles = ["calm", "sharp", "gentle", "starlit"];
    let outfit_tones = ["pine", "paper", "ink", "dawn"];
    let appearance = json!({
        "career": career.id,
        "baseSeed": format!("{seed:016x}"),
        "hairColor": hair_colors[(seed % 3) as usize],
        "eyeStyle": eye_styles[(seed / 3 % 4) as usize],
        "outfitTone": outfit_tones[(seed / 7 % 4) as usize],
        "stance": "scholar",
    });
    tx.execute(
        "UPDATE game_pets SET career = ?1, appearance_json = ?2, updated_at = ?3 WHERE line = ?4",
        params![career.id, appearance.to_string(), timestamp(now()?)?, line],
    )?;
    // requestId 重放标记（§7.8）：重试不再重掷形象
    if let Some(marker) = &promote_ref {
        tx.execute(
            "INSERT OR IGNORE INTO game_currency_ledger (kind, amount, source_type, ref_id, created_at) VALUES ('vitality', 0, 'career_promote', ?1, ?2)",
            params![marker, timestamp(now()?)?],
        )?;
    }
    let event = Store::event(
        &tx,
        "game.career_promoted",
        json!({ "line": line, "career": career.id, "level": level }),
    )?;
    tx.commit()?;
    emit(app, &event);
    overview(state)
}

/// 捏脸：仅允许白名单自由参数（键与取值域校验），固定特征槽位不可改
pub fn set_appearance<R: Runtime>(
    app: &AppHandle<R>,
    state: &GameState,
    line: &str,
    appearance: serde_json::Value,
) -> Result<GameOverview> {
    let obj = appearance
        .as_object()
        .ok_or_else(|| BackendError::new("invalid_appearance", "捏脸参数必须是对象"))?;
    for (key, value) in obj {
        let allowed = config::APPEARANCE_KEYS
            .iter()
            .find(|(name, _)| name == key)
            .ok_or_else(|| BackendError::new("invalid_appearance_key", "捏脸参数键不在白名单内"))?;
        let value = value.as_str().ok_or_else(|| {
            BackendError::new("invalid_appearance_value", "捏脸参数值必须是字符串")
        })?;
        if !allowed.1.contains(&value) {
            return Err(BackendError::new(
                "invalid_appearance_value",
                "捏脸参数取值不在允许范围内",
            ));
        }
    }
    let mut store = state.store()?;
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    // 缺行（播种前）按空形象处理
    let current: String = tx
        .query_row(
            "SELECT appearance_json FROM game_pets WHERE line = ?1",
            params![line],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or_else(|| "{}".into());
    let mut merged: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&current).unwrap_or_default();
    for (key, value) in obj {
        merged.insert(key.clone(), value.clone());
    }
    // 空行更新不生效：播种后参数才会持久化（首启即播种，正常路径不触此分支）
    tx.execute(
        "UPDATE game_pets SET appearance_json = ?1, updated_at = ?2 WHERE line = ?3",
        params![serde_json::to_string(&merged)?, timestamp(now()?)?, line],
    )?;
    let event = Store::event(&tx, "game.appearance_changed", json!({ "line": line }))?;
    tx.commit()?;
    emit(app, &event);
    overview(state)
}
