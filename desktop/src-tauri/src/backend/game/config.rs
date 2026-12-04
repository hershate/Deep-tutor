//! 激励层取值配置——数值唯一取值处，登记表见 note/游戏化体系设计.md。
//! 调整数值时本文件与登记表两处同步。

/// 9 大学习领域（预大学宠物属性线），顺序即初始图鉴顺序
pub const ATTRIBUTE_LINES: [&str; 9] = [
    "chinese",
    "math",
    "english",
    "physics",
    "chemistry",
    "biology",
    "politics",
    "history",
    "geography",
];

/// 宠物初始状态值（饱食/清洁/心情）
pub const INITIAL_HUNGER: i64 = 80;
pub const INITIAL_CLEANLINESS: i64 = 80;
pub const INITIAL_MOOD: i64 = 80;

/// 预大学等级上限（转职资格线，Phase 5/6 开放转职）
pub const PRE_UNIVERSITY_LEVEL_CAP: i64 = 60;

/// 升级消耗：从 n 级升到 n+1 级消耗 20 + n*10 源能（消费制，账本为余额唯一来源）
pub fn level_up_cost(current_level: i64) -> i64 {
    20 + current_level * 10
}

/// 发币数值（水龙头，见登记表第三节）：单位点奖励，全部经账本幂等入账
pub const GRANT_LECTURE_UNIT_ESSENCE: i64 = 10;
pub const GRANT_LECTURE_UNIT_VITALITY: i64 = 2;
pub const GRANT_REVIEW_REWARD_VITALITY: i64 = 2;
pub const GRANT_PRACTICE_SET_VITALITY: i64 = 8;
pub const GRANT_SUBJECTIVE_SHORT_VITALITY: i64 = 12;
pub const GRANT_SUBJECTIVE_ESSAY_VITALITY: i64 = 15;
pub const GRANT_EXAM_VITALITY: i64 = 30;
pub const GRANT_MISTAKE_MASTERED_VITALITY: i64 = 10;
pub const GRANT_CHECKIN_VITALITY: i64 = 5;
pub const GRANT_PLAN_STEP_ESSENCE: i64 = 5;
pub const GRANT_PLAN_STEP_VITALITY: i64 = 1;
pub const GRANT_FOCUS_PER30_VITALITY: i64 = 5;
pub const FOCUS_DAILY_CAP_VITALITY: i64 = 20;

/// 状态与掉级（登记表第四节）：每日自然衰减与照看动作
pub const DECAY_HUNGER_PER_DAY: f64 = 25.0;
pub const DECAY_CLEANLINESS_PER_DAY: f64 = 20.0;
pub const DECAY_MOOD_PER_DAY: f64 = 15.0;
pub const CARE_COST_VITALITY: i64 = 5;
pub const CARE_FEED_AMOUNT: i64 = 40;
pub const CARE_CLEAN_AMOUNT: i64 = 40;
pub const CARE_COMFORT_AMOUNT: i64 = 30;
pub const STAT_CAP: i64 = 100;
/// 虚弱持续满 72 小时掉 1 级（保底 1 级，宠物不死亡）
pub const WEAKEN_LEVEL_DOWN_HOURS: i64 = 72;
/// 惰性结算节流：距上次结算不足 1 小时则读路径跳过写库
pub const SETTLE_MIN_INTERVAL_HOURS: i64 = 1;

/// 秘境参数（登记表第八节）：层结构与奖励
pub const DUNGEON_TOTAL_LAYERS: i64 = 3;
pub const DUNGEON_LIVES: i64 = 3;
pub const DUNGEON_QUESTIONS_PER_LAYER: u32 = 5;
pub const DUNGEON_ABSOLUTE_LAYER_CHANCE: f64 = 0.005;
pub const DUNGEON_PUNISH_LAYER_CHANCE: f64 = 0.10;
pub const DUNGEON_REWARD_LAYER_CHANCE: f64 = 0.15;
pub const DUNGEON_LAYER_ESSENCE_BASE: i64 = 10;
pub const DUNGEON_LAYER_ESSENCE_PER_LAYER: i64 = 5;
pub const DUNGEON_LAYER_VITALITY_BASE: i64 = 20;
pub const DUNGEON_LAYER_VITALITY_PER_LAYER: i64 = 8;
pub const DUNGEON_REWARD_LAYER_BONUS_VITALITY: i64 = 30;
pub const DUNGEON_REVIVE_COST_VITALITY: i64 = 50;

/// 祈愿参数（登记表第七节，初始照原神公示口径）：概率与保底
pub const GACHA_FIVE_BASE: f64 = 0.006;
pub const GACHA_FIVE_SOFT_PITY_FROM: i64 = 74;
pub const GACHA_FIVE_SOFT_PITY_STEP: f64 = 0.06;
pub const GACHA_FIVE_HARD_PITY: i64 = 90;
pub const GACHA_FOUR_BASE: f64 = 0.051;
pub const GACHA_FOUR_HARD_PITY: i64 = 10;
/// 抽卡消耗：单抽 100 能量、十连 900 能量
pub const GACHA_COST_SINGLE: i64 = 100;
pub const GACHA_COST_TEN: i64 = 900;

/// 装备目录（可收藏藏品，效果表现于后续阶段）。acquire 途径：
/// shop 1–3★、gacha 4–5★、reward-layer 4★、absolute-layer 5★
pub struct EquipmentItem {
    pub id: &'static str,
    pub name: &'static str,
    pub stars: i64,
}

pub const EQUIPMENT_CATALOG: &[EquipmentItem] = &[
    EquipmentItem { id: "eq-3-standard", name: "制式·学徒徽记", stars: 3 },
    EquipmentItem { id: "eq-2-standard", name: "制式·修行腕带", stars: 2 },
    EquipmentItem { id: "eq-1-standard", name: "制式·初心绳结", stars: 1 },
    EquipmentItem { id: "eq-5-up", name: "器·观星杖", stars: 5 },
    EquipmentItem { id: "eq-5-plain", name: "器·龙脊枪", stars: 5 },
    EquipmentItem { id: "eq-4-up", name: "器·四叶灯", stars: 4 },
    EquipmentItem { id: "eq-4-a", name: "器·夜航盘", stars: 4 },
    EquipmentItem { id: "eq-4-b", name: "器·织星带", stars: 4 },
    EquipmentItem { id: "eq-absolute", name: "绝·星陨核", stars: 5 },
];

pub fn equipment_by_id(id: &str) -> Option<&'static EquipmentItem> {
    EQUIPMENT_CATALOG.iter().find(|item| item.id == id)
}

/// 商店在售（能量直购的制式装备）
pub const SHOP_EQUIPMENT: &[&str] = &["eq-3-standard", "eq-2-standard", "eq-1-standard"];
pub const SHOP_EQUIPMENT_COST: &[i64] = &[400, 150, 50];

/// 常驻池 5★/4★ 目录与 UP（限定池复用同一目录，UP 命中 eq-5-up/eq-4-up）
pub const GACHA_FIVE_POOL: &[&str] = &["eq-5-up", "eq-5-plain"];
pub const GACHA_FOUR_POOL: &[&str] = &["eq-4-up", "eq-4-a", "eq-4-b"];
pub const GACHA_FIVE_UP: &str = "eq-5-up";
pub const GACHA_FOUR_UP: &str = "eq-4-up";
