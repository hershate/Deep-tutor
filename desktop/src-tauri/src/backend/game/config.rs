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
