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
/// ⑭（S6）：转职后的等级上限（门类技能线随等级节点解锁）
pub const CAREER_LEVEL_CAP: i64 = 100;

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
/// D-07（S1）：单次结算计入的衰减天数上限——系统时钟大幅前拨时收敛损失
/// （待拍板⑩的建议值，可配置）
pub const SETTLE_MAX_CATCHUP_DAYS: i64 = 7;
/// S1：批量升级的单次级数上限（§7.8 的 times 1–10）
pub const LEVEL_UP_MAX_TIMES: i64 = 10;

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
/// ⑯（S4/S8）：挑战关（原惩罚关）奖励加成——更难且奖励更高（B 方案），
/// 不做「掉装备」剥夺（T3/T4/T8/T12）
pub const DUNGEON_CHALLENGE_LAYER_BONUS_VITALITY: i64 = 25;
/// ⑤（S4/S8）：降难重试的奖励折减系数（奖励减半）
pub const DUNGEON_RETRY_REWARD_HALF: i64 = 2;
/// ④（S4/S8）：连对回护触发阈值（每层至多一次，结算时回 1 生命）
pub const DUNGEON_STREAK_GUARD_THRESHOLD: i64 = 3;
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

/// 装备目录（⑬/S4：每件 1 条效果，沿用技能效果枚举；同名叠层 = 计数 × 效果）。
/// acquire 途径：shop 1–3★、gacha 4–5★、reward-layer 4★、absolute-layer 5★
pub struct EquipmentItem {
    pub id: &'static str,
    pub name: &'static str,
    pub stars: i64,
    pub effect: SkillEffect,
}

pub const EQUIPMENT_CATALOG: &[EquipmentItem] = &[
    EquipmentItem {
        id: "eq-3-standard",
        name: "制式·学徒徽记",
        stars: 3,
        effect: SkillEffect::ObjectiveVitalityBonusPct(5),
    },
    EquipmentItem {
        id: "eq-2-standard",
        name: "制式·修行腕带",
        stars: 2,
        effect: SkillEffect::CheckinVitalityBonus(1),
    },
    EquipmentItem {
        id: "eq-1-standard",
        name: "制式·初心绳结",
        stars: 1,
        effect: SkillEffect::ObjectiveVitalityBonusPct(3),
    },
    EquipmentItem {
        id: "eq-5-up",
        name: "器·观星杖",
        stars: 5,
        effect: SkillEffect::DungeonLifeBonus(1),
    },
    EquipmentItem {
        id: "eq-5-plain",
        name: "器·龙脊枪",
        stars: 5,
        effect: SkillEffect::SubjectiveVitalityBonusPct(10),
    },
    EquipmentItem {
        id: "eq-4-up",
        name: "器·四叶灯",
        stars: 4,
        effect: SkillEffect::ReviveDiscountPct(10),
    },
    EquipmentItem {
        id: "eq-4-a",
        name: "器·夜航盘",
        stars: 4,
        effect: SkillEffect::CheckinVitalityBonus(2),
    },
    EquipmentItem {
        id: "eq-4-b",
        name: "器·织星带",
        stars: 4,
        effect: SkillEffect::DelayBonusHours(12),
    },
    EquipmentItem {
        id: "eq-absolute",
        name: "绝·星陨核",
        stars: 5,
        effect: SkillEffect::ObjectiveVitalityBonusPct(10),
    },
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

/// 技能效果类型（只作用于游戏经济与秘境辅助，不作用于判分）
pub enum SkillEffect {
    /// 客观题组完成能量 +X%
    ObjectiveVitalityBonusPct(i64),
    /// 主观题评分完成能量 +X%
    SubjectiveVitalityBonusPct(i64),
    /// 打卡能量额外 +X
    CheckinVitalityBonus(i64),
    /// 秘境生命上限 +X
    DungeonLifeBonus(i64),
    /// 复活费用 -X%
    ReviveDiscountPct(i64),
    /// 延缓道具持续 +X 小时（道具系统后续接入）
    DelayBonusHours(i64),
}

pub struct SkillDef {
    pub id: &'static str,
    pub line: &'static str,
    pub name: &'static str,
    pub unlock_level: i64,
    pub effect: SkillEffect,
}

impl SkillEffect {
    /// G-17（S2）：效果的一句话说明（配置生成，界面直出，不再让用户猜）
    pub fn text(&self) -> String {
        match self {
            SkillEffect::CheckinVitalityBonus(value) => format!("打卡能量 +{value}"),
            SkillEffect::ObjectiveVitalityBonusPct(value) => format!("客观题能量 +{value}%"),
            SkillEffect::SubjectiveVitalityBonusPct(value) => format!("主观题能量 +{value}%"),
            SkillEffect::DungeonLifeBonus(value) => format!("秘境生命 +{value}"),
            SkillEffect::ReviveDiscountPct(value) => format!("复活费用 -{value}%"),
            SkillEffect::DelayBonusHours(value) => format!("虚弱掉级延缓 {value} 小时"),
        }
    }
}

/// G-17（S2）：捏脸白名单的中文标签（键 → 名称；取值 → 名称）。
/// 后端经 get_game_overview 下发，前端不再维护英文键值映射
pub fn appearance_key_label(key: &str) -> String {
    match key {
        "hairColor" => "发色".to_string(),
        "eyeStyle" => "眼神".to_string(),
        "outfitTone" => "衣着".to_string(),
        "stance" => "姿态".to_string(),
        _ => key.to_string(),
    }
}

pub fn appearance_value_label(key: &str, value: &str) -> String {
    match (key, value) {
        ("hairColor", "black") => "乌黑".into(),
        ("hairColor", "silver") => "银灰".into(),
        ("hairColor", "gold") => "鎏金".into(),
        ("hairColor", "azure") => "黛蓝".into(),
        ("hairColor", "crimson") => "绛红".into(),
        ("eyeStyle", "calm") => "沉静".into(),
        ("eyeStyle", "sharp") => "锐利".into(),
        ("eyeStyle", "gentle") => "温柔".into(),
        ("eyeStyle", "starlit") => "星眸".into(),
        ("outfitTone", "pine") => "松青".into(),
        ("outfitTone", "paper") => "素白".into(),
        ("outfitTone", "ink") => "墨黑".into(),
        ("outfitTone", "dawn") => "曙光".into(),
        ("stance", "scholar") => "书生".into(),
        ("stance", "guardian") => "守护".into(),
        ("stance", "wanderer") => "游历".into(),
        _ => value.to_string(),
    }
}

/// 固定技能表（登记表第六节，预大学段；等级节点解锁）
pub const SKILL_CATALOG: &[SkillDef] = &[
    SkillDef {
        id: "sk-cn-miaobi",
        line: "chinese",
        name: "妙笔",
        unlock_level: 5,
        effect: SkillEffect::SubjectiveVitalityBonusPct(10),
    },
    SkillDef {
        id: "sk-cn-wenxin",
        line: "chinese",
        name: "文心",
        unlock_level: 15,
        effect: SkillEffect::CheckinVitalityBonus(2),
    },
    SkillDef {
        id: "sk-cn-jinnang",
        line: "chinese",
        name: "锦囊",
        unlock_level: 30,
        effect: SkillEffect::DungeonLifeBonus(0),
    },
    SkillDef {
        id: "sk-cn-haoran",
        line: "chinese",
        name: "浩然之气",
        unlock_level: 60,
        effect: SkillEffect::DungeonLifeBonus(1),
    },
    SkillDef {
        id: "sk-math-susuan",
        line: "math",
        name: "速算",
        unlock_level: 5,
        effect: SkillEffect::ObjectiveVitalityBonusPct(10),
    },
    SkillDef {
        id: "sk-math-yunyan",
        line: "math",
        name: "推演",
        unlock_level: 15,
        effect: SkillEffect::ObjectiveVitalityBonusPct(5),
    },
    SkillDef {
        id: "sk-math-yunchou",
        line: "math",
        name: "运筹",
        unlock_level: 45,
        effect: SkillEffect::ReviveDiscountPct(10),
    },
    SkillDef {
        id: "sk-math-dayan",
        line: "math",
        name: "大衍",
        unlock_level: 60,
        effect: SkillEffect::DungeonLifeBonus(1),
    },
    SkillDef {
        id: "sk-en-yuqiao",
        line: "english",
        name: "语桥",
        unlock_level: 5,
        effect: SkillEffect::CheckinVitalityBonus(2),
    },
    SkillDef {
        id: "sk-en-yuanhang",
        line: "english",
        name: "远航",
        unlock_level: 15,
        effect: SkillEffect::CheckinVitalityBonus(3),
    },
    SkillDef {
        id: "sk-en-bolan",
        line: "english",
        name: "博览",
        unlock_level: 45,
        effect: SkillEffect::ObjectiveVitalityBonusPct(20),
    },
    SkillDef {
        id: "sk-en-shijie",
        line: "english",
        name: "世界之窗",
        unlock_level: 60,
        effect: SkillEffect::DungeonLifeBonus(1),
    },
    SkillDef {
        id: "sk-phy-guanxing",
        line: "physics",
        name: "惯性",
        unlock_level: 5,
        effect: SkillEffect::CheckinVitalityBonus(2),
    },
    SkillDef {
        id: "sk-phy-shouheng",
        line: "physics",
        name: "守恒",
        unlock_level: 15,
        effect: SkillEffect::ReviveDiscountPct(10),
    },
    SkillDef {
        id: "sk-phy-ganggan",
        line: "physics",
        name: "杠杆",
        unlock_level: 30,
        effect: SkillEffect::ReviveDiscountPct(30),
    },
    SkillDef {
        id: "sk-phy-changyu",
        line: "physics",
        name: "场域",
        unlock_level: 60,
        effect: SkillEffect::DungeonLifeBonus(1),
    },
    SkillDef {
        id: "sk-che-cuihua",
        line: "chemistry",
        name: "催化",
        unlock_level: 5,
        effect: SkillEffect::ObjectiveVitalityBonusPct(10),
    },
    SkillDef {
        id: "sk-che-huanchong",
        line: "chemistry",
        name: "缓冲",
        unlock_level: 15,
        effect: SkillEffect::ObjectiveVitalityBonusPct(10),
    },
    SkillDef {
        id: "sk-che-wending",
        line: "chemistry",
        name: "稳定态",
        unlock_level: 60,
        effect: SkillEffect::DelayBonusHours(12),
    },
    SkillDef {
        id: "sk-bio-guanghe",
        line: "biology",
        name: "光合",
        unlock_level: 5,
        effect: SkillEffect::CheckinVitalityBonus(2),
    },
    SkillDef {
        id: "sk-bio-gongsheng",
        line: "biology",
        name: "共生",
        unlock_level: 15,
        effect: SkillEffect::CheckinVitalityBonus(3),
    },
    SkillDef {
        id: "sk-bio-shengtaiwei",
        line: "biology",
        name: "生态位",
        unlock_level: 60,
        effect: SkillEffect::DungeonLifeBonus(1),
    },
    SkillDef {
        id: "sk-pol-mingli",
        line: "politics",
        name: "明理",
        unlock_level: 5,
        effect: SkillEffect::CheckinVitalityBonus(2),
    },
    SkillDef {
        id: "sk-pol-gongxin",
        line: "politics",
        name: "公信",
        unlock_level: 30,
        effect: SkillEffect::SubjectiveVitalityBonusPct(15),
    },
    SkillDef {
        id: "sk-pol-xietong",
        line: "politics",
        name: "协同",
        unlock_level: 45,
        effect: SkillEffect::CheckinVitalityBonus(4),
    },
    SkillDef {
        id: "sk-pol-daju",
        line: "politics",
        name: "大局观",
        unlock_level: 60,
        effect: SkillEffect::DungeonLifeBonus(1),
    },
    SkillDef {
        id: "sk-his-jianwang",
        line: "history",
        name: "鉴往",
        unlock_level: 5,
        effect: SkillEffect::ObjectiveVitalityBonusPct(10),
    },
    SkillDef {
        id: "sk-his-biannian",
        line: "history",
        name: "编年",
        unlock_level: 15,
        effect: SkillEffect::CheckinVitalityBonus(3),
    },
    SkillDef {
        id: "sk-his-tongbian",
        line: "history",
        name: "通变",
        unlock_level: 45,
        effect: SkillEffect::SubjectiveVitalityBonusPct(20),
    },
    SkillDef {
        id: "sk-his-yijing",
        line: "history",
        name: "以史为镜",
        unlock_level: 60,
        effect: SkillEffect::DungeonLifeBonus(1),
    },
    SkillDef {
        id: "sk-geo-guanlan",
        line: "geography",
        name: "观澜",
        unlock_level: 5,
        effect: SkillEffect::CheckinVitalityBonus(2),
    },
    SkillDef {
        id: "sk-geo-jifeng",
        line: "geography",
        name: "季风",
        unlock_level: 15,
        effect: SkillEffect::CheckinVitalityBonus(3),
    },
    SkillDef {
        id: "sk-geo-luopan",
        line: "geography",
        name: "罗盘",
        unlock_level: 30,
        effect: SkillEffect::ObjectiveVitalityBonusPct(15),
    },
    SkillDef {
        id: "sk-geo-shanchuan",
        line: "geography",
        name: "山川表里",
        unlock_level: 60,
        effect: SkillEffect::DungeonLifeBonus(1),
    },
];

/// 携带技能上限
pub const CARRIED_SKILL_LIMIT: usize = 4;

/// 大学 13 门类职业线（登记表第二节；出题范围字段供后续秘境扩展）
pub struct CareerDef {
    pub id: &'static str,
    pub name: &'static str,
    pub trait_slots: &'static [&'static str],
    pub source_lines: &'static [&'static str],
}

/// ⑭/S6：门类技能线基础——每门类 2 条（Lv 70/90 解锁），效果沿用技能枚举。
/// id 前缀 csk-；line 字段存门类 id（转职后的宠物按 career 解锁/携带）
pub const CAREER_SKILL_CATALOG: &[SkillDef] = &[
    SkillDef {
        id: "csk-phi-dialectic",
        line: "philosophy",
        name: "思辨辩证",
        unlock_level: 70,
        effect: SkillEffect::ObjectiveVitalityBonusPct(10),
    },
    SkillDef {
        id: "csk-phi-reflect",
        line: "philosophy",
        name: "静观自省",
        unlock_level: 90,
        effect: SkillEffect::CheckinVitalityBonus(4),
    },
    SkillDef {
        id: "csk-eco-ledger",
        line: "economics",
        name: "复式账目",
        unlock_level: 70,
        effect: SkillEffect::ObjectiveVitalityBonusPct(10),
    },
    SkillDef {
        id: "csk-eco-insight",
        line: "economics",
        name: "洞悉周期",
        unlock_level: 90,
        effect: SkillEffect::CheckinVitalityBonus(4),
    },
    SkillDef {
        id: "csk-law-precedent",
        line: "law",
        name: "判例推演",
        unlock_level: 70,
        effect: SkillEffect::ObjectiveVitalityBonusPct(10),
    },
    SkillDef {
        id: "csk-law-defense",
        line: "law",
        name: "庭辩守御",
        unlock_level: 90,
        effect: SkillEffect::DungeonLifeBonus(1),
    },
    SkillDef {
        id: "csk-edu-mentor",
        line: "education",
        name: "循循善诱",
        unlock_level: 70,
        effect: SkillEffect::SubjectiveVitalityBonusPct(10),
    },
    SkillDef {
        id: "csk-edu-scaffold",
        line: "education",
        name: "阶梯教学",
        unlock_level: 90,
        effect: SkillEffect::CheckinVitalityBonus(4),
    },
    SkillDef {
        id: "csk-lit-annot",
        line: "literature",
        name: "批注笺注",
        unlock_level: 70,
        effect: SkillEffect::SubjectiveVitalityBonusPct(10),
    },
    SkillDef {
        id: "csk-lit-lyric",
        line: "literature",
        name: "吟咏成章",
        unlock_level: 90,
        effect: SkillEffect::CheckinVitalityBonus(4),
    },
    SkillDef {
        id: "csk-his-chronicle",
        line: "history",
        name: "编年钩沉",
        unlock_level: 70,
        effect: SkillEffect::ObjectiveVitalityBonusPct(10),
    },
    SkillDef {
        id: "csk-his-context",
        line: "history",
        name: "以史为鉴",
        unlock_level: 90,
        effect: SkillEffect::DungeonLifeBonus(1),
    },
    SkillDef {
        id: "csk-sci-method",
        line: "science",
        name: "科学方法",
        unlock_level: 70,
        effect: SkillEffect::ObjectiveVitalityBonusPct(10),
    },
    SkillDef {
        id: "csk-sci-rigor",
        line: "science",
        name: "严格论证",
        unlock_level: 90,
        effect: SkillEffect::SubjectiveVitalityBonusPct(10),
    },
    SkillDef {
        id: "csk-eng-modular",
        line: "engineering",
        name: "模块化思维",
        unlock_level: 70,
        effect: SkillEffect::ObjectiveVitalityBonusPct(10),
    },
    SkillDef {
        id: "csk-eng-prototype",
        line: "engineering",
        name: "快速原型",
        unlock_level: 90,
        effect: SkillEffect::DungeonLifeBonus(1),
    },
    SkillDef {
        id: "csk-agr-cultivate",
        line: "agriculture",
        name: "深耕细作",
        unlock_level: 70,
        effect: SkillEffect::CheckinVitalityBonus(4),
    },
    SkillDef {
        id: "csk-agr-ecology",
        line: "agriculture",
        name: "生态循环",
        unlock_level: 90,
        effect: SkillEffect::DungeonLifeBonus(1),
    },
    SkillDef {
        id: "csk-med-diagnose",
        line: "medicine",
        name: "辨证诊断",
        unlock_level: 70,
        effect: SkillEffect::ObjectiveVitalityBonusPct(10),
    },
    SkillDef {
        id: "csk-med-care",
        line: "medicine",
        name: "仁心仁术",
        unlock_level: 90,
        effect: SkillEffect::ReviveDiscountPct(10),
    },
    SkillDef {
        id: "csk-mgmt-coordinate",
        line: "management",
        name: "统筹协调",
        unlock_level: 70,
        effect: SkillEffect::CheckinVitalityBonus(4),
    },
    SkillDef {
        id: "csk-mgmt-review",
        line: "management",
        name: "复盘方法",
        unlock_level: 90,
        effect: SkillEffect::SubjectiveVitalityBonusPct(10),
    },
    SkillDef {
        id: "csk-art-appreciate",
        line: "arts",
        name: "审美鉴赏",
        unlock_level: 70,
        effect: SkillEffect::SubjectiveVitalityBonusPct(10),
    },
    SkillDef {
        id: "csk-art-create",
        line: "arts",
        name: "创作表达",
        unlock_level: 90,
        effect: SkillEffect::CheckinVitalityBonus(4),
    },
    SkillDef {
        id: "csk-inter-synthesis",
        line: "interdisciplinary",
        name: "交叉综合",
        unlock_level: 70,
        effect: SkillEffect::ObjectiveVitalityBonusPct(10),
    },
    SkillDef {
        id: "csk-inter-bridge",
        line: "interdisciplinary",
        name: "跨界迁移",
        unlock_level: 90,
        effect: SkillEffect::CheckinVitalityBonus(4),
    },
];

/// 捏脸自由参数白名单（键与取值域；固定特征槽位不可改）
pub const APPEARANCE_KEYS: &[(&str, &[&str])] = &[
    (
        "hairColor",
        &["black", "silver", "gold", "azure", "crimson"],
    ),
    ("eyeStyle", &["calm", "sharp", "gentle", "starlit"]),
    ("outfitTone", &["pine", "paper", "ink", "dawn"]),
    ("stance", &["scholar", "guardian", "wanderer"]),
];

pub const CAREER_CATALOG: &[CareerDef] = &[
    CareerDef {
        id: "philosophy",
        name: "哲学·思者",
        trait_slots: &["星徽长袍", "持卷手姿"],
        source_lines: &["politics", "chinese"],
    },
    CareerDef {
        id: "economics",
        name: "经济学·算师",
        trait_slots: &["算珠腰饰", "账册"],
        source_lines: &["math", "politics"],
    },
    CareerDef {
        id: "law",
        name: "法学·律者",
        trait_slots: &["天平纹章", "正装"],
        source_lines: &["politics", "chinese"],
    },
    CareerDef {
        id: "education",
        name: "教育学·启蒙师",
        trait_slots: &["烛光纹", "教案"],
        source_lines: &[
            "chinese",
            "math",
            "english",
            "physics",
            "chemistry",
            "biology",
            "politics",
            "history",
            "geography",
        ],
    },
    CareerDef {
        id: "literature",
        name: "文学·文士",
        trait_slots: &["笔架", "砚台挂饰"],
        source_lines: &["chinese", "english", "history"],
    },
    CareerDef {
        id: "history",
        name: "历史学·观史者",
        trait_slots: &["编年卷轴", "青铜纹"],
        source_lines: &["history", "chinese", "politics"],
    },
    CareerDef {
        id: "science",
        name: "理学·格物者",
        trait_slots: &["测量仪", "星图披风"],
        source_lines: &["math", "physics", "chemistry", "biology", "geography"],
    },
    CareerDef {
        id: "engineering",
        name: "工学·机师",
        trait_slots: &["工装", "工具腰带"],
        source_lines: &["math", "physics", "chemistry", "geography"],
    },
    CareerDef {
        id: "agriculture",
        name: "农学·生农师",
        trait_slots: &["麦穗纹", "园艺手套"],
        source_lines: &["biology", "chemistry", "geography"],
    },
    CareerDef {
        id: "medicine",
        name: "医学·医者",
        trait_slots: &["白袍", "银针挂饰"],
        source_lines: &["biology", "chemistry"],
    },
    CareerDef {
        id: "management",
        name: "管理学·统筹师",
        trait_slots: &["怀表", "组织纹章"],
        source_lines: &["politics", "math", "geography"],
    },
    CareerDef {
        id: "arts",
        name: "艺术学·艺匠",
        trait_slots: &["调色披巾", "乐器槽位"],
        source_lines: &["chinese", "geography"],
    },
    CareerDef {
        id: "interdisciplinary",
        name: "交叉学科·拓界者",
        trait_slots: &["双色纹章"],
        source_lines: &[
            "chinese",
            "math",
            "english",
            "physics",
            "chemistry",
            "biology",
            "politics",
            "history",
            "geography",
        ],
    },
];

pub fn career_by_id(id: &str) -> Option<&'static CareerDef> {
    CAREER_CATALOG.iter().find(|career| career.id == id)
}

/// 转职门槛：预大学满 60 级
pub const PROMOTE_MIN_LEVEL: i64 = 60;
