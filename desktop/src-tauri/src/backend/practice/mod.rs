pub mod bank;
pub mod bank_review;
pub mod commands;
pub mod exams;
pub mod mastery;
pub mod network;
pub mod subjective;
pub mod variants;

use super::commands::emit;
use super::error::{BackendError, Result};
use super::learning::{self, Citation, LearningState, Source};
use super::providers::{self, ChatMessage, ProviderState};
use super::store::{BackendEvent, Store};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Runtime};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

const GENERATION_SYSTEM: &str = "你是学习测评命题器。依据给定知识节点与可选资料命题，只返回符合要求的 JSON 对象。有资料时所有引用必须逐字来自原文；没有资料时可依据节点信息出通用题，但引用必须为空。不能虚构学习证据、链接或答案。";

/// 123#2：单份资料进入 prompt 的上限（原有口径不变）
const MAX_SOURCE_CHARS: usize = 12_000;
/// 123#2：跨资料总预算，对齐 knowledge 域 10#23 的 64k 总闸口径
const MAX_TOTAL_SOURCE_CHARS: usize = 64_000;

pub struct PracticeState {
    database_path: PathBuf,
    providers: ProviderState,
    learning: LearningState,
    active: Arc<Mutex<HashMap<i64, Arc<AtomicBool>>>>,
    grading_active: Arc<Mutex<HashMap<i64, Arc<AtomicBool>>>>,
    /// 123#4：主观评分并发闸——整卷主观题快速提交原先按题无界扇出
    /// 线程/连接/模型请求；在飞评分计数压到 MAX_CONCURRENT_GRADING，
    /// 多余 worker 在线程内排队等许可（提交仍即时返回 grading 状态）
    grading_permits: Arc<Mutex<usize>>,
}

impl PracticeState {
    pub fn new(path: &Path, providers: &ProviderState, learning: &LearningState) -> Self {
        Self {
            database_path: path.to_path_buf(),
            providers: providers.shared(),
            learning: learning.shared(),
            active: Arc::new(Mutex::new(HashMap::new())),
            grading_active: Arc::new(Mutex::new(HashMap::new())),
            grading_permits: Arc::new(Mutex::new(0)),
        }
    }

    #[cfg(test)]
    pub fn for_tests() -> Result<Self> {
        let learning = LearningState::for_tests()?;
        Ok(Self {
            database_path: learning.database_path().to_path_buf(),
            providers: learning.provider_state(),
            learning,
            active: Arc::new(Mutex::new(HashMap::new())),
            grading_active: Arc::new(Mutex::new(HashMap::new())),
            grading_permits: Arc::new(Mutex::new(0)),
        })
    }

    pub fn shared(&self) -> Self {
        Self {
            database_path: self.database_path.clone(),
            providers: self.providers.shared(),
            learning: self.learning.shared(),
            active: Arc::clone(&self.active),
            grading_active: Arc::clone(&self.grading_active),
            grading_permits: Arc::clone(&self.grading_permits),
        }
    }

    pub fn store(&self) -> Result<Store> {
        Store::new(self.database_path.clone())
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PracticeSet {
    pub id: i64,
    pub mode: String,
    pub status: String,
    pub plan_id: String,
    pub stage_id: Option<String>,
    pub node_id: Option<String>,
    pub provider_id: String,
    pub difficulty: String,
    pub feedback_mode: String,
    pub kinds: Vec<String>,
    pub variant_of: Option<i64>,
    pub exam_time_limit_minutes: Option<u32>,
    pub exam_started_at: Option<String>,
    pub exam_deadline: Option<String>,
    pub pass_score_percent: Option<u8>,
    pub total_questions: u32,
    pub answered_questions: u32,
    /// 03#2：hints 模式不公布 set 级总分（与逐题遮蔽同口径）
    pub score: Option<f64>,
    pub max_score: Option<f64>,
    pub attempt: u32,
    pub request_id: Option<String>,
    pub error: Option<BackendError>,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RubricCriterion {
    pub id: String,
    pub description: String,
    pub points: f64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PracticeQuestion {
    pub id: i64,
    pub position: u32,
    pub kind: String,
    pub prompt: String,
    pub options: Vec<String>,
    pub hint: String,
    pub difficulty: u8,
    pub node_ids: Vec<String>,
    pub citations: Vec<Citation>,
    pub rubric: Vec<RubricCriterion>,
    pub variant_of: Option<i64>,
    pub bookmarked: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PracticeGenerationMetrics {
    pub set_id: i64,
    pub started_at: String,
    pub first_question_at: Option<String>,
    pub ready_at: Option<String>,
    pub first_pass_questions: u32,
    pub retry_count: u32,
    pub model_calls: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PracticeSetDetail {
    pub set: PracticeSet,
    pub metrics: Option<PracticeGenerationMetrics>,
    pub questions: Vec<PracticeQuestion>,
    pub answers: Vec<AnswerView>,
    pub answered_question_ids: Vec<i64>,
    pub exam_expired: bool,
    pub exam_remaining_seconds: Option<i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerView {
    pub id: i64,
    pub question_id: i64,
    pub score: Option<f64>,
    pub max_score: Option<f64>,
    pub correct: Option<bool>,
    pub feedback: Value,
    pub status: String,
    pub error: Option<BackendError>,
    pub request_id: Option<String>,
    pub response: Value,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerResult {
    pub answer: AnswerView,
    pub set: PracticeSet,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Mistake {
    pub question_id: i64,
    pub set_id: i64,
    pub plan_id: String,
    pub stage_id: Option<String>,
    pub kind: String,
    pub prompt: String,
    pub node_ids: Vec<String>,
    pub reason: String,
    pub wrong_count: u32,
    pub last_wrong_at: String,
    pub mastered: bool,
    pub mastered_question_id: Option<i64>,
    // 98#7：导出载荷补全——choice 无选项、fill/short 无参考答案（答案本体在
    // answer_json 而非 reason 解析文本）、全部缺引用，导出文件无法脱离
    // 原库重建可作答的复习材料
    pub options: Vec<String>,
    pub answer: Value,
    pub citations: Value,
    pub error_type: String,
    pub attribution_plan_id: Option<i64>,
    pub attribution_node_key: Option<String>,
    pub attribution_confidence: Option<f64>,
    pub error_evidence: Value,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GenerateInput {
    /// 随机/秘境模式可空（v7：无方案锚定，plan_id NULL）
    pub plan_id: Option<String>,
    pub stage_id: Option<String>,
    pub node_id: Option<String>,
    pub count: Option<u32>,
    pub difficulty: Option<String>,
    pub feedback_mode: Option<String>,
    pub kinds: Option<Vec<String>>,
    pub mode: Option<String>,
    pub variant_of: Option<i64>,
    pub time_limit_minutes: Option<u32>,
    pub pass_score_percent: Option<u8>,
    /// 随机模式：9 大学习领域 id（chinese…geography）与学段标签
    pub subject_line: Option<String>,
    pub subject_stage: Option<String>,
    /// S1（D-14）：秘境代出题时的所属运行——普通/随机练习为 None。
    /// 带归属的题组不出现在练习页历史，也只在所属运行进行中时可作答
    pub dungeon_run_id: Option<i64>,
}

/// 随机模式的学科领域白名单（B-s14/S0-②）：与 game/config.rs 的
/// ATTRIBUTE_LINES 同源同序；practice 不反向依赖 game 域，此处按值平铺，
/// 两表一致性由 game/tests.rs 的领域播种测试与前端下拉共同兜底
const RANDOM_SUBJECT_LINES: &[&str] = &[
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
/// 随机模式的学段白名单（B-s14/S0-②）
const RANDOM_STAGES: &[&str] = &["junior", "senior"];

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct QuestionDraft {
    kind: String,
    prompt: String,
    #[serde(default)]
    options: Vec<String>,
    answer: Value,
    hint: String,
    explanation: String,
    citations: Vec<Citation>,
    node_ids: Vec<String>,
    #[serde(default)]
    difficulty: Option<u8>,
    #[serde(default)]
    rubric: Vec<RubricCriterion>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct QuestionDrafts {
    questions: Vec<QuestionDraft>,
}

fn now() -> Result<String> {
    Ok(OffsetDateTime::now_utc().format(&Rfc3339)?)
}

pub fn migrate(conn: &Connection) -> Result<()> {
    // v7：plan_id 放宽为可空（随机/秘境题组无方案锚定）。SQLite 不能直接改
    // 列约束，按官方流程关 FK 重建父表；旧库 plan_id 恒非空，数据原样迁回。
    // notnull 标记为 0 时（新库或已重建）跳过
    let plan_notnull: i64 = conn
        .query_row(
            "SELECT notnull FROM pragma_table_info('practice_sets') WHERE name = 'plan_id'",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);
    if plan_notnull != 0 {
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             CREATE TABLE practice_sets_v7 (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                mode TEXT NOT NULL,
                status TEXT NOT NULL,
                plan_id INTEGER REFERENCES learning_plans(id) ON DELETE CASCADE,
                stage_id TEXT,
                provider_id TEXT NOT NULL,
                difficulty TEXT NOT NULL,
                feedback_mode TEXT NOT NULL,
                kinds_json TEXT NOT NULL DEFAULT '[\"choice\", \"fill\"]',
                total_questions INTEGER NOT NULL,
                score REAL NOT NULL DEFAULT 0,
                max_score REAL NOT NULL DEFAULT 0,
                attempt INTEGER NOT NULL DEFAULT 1,
                request_id TEXT,
                error_code TEXT,
                error_message TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                completed_at TEXT,
                node_id TEXT,
                exam_time_limit_minutes INTEGER,
                exam_started_at TEXT,
                exam_deadline TEXT,
                pass_score_percent INTEGER
             );
             INSERT INTO practice_sets_v7
                (id, mode, status, plan_id, stage_id, provider_id, difficulty, feedback_mode, kinds_json, total_questions, score, max_score, attempt, request_id, error_code, error_message, created_at, updated_at, completed_at, node_id, exam_time_limit_minutes, exam_started_at, exam_deadline, pass_score_percent)
             SELECT
                id, mode, status, plan_id, stage_id, provider_id, difficulty, feedback_mode, kinds_json, total_questions, score, max_score, attempt, request_id, error_code, error_message, created_at, updated_at, completed_at, node_id, exam_time_limit_minutes, exam_started_at, exam_deadline, pass_score_percent
             FROM practice_sets;
             DROP TABLE practice_sets;
             ALTER TABLE practice_sets_v7 RENAME TO practice_sets;
             PRAGMA foreign_keys = ON;",
        )?;
    }
    // v11（S1-c）：题组归属——秘境代出题时记录所属运行，供练习页隔离与
    // 「秘境题组只接受所属运行正在进行时的作答」校验使用（D-14 隔离部分）。
    // 必须在基础建表与 v7 重建都结束之后执行：空库上表尚不存在，重建按
    // 显式列拷贝会连带删掉先补的列
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS practice_sets (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            mode TEXT NOT NULL,
            status TEXT NOT NULL,
            -- v7：随机/秘境模式无方案锚定，plan_id 放宽为可空（NULL=随机题组）
            plan_id INTEGER REFERENCES learning_plans(id) ON DELETE CASCADE,
            -- v11（S1-c）：秘境代出题时的所属运行，普通/随机练习为 NULL
            dungeon_run_id INTEGER,
            stage_id TEXT,
            provider_id TEXT NOT NULL,
            difficulty TEXT NOT NULL,
            feedback_mode TEXT NOT NULL,
            kinds_json TEXT NOT NULL DEFAULT '[\"choice\", \"fill\"]',
            total_questions INTEGER NOT NULL,
            score REAL NOT NULL DEFAULT 0,
            max_score REAL NOT NULL DEFAULT 0,
            attempt INTEGER NOT NULL DEFAULT 1,
            request_id TEXT,
            error_code TEXT,
            error_message TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            completed_at TEXT
        );
        CREATE TABLE IF NOT EXISTS practice_questions (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            set_id INTEGER NOT NULL REFERENCES practice_sets(id) ON DELETE CASCADE,
            position INTEGER NOT NULL,
            kind TEXT NOT NULL,
            prompt TEXT NOT NULL,
            options_json TEXT NOT NULL,
            answer_json TEXT NOT NULL,
            hint TEXT NOT NULL,
            explanation TEXT NOT NULL,
            citations_json TEXT NOT NULL,
            node_ids_json TEXT NOT NULL,
            difficulty INTEGER NOT NULL,
            variant_of INTEGER,
            UNIQUE(set_id, position)
        );
        CREATE TABLE IF NOT EXISTS practice_answers (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            question_id INTEGER NOT NULL UNIQUE REFERENCES practice_questions(id) ON DELETE CASCADE,
            set_id INTEGER NOT NULL REFERENCES practice_sets(id) ON DELETE CASCADE,
            response_json TEXT NOT NULL,
            score REAL NOT NULL,
            max_score REAL NOT NULL,
            correct INTEGER NOT NULL,
            feedback_json TEXT NOT NULL,
            status TEXT NOT NULL,
            grader_request_id TEXT,
            created_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS practice_mistakes (
            question_id INTEGER PRIMARY KEY REFERENCES practice_questions(id) ON DELETE CASCADE,
            reason TEXT NOT NULL,
            wrong_count INTEGER NOT NULL DEFAULT 1,
            last_wrong_at TEXT NOT NULL,
            mastered INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS practice_bookmarks (
            question_id INTEGER PRIMARY KEY REFERENCES practice_questions(id) ON DELETE CASCADE,
            created_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS practice_generation_metrics (
            set_id INTEGER PRIMARY KEY REFERENCES practice_sets(id) ON DELETE CASCADE,
            started_at TEXT NOT NULL,
            first_question_at TEXT,
            ready_at TEXT,
            first_pass_questions INTEGER NOT NULL DEFAULT 0,
            retry_count INTEGER NOT NULL DEFAULT 0,
            model_calls INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        -- 27#5：答题提交/详情/计数按 set_id 过滤 practice_answers，仅 PK+
        -- UNIQUE(question_id) 时为全表扫
        -- 53#5：报表/dashboard 按 status+created_at 窗口过滤——叠加索引消除
        -- 热路径全表扫
        CREATE INDEX IF NOT EXISTS practice_answers_set ON practice_answers(set_id);
        CREATE INDEX IF NOT EXISTS practice_answers_status_created
            ON practice_answers(status, created_at);",
    )?;
    let mut statement = conn.prepare("PRAGMA table_info(practice_sets)")?;
    let columns = statement
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    if !columns.iter().any(|column| column == "kinds_json") {
        conn.execute("ALTER TABLE practice_sets ADD COLUMN kinds_json TEXT NOT NULL DEFAULT '[\"choice\", \"fill\"]'", [])?;
    }
    if !columns.iter().any(|column| column == "node_id") {
        conn.execute("ALTER TABLE practice_sets ADD COLUMN node_id TEXT", [])?;
    }
    subjective::migrate(conn)?;
    variants::migrate(conn)?;
    exams::migrate(conn)?;
    // v11（S1-c）：题组归属——秘境代出题时记录所属运行，供练习页隔离与
    // 「秘境题组只接受所属运行正在进行时的作答」校验使用（D-14 隔离部分）。
    // 必须在基础建表与 v7 重建都结束之后执行：空库上表尚不存在，重建按
    // 显式列拷贝会连带删掉先补的列；新库由基础 CREATE 直接带此列
    crate::backend::store::ensure_column(
        conn,
        "practice_sets",
        "dungeon_run_id",
        "dungeon_run_id INTEGER",
    )?;
    // v12（B-s10/S2）：主观题草稿落库——应用被意外关闭后回到原题原文
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS practice_answer_drafts (
            question_id INTEGER PRIMARY KEY REFERENCES practice_questions(id) ON DELETE CASCADE,
            text TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );",
    )?;
    // v13（S5/G-07）：难度带状态——按「领域 × 学段」维护首答正确率 EMA
    // 与当前难度档（§8.3，目标正确率约 85%）
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS practice_difficulty_state (
            line TEXT NOT NULL,
            stage TEXT NOT NULL,
            ema_correct REAL NOT NULL DEFAULT 0.85,
            samples INTEGER NOT NULL DEFAULT 0,
            current_difficulty REAL NOT NULL DEFAULT 3,
            updated_at TEXT NOT NULL,
            PRIMARY KEY (line, stage)
        );",
    )?;
    bank::migrate(conn)?;
    mastery::migrate(conn)?;
    Ok(())
}

/// S5/G-07：读取难度带（无状态行返回默认：EMA 0.85、档位 3）
fn difficulty_band(conn: &Connection, line: &str, stage: &str) -> Result<(f64, f64)> {
    let row = conn
        .query_row(
            "SELECT ema_correct, current_difficulty FROM practice_difficulty_state WHERE line = ?1 AND stage = ?2",
            params![line, stage],
            |row| Ok((row.get::<_, f64>(0)?, row.get::<_, f64>(1)?)),
        )
        .optional()?;
    Ok(row.unwrap_or((0.85, 3.0)))
}

/// S5/G-07：首答结果回写难度带——EMA 半衰期 10 题；正确率 <80% 档位下调
/// 半档、>90% 上调半档，钳到 1..=5。返回（ema, difficulty）供测试与日志
fn record_difficulty_outcome(
    conn: &Connection,
    line: &str,
    stage: &str,
    correct: bool,
) -> Result<(f64, f64)> {
    let now = now()?;
    conn.execute(
        "INSERT INTO practice_difficulty_state (line, stage, ema_correct, samples, current_difficulty, updated_at) VALUES (?1, ?2, ?3, 1, ?4, ?5)
         ON CONFLICT(line, stage) DO NOTHING",
        params![line, stage, 0.85, 3.0, now],
    )?;
    conn.execute(
        "UPDATE practice_difficulty_state SET
            samples = samples + 1,
            ema_correct = (ema_correct * 9.0 + ?3) / 10.0,
            current_difficulty = MAX(1.0, MIN(5.0, current_difficulty
                + CASE WHEN (ema_correct * 9.0 + ?3) / 10.0 < 0.80 THEN -0.5
                       WHEN (ema_correct * 9.0 + ?3) / 10.0 > 0.90 THEN 0.5
                       ELSE 0.0 END)),
            updated_at = ?4
         WHERE line = ?1 AND stage = ?2",
        params![line, stage, if correct { 1.0 } else { 0.0 }, now],
    )?;
    let (ema, difficulty) = difficulty_band(conn, line, stage)?;
    Ok((ema, difficulty))
}

/// B-s10（S2）：读取某题的草稿（无草稿返回空串）
pub fn get_answer_draft(state: &PracticeState, question_id: i64) -> Result<String> {
    let store = state.store()?;
    Ok(store
        .conn
        .query_row(
            "SELECT text FROM practice_answer_drafts WHERE question_id = ?1",
            params![question_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or_default())
}

/// B-s10（S2）：保存草稿（800ms 防抖由前端负责；文本上限与作答一致 30000 字节）
pub fn set_answer_draft(state: &PracticeState, question_id: i64, text: &str) -> Result<()> {
    if text.len() > 30_000 {
        return Err(BackendError::new(
            "draft_too_long",
            "草稿不能超过 30000 字节",
        ));
    }
    let store = state.store()?;
    let question_exists: bool = store.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM practice_questions WHERE id = ?1)",
        params![question_id],
        |row| row.get(0),
    )?;
    if !question_exists {
        return Err(BackendError::new("not_found", "题目不存在"));
    }
    store.conn.execute(
        "INSERT INTO practice_answer_drafts (question_id, text, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(question_id) DO UPDATE SET text = excluded.text, updated_at = excluded.updated_at",
        params![question_id, text, now()?],
    )?;
    Ok(())
}

/// B-s10（S2）：清除草稿——提交、取消、放弃时调用（幂等，无草稿也 Ok）
pub fn clear_answer_draft(state: &PracticeState, question_id: i64) -> Result<()> {
    let store = state.store()?;
    store.conn.execute(
        "DELETE FROM practice_answer_drafts WHERE question_id = ?1",
        params![question_id],
    )?;
    Ok(())
}

pub fn clear_all(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM learning_mastery_observations", [])?;
    conn.execute("DELETE FROM learning_node_mastery", [])?;
    conn.execute("DELETE FROM practice_question_nodes", [])?;
    conn.execute("DELETE FROM practice_bank_minhash_bands", [])?;
    conn.execute("DELETE FROM practice_bank_difficulty_log", [])?;
    conn.execute("DELETE FROM practice_bank_item_nodes", [])?;
    conn.execute("DELETE FROM practice_bank_items", [])?;
    conn.execute("DELETE FROM practice_bank_sources", [])?;
    conn.execute("DELETE FROM practice_answers", [])?;
    conn.execute("DELETE FROM practice_mistakes", [])?;
    conn.execute("DELETE FROM practice_bookmarks", [])?;
    conn.execute("DELETE FROM practice_questions", [])?;
    conn.execute("DELETE FROM practice_generation_metrics", [])?;
    conn.execute("DELETE FROM practice_sets", [])?;
    conn.execute(
        "DELETE FROM learning_node_evidence WHERE kind IN ('practice', 'exam')",
        [],
    )?;
    Ok(())
}

fn sources(
    state: &PracticeState,
    id: &str,
) -> Result<(learning::Plan, Vec<Source>, HashSet<String>)> {
    let plan = learning::get(&state.learning, id)?;
    if plan.adopted_project_id.is_none() {
        return Err(BackendError::new(
            "plan_not_ready",
            "请先采用学习方案再生成练习",
        ));
    }
    let sources: Vec<Source> = serde_json::from_value(
        plan.artifacts
            .get("step0")
            .and_then(|step| step.get("snapshot"))
            .cloned()
            .ok_or_else(|| BackendError::new("invalid_persisted_plan", "方案缺少原始资料快照"))?,
    )?;
    let nodes = plan
        .result
        .as_ref()
        .ok_or_else(|| BackendError::new("plan_not_ready", "方案尚未形成知识图谱"))?
        .graph
        .nodes
        .iter()
        .map(|node| node.id.clone())
        .collect();
    Ok((plan, sources, nodes))
}

fn validate_citations(citations: &[Citation], sources: &[Source]) -> Result<()> {
    if citations.is_empty() && !sources.is_empty() {
        return Err(BackendError::new(
            "citation_missing",
            "使用资料命题时，题目必须包含资料原文引用",
        ));
    }
    for citation in citations {
        let source = sources
            .iter()
            .find(|source| source.id == citation.material_id)
            .ok_or_else(|| BackendError::new("citation_out_of_scope", "题目引用不在所选资料中"))?;
        if !(2..=1000).contains(&citation.quote.chars().count())
            || !source.text.contains(&citation.quote)
        {
            return Err(BackendError::new(
                "citation_mismatch",
                "题目引用必须是资料中连续存在的原文",
            ));
        }
    }
    Ok(())
}

fn generation_prompt(
    plan: &learning::Plan,
    sources: &[Source],
    input: &GenerateInput,
    node_ids: &HashSet<String>,
    variant: Option<&variants::VariantSource>,
    existing: &[String],
) -> Result<String> {
    let stage = input.stage_id.as_deref().and_then(|id| {
        plan.result
            .as_ref()
            .and_then(|result| result.stages.iter().find(|stage| stage.id == id))
    });
    let nodes = plan
        .result
        .as_ref()
        .map(|result| {
            result
                .graph
                .nodes
                .iter()
                .filter(|node| {
                    if input.node_id.is_some() {
                        node_ids.contains(&node.id)
                    } else {
                        stage
                            .map(|stage| stage.node_ids.contains(&node.id))
                            .unwrap_or_else(|| node_ids.contains(&node.id))
                    }
                })
                .map(|node| json!({"id": node.id, "title": node.title, "summary": node.summary, "difficulty": node.difficulty}))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    // 123#2：跨资料总预算——原先逐份截 12000 字全部拼入，8 份资料即
    // 96000 字符单请求（超模型窗口或质量退化且无提示）；对齐 knowledge
    // 域 10#23 口径：总量 64k、逐份扣减、预算耗尽的资料整体不进请求，
    // 截断经 truncated 字段引导模型不得据此推断未提供内容
    let mut truncated = false;
    let mut source_data = Vec::new();
    let mut remaining = MAX_TOTAL_SOURCE_CHARS;
    for source in sources {
        if remaining == 0 {
            truncated = true;
            break;
        }
        let per_source = MAX_SOURCE_CHARS.min(remaining);
        let count = source.text.chars().count();
        let take = per_source.min(count);
        truncated |= count > take;
        remaining = remaining.saturating_sub(take);
        source_data.push(json!({
            "materialId": source.id, "title": source.title,
            "text": source.text.chars().take(take).collect::<String>(),
            "truncated": count > take,
        }));
    }
    let subjective = input
        .kinds
        .as_deref()
        .unwrap_or_default()
        .iter()
        .all(|kind| ["short", "essay"].contains(&kind.as_str()));
    let prompt = format!(
        "生成 {} 道学习题，范围为 {:?}。题目类别：{}（请求了多种类别时，每种类别至少 1 道，除非题目总数少于类别数）。只返回 {{\"questions\":[{{\"kind\":\"choice|fill|short|essay\",\"prompt\":\"...\",\"options\":[\"...\"],\"answer\":正确选项下标或参考答案,\"hint\":\"...\",\"explanation\":\"...\",\"citations\":[{{\"materialId\":资料数字ID,\"quote\":\"资料连续原文\"}}],\"nodeIds\":[\"...\"],\"difficulty\":1到5,\"rubric\":[{{\"id\":\"评分项标识\",\"description\":\"评分要点\",\"points\":分值}}]}}]}}。choice 必须给 2 到 6 个不同选项，answer 是从 0 开始的下标；fill 的 answer 必须是准确、简洁、可用于文字核对的原文术语；short 与 essay 必须给参考答案和 2 到 6 项 rubric，points 总和为 1。其他题型的 rubric 为空数组。有资料时每题至少一条真实引用；没有资料时 citations 必须为空数组，依据节点信息出通用题，不得伪造原文。难度：{}。节点：{}。资料：{}",
        input.count.unwrap_or(5),
        input.kinds,
        if subjective { "subjective" } else { "objective" },
        input.difficulty.as_deref().unwrap_or("adaptive"),
        serde_json::to_string(&nodes)?,
        serde_json::to_string(&source_data)?,
    );
    let mut prompt = prompt;
    if input
        .kinds
        .as_deref()
        .unwrap_or_default()
        .iter()
        .any(|kind| kind == "essay")
    {
        let context = format!("{}\n{}", plan.goal, serde_json::to_string(&nodes)?);
        if let Some(instruction) =
            subjective::rubric_generation_instruction(input.subject_line.as_deref(), &context)?
        {
            prompt = format!("{prompt}\n{instruction}");
        }
    }
    // 98#2：跨集合负约束——去重原先只做集合内 trim 完全相等比对，同一
    // plan 反复生成的提示词几乎相同，模型高度复现历史题干；把已有题干
    // 注入「不得重复」约束（截前 80 字防提示词膨胀）
    let mut prompt = if existing.is_empty() {
        prompt
    } else {
        format!(
            "{prompt}\n以下题干已出过，禁止出相同或近似的题：{}",
            serde_json::to_string(existing)?
        )
    };
    // 98#2：批次随机标识——同 node/stage 反复生成的请求文本一致会放大
    // 复现，注入 CSPRNG 批次标识使每次请求文本唯一（random.rs 单一入口）
    let nonce = &super::random::token("")?[..8];
    prompt = format!("{prompt}\n生成批次标识：{nonce}");
    if truncated {
        prompt = format!("{prompt}\n资料总量超过本次生成预算，仅提供部分内容（truncated 标记）；不得据此推断未提供的内容，引用只能来自已提供的原文。");
    }
    if let Some(source) = variant {
        Ok(format!("{prompt}\n变式练习：保持原考点与原题型：{}，改变设问情境、数值或论证角度，不得只换几个词或复制原题。原题与错误原因：{}", source.kind, source.prompt_json()?))
    } else {
        Ok(prompt)
    }
}

/// v7 随机模式提示词：无方案无资料，按 9 领域与学段出通用题。响应 schema
/// 与 generation_prompt 完全一致（同一 QuestionDraft 解析器消费），citations
/// 与 nodeIds 必空
fn random_generation_prompt(
    conn: &Connection,
    input: &GenerateInput,
    existing: &[String],
) -> Result<String> {
    let subject = input.subject_line.as_deref().unwrap_or("general");
    let stage = input.subject_stage.as_deref().unwrap_or("senior");
    // S5/G-07：难度带——「自适应」在随机模式下按 EMA 档位出题（每题在
    // [d−1, d+1] 内随机并逐题标注难度），固定档仍按用户所选直出
    let difficulty_instruction = if input.difficulty.as_deref() == Some("adaptive") {
        if let (Some(line), Some(stage)) = (
            input.subject_line.as_deref(),
            input.subject_stage.as_deref(),
        ) {
            let (ema, band) = difficulty_band(conn, line, stage)?;
            let low = (band - 1.0).max(1.0);
            let high = (band + 1.0).min(5.0);
            format!(
                "按难度带出题：当前学习档位 {band:.1}（近期首答正确率 {ema:.2}），每题难度在 {low} 到 {high} 之间取整数，且必须逐题在 difficulty 字段标注难度值。目标首答正确率约 85%——略高于学习者当前水平。"
            )
        } else {
            "难度：整体中等（3 上下），逐题标注难度。".to_string()
        }
    } else {
        format!(
            "难度：{}",
            input.difficulty.as_deref().unwrap_or("adaptive")
        )
    };
    let kinds = input.kinds.clone().unwrap_or_else(|| {
        vec![
            "choice".into(),
            "fill".into(),
            "short".into(),
            "essay".into(),
        ]
    });
    let mut prompt = format!(
        "生成 {} 道{}学段「{}」学科随机练习题，题型：{}（请求了多种类别时，每种类别至少 1 道，除非题目总数少于类别数）。只返回 {{\"questions\":[{{\"kind\":\"choice|fill|short|essay\",\"prompt\":\"...\",\"options\":[\"...\"],\"answer\":正确选项下标或参考答案,\"hint\":\"...\",\"explanation\":\"...\",\"citations\":[],\"nodeIds\":[],\"difficulty\":1到5,\"rubric\":[{{\"id\":\"评分项标识\",\"description\":\"评分要点\",\"points\":分值}}]}}]}}。choice 必须给 2 到 6 个不同选项，answer 是从 0 开始的下标；fill 的 answer 必须是准确、简洁、可用于文字核对的术语；short 与 essay 必须给参考答案和 2 到 6 项 rubric，points 总和为 1。citations 与 nodeIds 必须为空数组：本次出题不依赖任何方案、资料或知识节点，不得伪造原文。难度：{}。",
        input.count.unwrap_or(5),
        stage,
        subject,
        serde_json::to_string(&kinds)?,
        difficulty_instruction,
    );
    if kinds.iter().any(|kind| kind == "essay") {
        if let Some(instruction) =
            subjective::rubric_generation_instruction(input.subject_line.as_deref(), "")?
        {
            prompt = format!("{prompt}\n{instruction}");
        }
    }
    let mut prompt = if existing.is_empty() {
        prompt
    } else {
        format!(
            "{prompt}\n以下题干已出过，禁止出相同或近似的题：{}",
            serde_json::to_string(existing)?
        )
    };
    let nonce = &super::random::token("")?[..8];
    prompt = format!("{prompt}\n生成批次标识：{nonce}");
    Ok(prompt)
}

fn launch<R: Runtime>(app: AppHandle<R>, state: &PracticeState, id: i64) -> Result<()> {
    let worker_app = app.clone();
    let worker_state = state.shared();
    let active = Arc::clone(&state.active);
    let result = super::security::thread_builder()
        .name(format!("practice-generate-{id}"))
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                generate_questions(&worker_app, &worker_state, id)
            }));
            match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    let _ = fail_generation(&worker_app, &worker_state, id, error);
                }
                Err(_) => {
                    let _ = fail_generation(
                        &worker_app,
                        &worker_state,
                        id,
                        BackendError::new("task_panicked", "练习生成任务异常终止"),
                    );
                }
            }
            let mut active = active
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            active.remove(&id);
        });
    if result.is_err() {
        let mut active = state
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        active.remove(&id);
        let error = BackendError::new("task_start_failed", "练习生成未能启动，可恢复任务");
        fail_generation(&app, state, id, error)?;
        return Err(BackendError::new(
            "task_start_failed",
            "无法启动练习生成任务",
        ));
    }
    Ok(())
}

pub fn generate<R: Runtime>(
    app: &AppHandle<R>,
    state: &PracticeState,
    input: GenerateInput,
) -> Result<PracticeSetDetail> {
    let count = input.count.unwrap_or(5);
    if !(1..=20).contains(&count) {
        return Err(BackendError::new(
            "invalid_question_count",
            "练习数量须为 1 到 20 题",
        ));
    }
    let mut kinds = input
        .kinds
        .clone()
        .unwrap_or_else(|| vec!["choice".into(), "fill".into()]);
    let unique = kinds.iter().collect::<HashSet<_>>();
    if kinds.is_empty()
        || unique.len() != kinds.len()
        || kinds
            .iter()
            .any(|kind| !["choice", "fill", "short", "essay"].contains(&kind.as_str()))
    {
        return Err(BackendError::new(
            "unsupported_question_kind",
            "支持的题型为单选、填空、简答与论述",
        ));
    }
    if input.mode.as_deref() == Some("exam") && input.variant_of.is_some() {
        return Err(BackendError::new(
            "variant_in_exam",
            "错题变式请使用针对练习，不作为模拟考试",
        ));
    }
    let mut stage_id = input.stage_id.clone();
    let mut feedback_mode = input
        .feedback_mode
        .clone()
        .unwrap_or_else(|| "immediate".into());
    if let Some(source_id) = input.variant_of {
        let source = variants::source(
            state,
            source_id,
            input.plan_id.as_deref().unwrap_or_default(),
        )?;
        // 123#6：同一错题的变式生成频次闸——生成任务在飞（generating）期间
        // 重复点击各自触发一次 8192 tokens 模型请求；活跃守卫按错题拒重，
        // 不限制完成后的再次巩固（对齐域内其他 active guard 口径）
        let generating: bool = state
            .store()?
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM practice_sets WHERE variant_of = ?1 AND status = 'generating')",
                params![source_id],
                |row| row.get(0),
            )
            .unwrap_or(false);
        if generating {
            return Err(BackendError::new(
                "variant_generation_active",
                "这道错题的变式正在生成，请等待完成后再试",
            ));
        }
        if input
            .kinds
            .as_ref()
            .is_some_and(|requested| requested.len() != 1 || requested[0] != source.kind)
        {
            return Err(BackendError::new(
                "invalid_variant_kind",
                "变式练习必须保持原题题型",
            ));
        }
        kinds = vec![source.kind.clone()];
        if stage_id.is_none() {
            stage_id = source.stage_id.clone();
        }
        if input.feedback_mode.is_none() {
            feedback_mode = source.feedback_mode.clone();
        }
    }
    if !["adaptive", "basic", "advanced", "comprehensive"]
        .contains(&input.difficulty.as_deref().unwrap_or("adaptive"))
    {
        return Err(BackendError::new("invalid_difficulty", "练习难度无效"));
    }
    if !["immediate", "deferred", "hints"].contains(&feedback_mode.as_str()) {
        return Err(BackendError::new("invalid_feedback_mode", "反馈方式无效"));
    }
    let mode = input.mode.as_deref().unwrap_or("targeted");
    if !["targeted", "exam", "random"].contains(&mode) {
        return Err(BackendError::new("invalid_practice_mode", "练习模式无效"));
    }
    // 随机模式约束：不依赖方案——禁用变式与知识节点定向；题型缺省为四类随机；
    // 领域与学段必须落在白名单内（B-s14：此前只查非空，取值原样进提示词与 stage_id）
    if mode == "random" {
        if input.variant_of.is_some() {
            return Err(BackendError::new(
                "variant_needs_plan",
                "错题变式依赖原题所在方案，随机模式不支持",
            ));
        }
        if input.node_id.is_some() {
            return Err(BackendError::new(
                "node_needs_plan",
                "知识节点定向依赖方案，随机模式不支持",
            ));
        }
        let subject_line = input.subject_line.as_deref().unwrap_or_default();
        if !RANDOM_SUBJECT_LINES.contains(&subject_line) {
            return Err(BackendError::new(
                "invalid_subject",
                "随机练习必须指定 9 大学习领域之一",
            ));
        }
        let subject_stage = input.subject_stage.as_deref().unwrap_or("senior");
        if !RANDOM_STAGES.contains(&subject_stage) {
            return Err(BackendError::new(
                "invalid_stage",
                "随机练习的学段只能是 junior（初中）或 senior（高中）",
            ));
        }
    }
    let time_limit = input.time_limit_minutes.unwrap_or(45);
    let pass_score = input.pass_score_percent.unwrap_or(80);
    if mode == "exam" {
        if feedback_mode != "deferred" {
            return Err(BackendError::new(
                "invalid_feedback_mode",
                "模拟考试必须在交卷后统一反馈",
            ));
        }
        if !(1..=240).contains(&time_limit) {
            return Err(BackendError::new(
                "invalid_exam_time_limit",
                "考试时长须为 1 到 240 分钟",
            ));
        }
        if !(1..=100).contains(&pass_score) {
            return Err(BackendError::new(
                "invalid_pass_score",
                "建议通过百分比须为 1 到 100",
            ));
        }
    } else if input.time_limit_minutes.is_some() || input.pass_score_percent.is_some() {
        return Err(BackendError::new(
            "invalid_exam_configuration",
            "考试时长与通过百分比只适用于模拟考试",
        ));
    }
    let exam_config = (mode == "exam").then_some((time_limit, pass_score));
    // 随机模式把领域/学段编进 stage_id（random:{line}:{stage}），供生成任务解析
    if mode == "random" {
        stage_id = Some(format!(
            "random:{}:{}",
            input.subject_line.as_deref().unwrap_or("general"),
            input.subject_stage.as_deref().unwrap_or("senior")
        ));
    }
    let plan = if mode == "random" {
        None
    } else {
        let plan_id = input
            .plan_id
            .as_deref()
            .ok_or_else(|| BackendError::new("invalid_practice_plan", "请先选择学习方案"))?;
        let (plan, _, _) = sources(state, plan_id)?;
        Some(plan)
    };
    if let (Some(plan), Some(stage_id)) = (&plan, &stage_id.clone()) {
        if !plan.result.as_ref().is_some_and(|result| {
            result
                .stages
                .iter()
                .any(|stage| &stage.id == stage_id && !stage.node_ids.is_empty())
        }) {
            return Err(BackendError::new(
                "invalid_practice_scope",
                "练习阶段不存在或没有知识节点",
            ));
        }
    }
    if let (Some(plan), Some(node_id)) = (&plan, input.node_id.as_deref()) {
        let valid = !node_id.trim().is_empty()
            && plan.result.as_ref().is_some_and(|result| {
                result.graph.nodes.iter().any(|node| node.id == node_id)
                    && stage_id.as_ref().is_none_or(|stage_id| {
                        result.stages.iter().any(|stage| {
                            &stage.id == stage_id && stage.node_ids.iter().any(|id| id == node_id)
                        })
                    })
            })
            && match input.variant_of {
                Some(source_id) => variants::source(
                    state,
                    source_id,
                    input.plan_id.as_deref().unwrap_or_default(),
                )?
                .node_ids
                .iter()
                .any(|id| id == node_id),
                None => true,
            };
        if !valid {
            return Err(BackendError::new(
                "invalid_practice_scope",
                "目标知识节点不存在、超出所选阶段或不符合变式范围",
            ));
        }
    }
    let provider_id = providers::routing::provider_for_task(&state.providers, "practice")?;
    let mut store = state.store()?;
    let timestamp = now()?;
    let tx = store
        .conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    // 130#8：变式活跃守卫在 IMMEDIATE 事务内复查——预检在事务外，当前同步
    // 命令主线程串行使窗口不可达，未来移后台时预检与写入之间也不再有窗口
    if let Some(source_id) = input.variant_of {
        let generating: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM practice_sets WHERE variant_of = ?1 AND status = 'generating')",
            params![source_id],
            |row| row.get(0),
        )?;
        if generating {
            return Err(BackendError::new(
                "variant_generation_active",
                "这道错题的变式正在生成，请等待完成后再试",
            ));
        }
    }
    // v7：随机题组 plan_id 为 NULL（无方案锚定），定向/考试仍锚定所选方案
    let plan_fk = if mode == "random" {
        None
    } else {
        Some(learning::plan_id(input.plan_id.as_deref().ok_or_else(
            || BackendError::new("invalid_practice_plan", "请先选择学习方案"),
        )?)?)
    };
    tx.execute(
        "INSERT INTO practice_sets (mode, status, plan_id, stage_id, provider_id, difficulty, feedback_mode, kinds_json, variant_of, exam_time_limit_minutes, pass_score_percent, total_questions, node_id, dungeon_run_id, created_at, updated_at) VALUES (?1, 'generating', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14)",
        params![mode, plan_fk, stage_id, provider_id, input.difficulty.as_deref().unwrap_or("adaptive"), feedback_mode, serde_json::to_string(&kinds)?, input.variant_of, exam_config.map(|config| config.0), exam_config.map(|config| config.1), count, input.node_id, input.dungeon_run_id, timestamp],
    )?;
    let id = tx.last_insert_rowid();
    let event = Store::event(
        &tx,
        "practice.generation_started",
        json!({"setId": id, "mode": mode, "variantOf": input.variant_of}),
    )?;
    // 145#2：登记收窄为锁内瞬时插入（agent send 同款）——原先
    // active.lock() 覆盖整个 IMMEDIATE 事务，BEGIN 在 busy_timeout 上
    // 等待长写事务期间锁不释放，cancel 与 stop 在同一把锁上排队，取消
    // 入口在最需要取消的窗口被堵死；commit 失败补偿移除登记
    {
        let mut active = state
            .active
            .lock()
            .map_err(|_| BackendError::new("store_unavailable", "练习任务状态不可用"))?;
        active.insert(id, Arc::new(AtomicBool::new(false)));
    }
    if let Err(error) = tx.commit() {
        let mut active = state
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        active.remove(&id);
        return Err(error.into());
    }
    emit(app, &event);
    launch(app.clone(), state, id)?;
    detail(state, id)
}

fn fail_generation<R: Runtime>(
    app: &AppHandle<R>,
    state: &PracticeState,
    id: i64,
    error: BackendError,
) -> Result<()> {
    let store = state.store()?;
    let tx = store.conn.unchecked_transaction()?;
    let status = if error.code == "cancelled" {
        "cancelled"
    } else {
        "failed"
    };
    let changed = tx.execute(
        "UPDATE practice_sets SET status = ?1, error_code = ?2, error_message = ?3, updated_at = ?4 WHERE id = ?5 AND status IN ('generating', 'cancelling')",
        params![status, error.code, error.message, now()?, id],
    )?;
    if changed == 0 {
        return Ok(());
    }
    let event = Store::event(
        &tx,
        if status == "cancelled" {
            "practice.generation_cancelled"
        } else {
            "practice.generation_failed"
        },
        json!({"setId": id, "error": error}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok(())
}

fn generate_questions<R: Runtime>(
    app: &AppHandle<R>,
    state: &PracticeState,
    id: i64,
) -> Result<()> {
    let store = state.store()?;
    let (plan_id, stage_id, provider_id, difficulty, feedback, kinds, count, attempt, mode, variant_of, node_id): (Option<i64>, Option<String>, String, String, String, String, u32, u32, String, Option<i64>, Option<String>) = store.conn.query_row(
        "SELECT plan_id, stage_id, provider_id, difficulty, feedback_mode, kinds_json, total_questions, attempt, mode, variant_of, node_id FROM practice_sets WHERE id = ?1",
        params![id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?, row.get(7)?, row.get(8)?, row.get(9)?, row.get(10)?)),
    )?;
    // 98#2：拉取已有题干（截前 80 字）作负约束与硬查重输入——定向/考试按
    // 方案口径，随机模式（v7 plan_id NULL）按全部随机集口径
    let historical: Vec<String> = {
        let sql = if plan_id.is_some() {
            "SELECT q.prompt FROM practice_questions q JOIN practice_sets s ON s.id = q.set_id WHERE s.plan_id = ?1 ORDER BY q.id DESC LIMIT 200"
        } else {
            "SELECT q.prompt FROM practice_questions q JOIN practice_sets s ON s.id = q.set_id WHERE s.mode = 'random' ORDER BY q.id DESC LIMIT 200"
        };
        let mut statement = store.conn.prepare(sql)?;
        let read_prompt = |row: &rusqlite::Row<'_>| row.get::<_, String>(0);
        let rows = if plan_id.is_some() {
            statement.query_map(params![plan_id.unwrap_or(0)], read_prompt)?
        } else {
            statement.query_map([], read_prompt)?
        }
        .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.iter()
            .map(|prompt| prompt.chars().take(80).collect())
            .collect()
    };
    // 101#7：写入事务内查重用数字 plan id（下方 plan_id 被改写为 plan-N 形态）
    let numeric_plan_id = plan_id;
    let plan_id = plan_id.map(|numeric| format!("plan-{numeric}"));
    let (plan, sources, nodes) = match &plan_id {
        Some(id) => {
            let (plan, sources, nodes) = sources(state, id)?;
            (Some(plan), sources, nodes)
        }
        // v7：随机模式无方案无资料，citations 必空
        None => (None, Vec::<Source>::new(), HashSet::<String>::new()),
    };
    // 随机模式把领域/学段编码在 stage_id（random:{line}:{stage}），此处还原
    let (subject_line, subject_stage) = if mode == "random" {
        let parts: Vec<&str> = stage_id.as_deref().unwrap_or("").split(':').collect();
        (
            parts.get(1).map(|part| part.to_string()),
            parts.get(2).map(|part| part.to_string()),
        )
    } else {
        (None, None)
    };
    let input = GenerateInput {
        plan_id: plan_id.clone(),
        stage_id,
        node_id,
        count: Some(count),
        difficulty: Some(difficulty),
        feedback_mode: Some(feedback),
        kinds: Some(serde_json::from_str(&kinds)?),
        mode: Some(mode),
        variant_of,
        time_limit_minutes: None,
        pass_score_percent: None,
        subject_line,
        subject_stage,
        dungeon_run_id: None,
    };
    let variant = variant_of
        .map(|source_id| {
            variants::source(
                state,
                source_id,
                input.plan_id.as_deref().unwrap_or_default(),
            )
        })
        .transpose()?;
    let nodes = if input.mode.as_deref() == Some("random") {
        HashSet::new()
    } else if let Some(source) = &variant {
        source.node_ids.iter().cloned().collect::<HashSet<_>>()
    } else if let Some(node_id) = input.node_id.as_deref() {
        HashSet::from([node_id.to_string()])
    } else if let Some(stage_id) = input.stage_id.as_deref() {
        plan.as_ref()
            .and_then(|plan| plan.result.as_ref())
            .and_then(|result| result.stages.iter().find(|stage| stage.id == stage_id))
            .ok_or_else(|| BackendError::new("invalid_persisted_plan", "练习引用的学习阶段不存在"))?
            .node_ids
            .iter()
            .cloned()
            .collect::<HashSet<_>>()
    } else {
        nodes
    };
    let variant_source_prefixes: HashSet<String> = match variant_of {
        Some(source) => {
            let prompts: Vec<String> = {
                let mut statement = store
                    .conn
                    .prepare("SELECT prompt FROM practice_questions WHERE set_id = ?1")?;
                let rows = statement.query_map(params![source], |row| row.get::<_, String>(0))?;
                rows.collect::<std::result::Result<Vec<_>, _>>()?
            };
            prompts
                .into_iter()
                .map(|prompt| prompt.trim().chars().take(80).collect::<String>())
                .collect()
        }
        None => HashSet::new(),
    };
    let mut seen: HashSet<String> = historical
        .into_iter()
        .filter(|prefix| !variant_source_prefixes.contains(prefix))
        .collect();
    let rubric_context = plan
        .as_ref()
        .map(|plan| {
            let selected = plan
                .result
                .as_ref()
                .map(|result| {
                    result
                        .graph
                        .nodes
                        .iter()
                        .filter(|node| nodes.contains(&node.id))
                        .map(|node| format!("{}：{}", node.title, node.summary))
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default();
            format!("{}\n{}", plan.goal, selected)
        })
        .unwrap_or_default();
    let request_id = format!("practice-{id}-{attempt}");
    let started_at = now()?;
    let tx = store.conn.unchecked_transaction()?;
    tx.execute(
        "INSERT OR IGNORE INTO practice_generation_metrics (set_id, started_at, created_at, updated_at) VALUES (?1, ?2, ?2, ?2)",
        params![id, started_at],
    )?;
    tx.commit()?;
    if state
        .active
        .lock()
        .map_err(|_| BackendError::new("store_unavailable", "练习任务状态不可用"))?
        .get(&id)
        .is_none_or(|flag| flag.load(Ordering::Acquire))
    {
        return Err(BackendError::new("cancelled", "练习生成已取消"));
    }
    let requested_kinds: Vec<String> = serde_json::from_str(&kinds)?;
    let first_missing: u32 = store.conn.query_row(
        "SELECT COALESCE(MAX(position) + 1, 0) FROM practice_questions WHERE set_id = ?1",
        params![id],
        |row| row.get(0),
    )?;
    let cached_output = if first_missing == 0 {
        providers::get_chat(&state.providers, &request_id)
            .ok()
            .filter(|result| result.status == "done")
            .map(|result| result.output)
    } else {
        None
    };
    let cached_batch = cached_output
        .as_deref()
        .and_then(|output| learning::pipeline::parse_model_json::<QuestionDrafts>(output).ok())
        .filter(|drafts| drafts.questions.len() == count as usize);
    for index in first_missing..count {
        let mut completed = false;
        let mut last_error: Option<BackendError> = None;
        for retry in 0..2 {
            if state
                .active
                .lock()
                .map_err(|_| BackendError::new("store_unavailable", "练习任务状态不可用"))?
                .get(&id)
                .is_none_or(|flag| flag.load(Ordering::Acquire))
            {
                return Err(BackendError::new("cancelled", "练习生成已取消"));
            }
            let kind = requested_kinds[index as usize % requested_kinds.len()].clone();
            let call_input = GenerateInput {
                count: Some(1),
                kinds: Some(vec![kind]),
                ..input.clone()
            };
            let call_request_id = if index == 0 && retry == 0 {
                request_id.clone()
            } else {
                format!("{request_id}-q{index}-r{retry}")
            };
            let result_output = if cached_batch.is_some() {
                cached_output.clone().unwrap_or_default()
            } else {
                let tx = store.conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE practice_sets SET request_id = ?1, updated_at = ?2 WHERE id = ?3 AND status IN ('generating', 'cancelling')",
                    params![call_request_id, now()?, id],
                )?;
                tx.execute(
                    "UPDATE practice_generation_metrics SET model_calls = model_calls + 1, retry_count = retry_count + ?1, updated_at = ?2 WHERE set_id = ?3",
                    params![i64::from(retry > 0), now()?, id],
                )?;
                tx.commit()?;
                let prompt_history: Vec<String> = {
                    let mut values = seen.iter().cloned().collect::<Vec<_>>();
                    values.sort();
                    values
                };
                let mut prompt = match &plan {
                    Some(plan) => generation_prompt(
                        plan,
                        &sources,
                        &call_input,
                        &nodes,
                        variant.as_ref(),
                        &prompt_history,
                    )?,
                    None => random_generation_prompt(&store.conn, &call_input, &prompt_history)?,
                };
                if let Some(error) = &last_error {
                    prompt = format!("{prompt}\n上一次输出未通过原生结构校验，请修正后重新输出一题完整 JSON。错误：{}", error.message);
                }
                let messages = vec![
                    ChatMessage {
                        role: "system".into(),
                        content: GENERATION_SYSTEM.into(),
                        ..Default::default()
                    },
                    ChatMessage {
                        role: "user".into(),
                        content: prompt,
                        ..Default::default()
                    },
                ];
                let result = match providers::routing::stream_chat(
                    app,
                    &state.providers,
                    &call_request_id,
                    "practice",
                    Some(&provider_id),
                    &messages,
                    4096,
                    None,
                    None,
                    false,
                ) {
                    Ok(result) => result,
                    Err(error) => {
                        last_error = Some(error);
                        continue;
                    }
                };
                if result.status != "done" {
                    last_error = Some(result.error.unwrap_or_else(|| {
                        BackendError::new("provider_error", "练习生成请求未完成")
                    }));
                    continue;
                }
                result.output
            };
            if state
                .active
                .lock()
                .map_err(|_| BackendError::new("store_unavailable", "练习任务状态不可用"))?
                .get(&id)
                .is_none_or(|flag| flag.load(Ordering::Acquire))
            {
                return Err(BackendError::new(
                    "cancelled",
                    "练习生成已取消，未写入模型结果",
                ));
            }
            let validated = (|| -> Result<_> {
                let drafts: QuestionDrafts = learning::pipeline::parse_model_json(&result_output)?;
                let expected = if cached_batch.is_some() {
                    count as usize
                } else {
                    1
                };
                if drafts.questions.len() != expected {
                    return Err(BackendError::new(
                        "invalid_model_output",
                        "模型返回的题目数量与请求不一致",
                    ));
                }
                let question = if cached_batch.is_some() {
                    &drafts.questions[index as usize]
                } else {
                    &drafts.questions[0]
                };
                let tx = store.conn.unchecked_transaction()?;
                let trimmed_prompt = question.prompt.trim();
                let duplicate_in_plan: bool = match numeric_plan_id {
                    Some(numeric) => tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM practice_questions q JOIN practice_sets s ON s.id = q.set_id WHERE s.plan_id = ?1 AND s.id != ?2 AND substr(q.prompt, 1, 160) = substr(?3, 1, 160))",
                        params![numeric, id, trimmed_prompt],
                        |row| row.get(0),
                    )?,
                    None => tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM practice_questions q JOIN practice_sets s ON s.id = q.set_id WHERE s.mode = 'random' AND s.id != ?1 AND substr(q.prompt, 1, 160) = substr(?2, 1, 160))",
                        params![id, trimmed_prompt],
                        |row| row.get(0),
                    )?,
                };
                if !call_input
                    .kinds
                    .as_deref()
                    .unwrap_or_default()
                    .contains(&question.kind)
                    || trimmed_prompt.is_empty()
                    || variant
                        .as_ref()
                        .is_some_and(|source| source.prompt.trim() == trimmed_prompt)
                    || question.prompt.len() > 6000
                    || question.hint.len() > 2000
                    || question.explanation.len() > 6000
                    || (call_input.mode.as_deref() != Some("random")
                        && question.node_ids.is_empty())
                    || (call_input.mode.as_deref() == Some("random")
                        && !question.node_ids.is_empty())
                    || !question.node_ids.iter().all(|node| nodes.contains(node))
                    || question
                        .difficulty
                        .is_some_and(|difficulty| !(1..=5).contains(&difficulty))
                {
                    return Err(BackendError::new(
                        "invalid_model_output",
                        "模型返回了无效或未请求的题型",
                    ));
                }
                let prompt_prefix = trimmed_prompt.chars().take(80).collect::<String>();
                if duplicate_in_plan || seen.contains(&prompt_prefix) {
                    return Err(BackendError::new(
                        "invalid_model_output",
                        "模型返回的题目与本方案已有题目重复，请重试生成",
                    ));
                }
                let rubric = subjective::specialized_rubric(
                    &question.kind,
                    call_input.subject_line.as_deref(),
                    &question.prompt,
                    &rubric_context,
                )
                .unwrap_or_else(|| question.rubric.clone());
                match question.kind.as_str() {
                    "choice" => {
                        let answer = question.answer.as_u64().ok_or_else(|| {
                            BackendError::new("invalid_model_output", "单选题答案必须是选项下标")
                        })? as usize;
                        if question.options.len() < 2
                            || question.options.len() > 6
                            || answer >= question.options.len()
                            || question
                                .options
                                .iter()
                                .any(|option| option.trim().is_empty())
                        {
                            return Err(BackendError::new(
                                "invalid_model_output",
                                "单选题选项或答案无效",
                            ));
                        }
                        let unique = question
                            .options
                            .iter()
                            .map(|option| option.trim())
                            .collect::<HashSet<_>>();
                        if unique.len() != question.options.len() {
                            return Err(BackendError::new(
                                "invalid_model_output",
                                "单选题选项不能重复",
                            ));
                        }
                    }
                    "fill" => {
                        if !question.options.is_empty()
                            || question.answer.as_str().is_none_or(|answer| {
                                answer.trim().is_empty() || answer.len() > 1000
                            })
                        {
                            return Err(BackendError::new(
                                "invalid_model_output",
                                "填空题答案无效",
                            ));
                        }
                    }
                    "short" | "essay" => {
                        if !question.options.is_empty()
                            || question.answer.as_str().is_none_or(|answer| {
                                answer.trim().is_empty() || answer.len() > 10_000
                            })
                            || question.hint.trim().is_empty()
                            || question.explanation.trim().is_empty()
                        {
                            return Err(BackendError::new(
                                "invalid_model_output",
                                "主观题参考答案、提示或解析无效",
                            ));
                        }
                        subjective::validate_rubric(&rubric)?;
                    }
                    _ => {
                        return Err(BackendError::new(
                            "unsupported_question_kind",
                            "模型返回了未支持的题型",
                        ));
                    }
                }
                validate_citations(&question.citations, &sources)?;
                tx.execute(
                    "INSERT INTO practice_questions (set_id, position, kind, prompt, options_json, answer_json, hint, explanation, citations_json, node_ids_json, difficulty, rubric_json, variant_of) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                    params![id, index as i64, question.kind, question.prompt, serde_json::to_string(&question.options)?, serde_json::to_string(&question.answer)?, question.hint, question.explanation, serde_json::to_string(&question.citations)?, serde_json::to_string(&question.node_ids)?, question.difficulty.unwrap_or(3), serde_json::to_string(&rubric)?, call_input.variant_of],
                )?;
                tx.execute(
                    "UPDATE practice_sets SET max_score = ?1, updated_at = ?2 WHERE id = ?3 AND status = 'generating'",
                    params![count, now()?, id],
                )?;
                tx.execute(
                    "UPDATE practice_generation_metrics SET first_question_at = COALESCE(first_question_at, ?1), first_pass_questions = first_pass_questions + ?2, updated_at = ?1 WHERE set_id = ?3",
                    params![now()?, i64::from(retry == 0), id],
                )?;
                let event = Store::event(
                    &tx,
                    "practice.question_ready",
                    json!({"setId": id, "position": index, "count": count}),
                )?;
                tx.commit()?;
                Ok((event, prompt_prefix))
            })();
            match validated {
                Ok((event, prompt_prefix)) => {
                    seen.insert(prompt_prefix);
                    emit(app, &event);
                    completed = true;
                    break;
                }
                Err(error) => last_error = Some(error),
            }
        }
        if !completed {
            return Err(last_error.unwrap_or_else(|| {
                BackendError::new("invalid_model_output", "模型输出未通过逐题校验")
            }));
        }
    }
    let actual_kinds: Vec<String> = {
        let mut statement = store
            .conn
            .prepare("SELECT DISTINCT kind FROM practice_questions WHERE set_id = ?1")?;
        let rows = statement.query_map(params![id], |row| row.get::<_, String>(0))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };
    let ordered_kinds: Vec<String> = requested_kinds
        .iter()
        .filter(|kind| actual_kinds.contains(kind))
        .cloned()
        .collect();
    let effective_kinds = if ordered_kinds.is_empty() {
        actual_kinds
    } else {
        ordered_kinds
    };
    let tx = store.conn.unchecked_transaction()?;
    let changed = tx.execute(
        "UPDATE practice_sets SET status = 'ready', max_score = ?1, kinds_json = ?2, error_code = NULL, error_message = NULL, updated_at = ?3, exam_started_at = NULL, exam_deadline = NULL WHERE id = ?4 AND status = 'generating'",
        params![count, serde_json::to_string(&effective_kinds)?, now()?, id],
    )?;
    if changed == 0 {
        return Err(BackendError::new(
            "cancelled",
            "练习生成已取消，未写入模型结果",
        ));
    }
    tx.execute(
        "UPDATE practice_generation_metrics SET ready_at = ?1, updated_at = ?1 WHERE set_id = ?2",
        params![now()?, id],
    )?;
    let event = Store::event(
        &tx,
        "practice.generation_completed",
        json!({"setId": id, "count": count}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok(())
}

fn set_row(conn: &Connection, id: i64) -> Result<PracticeSet> {
    let (mut set, kinds): (PracticeSet, String) = conn.query_row(
        "SELECT mode, status, plan_id, stage_id, provider_id, difficulty, feedback_mode, kinds_json, total_questions, score, max_score, attempt, request_id, error_code, error_message, created_at, updated_at, completed_at, variant_of, exam_time_limit_minutes, exam_started_at, exam_deadline, pass_score_percent, node_id FROM practice_sets WHERE id = ?1",
        params![id],
        |row| {
            // v7：随机题组 plan_id 为 NULL，视图层以空串表达
            let plan_fk: Option<i64> = row.get(2)?;
            let feedback_mode: String = row.get(6)?;
            let code: Option<String> = row.get(13)?;
            let message: Option<String> = row.get(14)?;
            let mode: String = row.get(0)?;
            let status: String = row.get(1)?;
            // 03#2：hints 模式遮蔽 set 级分数，完成后也不公布总分与正确率。
            // 123#1：考试承诺「交卷后统一反馈」——逐题提交会实时累计
            // practice_sets.score，进行中（completed 之前）原样返回即可被
            // 考生 diff 两次响应推断每题对错（98#1/101#4 同族旁路，修法
            // 一致：载荷在场即泄露面）；交卷（finalize 置 completed）后公布
            // REVIEW：deferred 非考试同族面——「全部完成后反馈」承诺进行期
            // 不公布判分（note/产品与技术决策.md「deferred 进行期…分数、
            // 对错与解析置空」），而逐题提交同样实时累计 practice_sets.score，
            // set 级累计分数经 history()/detail()（均经 set_row）返回即可被
            // diff 两次响应反推单题对错；集合完成（status='completed'）后
            // 统一公布。判据与逐题 reveal（mod.rs:1500 附近）同口径
            let visible = feedback_mode != "hints"
                && !((mode == "exam" || feedback_mode == "deferred") && status != "completed");
            Ok((PracticeSet {
                id,
                mode,
                status,
                plan_id: plan_fk
                    .map(|numeric| format!("plan-{numeric}"))
                    .unwrap_or_default(),
                stage_id: row.get(3)?,
                node_id: row.get(23)?,
                provider_id: row.get(4)?,
                difficulty: row.get(5)?,
                feedback_mode: feedback_mode.clone(),
                kinds: Vec::new(),
                variant_of: row.get(18)?,
                exam_time_limit_minutes: row.get::<_, Option<i64>>(19)?.map(|value| value as u32),
                exam_started_at: row.get(20)?,
                exam_deadline: row.get(21)?,
                pass_score_percent: row.get::<_, Option<i64>>(22)?.map(|value| value as u8),
                total_questions: row.get(8)?,
                answered_questions: 0,
                score: visible.then(|| row.get(9)).transpose()?,
                max_score: visible.then(|| row.get(10)).transpose()?,
                attempt: row.get(11)?,
                request_id: row.get(12)?,
                error: code.map(|code| BackendError::new(&code, message.as_deref().unwrap_or("练习生成失败"))),
                created_at: row.get(15)?,
                updated_at: row.get(16)?,
                completed_at: row.get(17)?,
            }, row.get(7)?))
        },
    ).optional()?.ok_or_else(|| BackendError::new("not_found", "练习集合不存在"))?;
    // 150#2：坏行降级（对齐 detail() 的 options/citations/node_ids
    // unwrap_or_default 口径）——外部改库/断电部分写入的单行损坏原先
    // 直穿上抛，list_practice_history 整命令失败、其余健康行一并不可见
    set.kinds = serde_json::from_str(&kinds).unwrap_or_default();
    set.answered_questions = conn.query_row(
        "SELECT COUNT(*) FROM practice_answers WHERE set_id = ?1 AND status = 'done'",
        params![id],
        |row| row.get(0),
    )?;
    Ok(set)
}

/// 47#1：考试计时从学生首次拉卷起算（原子置位，并发拉取只有一次生效）。
/// 旧版本在生成完成时写死 deadline，生成耗时与学生等待都吃掉考试时长。
pub fn start_exam_timer(state: &PracticeState, id: i64) -> Result<()> {
    let store = state.store()?;
    let set = set_row(&store.conn, id)?;
    if set.mode != "exam" || set.status != "ready" {
        return Ok(());
    }
    // 旧版本生成的 ready 试卷已带 deadline（生成完成时写入）——尊重既有计时
    if set.exam_started_at.is_some() || set.exam_deadline.is_some() {
        return Ok(());
    }
    let Some(minutes) = set.exam_time_limit_minutes else {
        return Ok(());
    };
    let started_at = now()?;
    let deadline = (OffsetDateTime::now_utc() + Duration::from_secs(u64::from(minutes) * 60))
        .format(&Rfc3339)?;
    let tx = store.conn.unchecked_transaction()?;
    let changed = tx.execute(
        "UPDATE practice_sets SET exam_started_at = ?1, exam_deadline = ?2, updated_at = ?3 WHERE id = ?4 AND mode = 'exam' AND status = 'ready' AND exam_started_at IS NULL AND exam_deadline IS NULL",
        params![started_at, deadline, now()?, id],
    )?;
    if changed == 0 {
        // 并发拉取已由对方起算——沿用其计时即可
        tx.commit()?;
        return Ok(());
    }
    // 起算时机即本次拉卷，详情响应本身携带 deadline——无需另发事件推送
    tx.commit()?;
    Ok(())
}

/// 13#24：到期未交卷的考试在读取时惰性收卷。仓库规约不允许后台
/// 定时器/无人值守进程，读取路径是确定性的收卷时机。
pub fn lazy_finalize_expired_exam<R: Runtime>(
    app: &AppHandle<R>,
    state: &PracticeState,
    id: i64,
) -> Result<()> {
    let conn = state.store()?.conn;
    let set = set_row(&conn, id)?;
    if exams::remaining(&set).is_ok_and(|(expired, _)| expired) {
        // 23#3：仍有未完成评分的作答（评分失败/重启置 interrupted）时跳过惰性
        // 收卷——此时 finalize 必报 grading_in_progress，若随读取上抛会让详情
        // 整体不可读，而恢复评分所需的 answer_id 只能从详情枚举，形成恢复
        // 死锁；报错留给显式交卷路径
        let pending: u32 = conn.query_row(
            "SELECT COUNT(*) FROM practice_answers WHERE set_id = ?1 AND status != 'done'",
            params![id],
            |row| row.get(0),
        )?;
        if pending == 0 {
            exams::finalize(app, state, id)?;
        }
    }
    Ok(())
}

pub fn detail(state: &PracticeState, id: i64) -> Result<PracticeSetDetail> {
    let store = state.store()?;
    let set = set_row(&store.conn, id)?;
    // 书签与提示一次性预取：detail 在每次提交与 practice.* 事件刷新时整段重跑，
    // 逐题 EXISTS / 逐答案查提示的 N+1 会随题量放大为可感卡顿（07#10）
    let mut statement = store
        .conn
        .prepare("SELECT question_id FROM practice_bookmarks WHERE question_id IN (SELECT id FROM practice_questions WHERE set_id = ?1)")?;
    let bookmarks: std::collections::BTreeSet<i64> = statement
        .query_map(params![id], |row| row.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    drop(statement);
    let mut statement = store.conn.prepare("SELECT id, position, kind, prompt, options_json, hint, difficulty, citations_json, node_ids_json, variant_of, rubric_json FROM practice_questions WHERE set_id = ?1 ORDER BY position")?;
    let mut hints = HashMap::new();
    let questions = statement
        .query_map(params![id], |row| {
            let question_id: i64 = row.get(0)?;
            let options: String = row.get(4)?;
            let hint: String = row.get(5)?;
            let citations: String = row.get(7)?;
            let nodes: String = row.get(8)?;
            let rubric: String = row.get(10)?;
            Ok(PracticeQuestion {
                id: question_id,
                position: row.get::<_, i64>(1)? as u32,
                kind: row.get(2)?,
                prompt: row.get(3)?,
                options: serde_json::from_str(&options).unwrap_or_default(),
                bookmarked: bookmarks.contains(&question_id),
                hint: hint.clone(),
                difficulty: row.get::<_, i64>(6)?.clamp(0, u8::MAX as i64) as u8,
                citations: serde_json::from_str(&citations).unwrap_or_default(),
                node_ids: serde_json::from_str(&nodes).unwrap_or_default(),
                rubric: serde_json::from_str(&rubric).unwrap_or_default(),
                variant_of: row.get(9)?,
            })
            .map(|question| {
                hints.insert(question_id, hint);
                question
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut answers = if set.status == "completed" || set.feedback_mode == "immediate" {
        let mut statement = store.conn.prepare("SELECT id, question_id, response_json, grader_request_id, score, max_score, correct, feedback_json FROM practice_answers WHERE set_id = ?1 AND status = 'done' ORDER BY id")?;
        let rows = statement.query_map(params![id], |row| {
            let feedback: String = row.get(7)?;
            let response: String = row.get(2)?;
            let reveal = set.feedback_mode != "hints";
            Ok(AnswerView {
                id: row.get(0)?,
                question_id: row.get(1)?,
                score: reveal.then(|| row.get(4)).transpose()?,
                max_score: reveal.then(|| row.get(5)).transpose()?,
                correct: reveal.then(|| row.get(6)).transpose()?,
                feedback: if set.feedback_mode == "hints" {
                    let question_id: i64 = row.get(1)?;
                    json!({"hint": hints.get(&question_id).cloned().unwrap_or_default()})
                } else {
                    serde_json::from_str(&feedback).unwrap_or(Value::Null)
                },
                status: "done".into(),
                error: None,
                request_id: row.get(3)?,
                response: serde_json::from_str(&response).unwrap_or(Value::Null),
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    } else {
        // 148#2：deferred 进行中返回考生本人的作答原文（不含分数/对错/
        // 解析——遮蔽是设计意图，本人原文消失不是）；原先返回空集，提交
        // 客观题后回看显示空的禁用输入框，无法确认已保存（主观题经
        // pending_answers 一直有本人原文，两口径原先不一致）
        let mut statement = store.conn.prepare("SELECT id, question_id, response_json, grader_request_id FROM practice_answers WHERE set_id = ?1 AND status = 'done' ORDER BY id")?;
        let rows = statement.query_map(params![id], |row| {
            let response: String = row.get(2)?;
            let question_id: i64 = row.get(1)?;
            Ok(AnswerView {
                id: row.get(0)?,
                question_id,
                score: None,
                max_score: None,
                correct: None,
                // P-005/P-006：遮蔽期内载荷形状保持对象（与 submit 响应的
                // {"status":"submitted"} 同口径）——原先反馈为 null，前端按
                // 非空对象读取其属性时抛 TypeError，整页落进错误页；
                // hints 模式进行中同样回显提示（原先只在整组完成后可见）
                feedback: if set.feedback_mode == "hints" {
                    json!({"hint": hints.get(&question_id).cloned().unwrap_or_default()})
                } else {
                    json!({"status": "submitted"})
                },
                status: "done".into(),
                error: None,
                request_id: row.get(3)?,
                response: serde_json::from_str(&response).unwrap_or(Value::Null),
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };
    answers.extend(subjective::pending_answers(&store.conn, id)?);
    answers.sort_by_key(|answer| answer.question_id);
    let mut statement = store
        .conn
        .prepare("SELECT question_id FROM practice_answers WHERE set_id = ?1 ORDER BY id")?;
    let answered_question_ids = statement
        .query_map(params![id], |row| row.get(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let (exam_expired, exam_remaining_seconds) = exams::remaining(&set)?;
    let metrics = store.conn.query_row(
        "SELECT set_id, started_at, first_question_at, ready_at, first_pass_questions, retry_count, model_calls FROM practice_generation_metrics WHERE set_id = ?1",
        params![id],
        |row| Ok(PracticeGenerationMetrics {
            set_id: row.get(0)?,
            started_at: row.get(1)?,
            first_question_at: row.get(2)?,
            ready_at: row.get(3)?,
            first_pass_questions: row.get::<_, i64>(4)?.max(0) as u32,
            retry_count: row.get::<_, i64>(5)?.max(0) as u32,
            model_calls: row.get::<_, i64>(6)?.max(0) as u32,
        }),
    ).optional()?;
    Ok(PracticeSetDetail {
        set,
        metrics,
        questions,
        answers,
        answered_question_ids,
        exam_expired,
        exam_remaining_seconds,
    })
}

/// P-010：评分请求标识 → 作答 id（practice-grade-{answer_id}-{attempt}）。
/// 前缀由供应商域定义（providers::GRADED_REQUEST_PREFIX），练习域引用
/// 同一常量，两处不会漂移。
fn graded_answer_id(request_id: &str) -> Option<i64> {
    let rest = request_id.strip_prefix(providers::GRADED_REQUEST_PREFIX)?;
    rest.split_once('-')?.0.parse().ok()
}

/// P-010：主观评分的模型原始终回文本含逐项得分与总体反馈——反馈公开前
/// 经 IPC 回传即等于提前泄题（deferred 练习与模拟考试的遮蔽口径见
/// set_row/detail 的 reveal 判定）。按评分请求标识定位作答，按同一口径
/// 判定反馈是否已公开；未公开时清空输出与推理文本。
///
/// 开库只发生在「模型请求已完成」时：作答行在模型请求完成之前不可能是
/// done（主观评分写回发生在 stream_chat 返回 done 之后，
/// practice/subjective.rs），进行中的评分请求必然尚未公开反馈。前端在
/// 评分期间按 150ms 节流轮询 get_provider_chat（P-068 起该命令是
/// #[tauri::command(async)]，命令体在阻塞线程执行，不占主线程），本函数
/// 只在模型请求完成时开库；每次开库都要重跑建表检查与 schema 指纹——
/// 热路径不再为此开库。
pub(crate) fn mask_grading_output(
    state: &PracticeState,
    request: &mut providers::ProviderRequest,
) -> Result<()> {
    let Some(answer_id) = graded_answer_id(&request.request_id) else {
        return Ok(());
    };
    // 进行中的评分请求：作答尚未判分（写回在模型请求完成之后），反馈
    // 必然未公开——直接遮蔽，不开库
    if request.status != "done" {
        request.output.clear();
        request.reasoning.clear();
        return Ok(());
    }
    let store = state.store()?;
    let row: Option<(String, String, String)> = store
        .conn
        .query_row(
            "SELECT a.status, s.status, s.feedback_mode FROM practice_answers a JOIN practice_sets s ON s.id = a.set_id WHERE a.id = ?1",
            params![answer_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((answer_status, set_status, feedback_mode)) = row else {
        // 作答行已不存在（集合被删、行被清理）：没有可公开的反馈载体，
        // 按未公开遮蔽（宁可少给，不可泄露）
        request.output.clear();
        request.reasoning.clear();
        return Ok(());
    };
    // 反馈公开口径与 detail() 同源：hints 模式永不公开；集合完成
    // （completed）或 immediate 模式公开；作答本身须已判分
    let public = answer_status == "done"
        && feedback_mode != "hints"
        && (set_status == "completed" || feedback_mode == "immediate");
    if !public {
        request.output.clear();
        request.reasoning.clear();
    }
    Ok(())
}

fn normalize(answer: &str) -> String {
    answer
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        // 13#23：中文 IME 常见全角字母/数字/标点归一为半角等价形态，
        // 语义等价作答（ＡＢＣ/１２３/，）不再被判错
        .chars()
        .map(|character| match character {
            '！'..='～' => char::from_u32(character as u32 - 0xFEE0).unwrap_or(character),
            '　' => ' ',
            other => other,
        })
        .collect::<String>()
        .to_lowercase()
}

/// 150#8：deferred 集合完成时的统一补写——进行期不写掌握度证据、
/// 不标变式掌握（两者都是答对/答错信号），集合完成（统一反馈公开）后
/// 按集合内全部已答行补写。与考试 exams::finalize 的补写口径一致。
/// 返回需要发出的变式掌握事件。
pub(crate) fn finalize_deferred_set(
    tx: &rusqlite::Transaction<'_>,
    set: &PracticeSet,
    timestamp: &str,
) -> Result<Vec<BackendEvent>> {
    let mut events = Vec::new();
    // v7：随机题组（plan_id 空）无方案锚定，跳过方案侧掌握度证据；
    // 变式掌握标记录不受影响。plan_id 列为整型外键，保持数字绑定
    let plan_id: Option<i64> = if set.plan_id.is_empty() {
        None
    } else {
        Some(learning::plan_id(&set.plan_id)?)
    };
    let mut statement = tx.prepare(
        "SELECT a.id, a.question_id, a.score, a.correct, a.grader_request_id, q.node_ids_json FROM practice_answers a JOIN practice_questions q ON q.id = a.question_id WHERE a.set_id = ?1 AND a.status = 'done'",
    )?;
    let answers = statement
        .query_map(params![set.id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, f64>(2)?,
                row.get::<_, bool>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, String>(5)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    for (answer_id, question_id, score, correct, grader_request_id, nodes) in answers {
        if !correct {
            if let Some(event) =
                crate::backend::review::create_from_mistake(tx, question_id, timestamp)?
            {
                events.push(event);
            }
        }
        mastery::record_answer(tx, question_id, answer_id)?;
        let nodes: Vec<String> = serde_json::from_str(&nodes).unwrap_or_default();
        if plan_id.is_none() {
            continue;
        }
        let plan_id = plan_id.unwrap();
        for node in nodes {
            tx.execute(
                "INSERT INTO learning_node_evidence (plan_id, node_id, kind, score, max_score, details_json, created_at, evidence_key) VALUES (?1, ?2, 'practice', ?3, 1, ?4, ?5, ?6) ON CONFLICT(plan_id, node_id, evidence_key) DO UPDATE SET score = excluded.score, max_score = excluded.max_score, details_json = excluded.details_json, created_at = excluded.created_at",
                params![plan_id, node, score, serde_json::to_string(&json!({"setId": set.id, "questionId": question_id, "answerId": answer_id}))?, timestamp, format!("practice-answer-{answer_id}")],
            )?;
        }
        // 变式答对才标掌握——非变式题 mark_mastered 直接返回 None
        if correct {
            if let Some(source_question_id) = variants::mark_mastered(tx, question_id, true)? {
                events.push(Store::event(
                    tx,
                    "practice.mistake_mastered_by_variant",
                    json!({"setId": set.id, "sourceQuestionId": source_question_id, "variantQuestionId": question_id, "answerId": answer_id, "requestId": grader_request_id}),
                )?);
                // 激励层：错题经变式巩固（消灭错题）发能量
                events.extend(crate::backend::game::grant_relaxed(
                    tx,
                    "vitality",
                    crate::backend::game::config::GRANT_MISTAKE_MASTERED_VITALITY,
                    "mistake_mastered",
                    &format!("mistake-mastered-{}-{question_id}", set.id),
                )?);
            }
        }
    }
    Ok(events)
}

pub fn submit<R: Runtime>(
    app: &AppHandle<R>,
    state: &PracticeState,
    set_id: i64,
    question_id: i64,
    answer: Value,
) -> Result<AnswerResult> {
    let mut store = state.store()?;
    let tx = store
        .conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let set = set_row(&tx, set_id)?;
    if set.status != "ready" {
        return Err(BackendError::new(
            "set_not_ready",
            "练习尚未生成完成或已提交",
        ));
    }
    ensure_set_answerable(&tx, set_id)?;
    exams::ensure_accepting(&set)?;
    // 题组完成的奖励事件（可能先于下方 events 列表建立而出现）暂存于此
    let mut set_complete_rewards: Option<Vec<crate::backend::store::BackendEvent>> = None;
    let (kind, expected, explanation, nodes, options): (String, String, String, String, String) = tx.query_row(
        "SELECT kind, answer_json, explanation, node_ids_json, options_json FROM practice_questions WHERE id = ?1 AND set_id = ?2",
        params![question_id, set_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
    ).optional()?.ok_or_else(|| BackendError::new("not_found", "题目不存在"))?;
    let already: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM practice_answers WHERE question_id = ?1 AND status = 'done')",
        params![question_id],
        |row| row.get(0),
    )?;
    if already {
        return Err(BackendError::new(
            "answer_already_graded",
            "这道题已判分，不能重复提交",
        ));
    }
    if ["short", "essay"].contains(&kind.as_str()) {
        drop(tx);
        return subjective::submit(app, state, set_id, question_id, answer);
    }
    let expected: Value = serde_json::from_str(&expected)?;
    let correct = match kind.as_str() {
        "choice" => {
            let selected = answer
                .as_u64()
                .ok_or_else(|| BackendError::new("invalid_answer", "单选题答案必须是选项下标"))?;
            let options: Vec<String> = serde_json::from_str(&options)?;
            if selected >= options.len() as u64 {
                return Err(BackendError::new("invalid_answer", "所选选项不存在"));
            }
            Some(selected) == expected.as_u64()
        }
        "fill" => {
            let actual = answer
                .as_str()
                .filter(|answer| !answer.trim().is_empty())
                .ok_or_else(|| BackendError::new("invalid_answer", "填空题答案不能为空"))?;
            // 25#9：对齐主观题的 30,000 字节上限——生成侧填空限 1,000 字，
            // 用户作答原无上限，超大载荷会经 normalize 全量直写 response_json
            if actual.len() > 30_000 {
                return Err(BackendError::new(
                    "invalid_answer",
                    "填空题答案不能超过 30000 字节",
                ));
            }
            normalize(actual) == normalize(expected.as_str().unwrap_or_default())
        }
        _ => {
            return Err(BackendError::new(
                "unsupported_question_kind",
                "不支持的练习题型",
            ))
        }
    };
    let timestamp = now()?;
    // S5/G-07：随机模式首答回写难度带（objective 看对错）
    if set.mode == "random" {
        if let Some(stage) = set
            .stage_id
            .as_deref()
            .and_then(|s| s.strip_prefix("random:"))
        {
            let (line, stage) = match stage.split_once(':') {
                Some((line, stage)) => (line, stage),
                None => ("", "senior"),
            };
            if !line.is_empty() {
                record_difficulty_outcome(&tx, line, stage, correct)?;
            }
        }
    }
    tx.execute(
        "INSERT INTO practice_answers (question_id, set_id, response_json, score, max_score, correct, feedback_json, status, created_at) VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, 'done', ?7)",
        params![question_id, set_id, serde_json::to_string(&answer)?, if correct { 1.0 } else { 0.0 }, correct, serde_json::to_string(&json!({"answer": expected, "explanation": explanation}))?, timestamp],
    )?;
    let answer_id = tx.last_insert_rowid();
    // B-11：hints 模式承诺「只给提示不显示答案」——错题本行本身即答错
    // 信号、reason 更是完整解析，写错题本会把答案经同屏标签页泄露出去；
    // hints 模式的作答不进错题本（反馈面与遮蔽口径一致）
    if !correct && set.feedback_mode != "hints" {
        tx.execute(
            "INSERT INTO practice_mistakes (question_id, reason, last_wrong_at) VALUES (?1, ?2, ?3) ON CONFLICT(question_id) DO UPDATE SET wrong_count = wrong_count + 1, last_wrong_at = excluded.last_wrong_at, mastered = 0, mastered_question_id = NULL",
            params![question_id, explanation, timestamp],
        )?;
    }
    let review_event = if !correct && set.feedback_mode == "immediate" {
        crate::backend::review::create_from_mistake(&tx, question_id, &timestamp)?
    } else {
        None
    };
    // 31#12：hints 遮蔽旁路——evidence 照写真实得分会让知识图谱页
    //「N 项测评记录 · 0/1」反推对错；与错题本同口径跳过。
    // 101#4：考试承诺「交卷后统一反馈」，逐题提交即写 evidence 会经
    // 知识图谱掌握度在交卷前泄露对错（考试强制 deferred，hints 跳过
    // 不覆盖此面）——进行中的考试统一延迟到交卷（exams::finalize）补写
    // 150#8：deferred 非考试集合同口径——「全部完成后反馈」承诺进行期
    // 分数、对错与解析置空，掌握度证据同样不得逐题落库（否则知识图谱
    // 「N 项测评记录 · 0/1」实时反推对错）；统一延迟到集合完成补写
    if set.feedback_mode == "immediate" && !set.plan_id.is_empty() {
        let nodes: Vec<String> = serde_json::from_str(&nodes)?;
        for node in nodes {
            tx.execute(
                "INSERT INTO learning_node_evidence (plan_id, node_id, kind, score, max_score, details_json, created_at, evidence_key) VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?7) ON CONFLICT(plan_id, node_id, evidence_key) DO UPDATE SET score = excluded.score, max_score = excluded.max_score, details_json = excluded.details_json, created_at = excluded.created_at",
                params![learning::plan_id(&set.plan_id)?, node, "practice", if correct { 1.0 } else { 0.0 }, serde_json::to_string(&json!({"setId": set_id, "questionId": question_id, "answerId": answer_id}))?, timestamp, format!("practice-answer-{answer_id}")],
            )?;
        }
    }
    if set.feedback_mode == "immediate" {
        mastery::record_answer(&tx, question_id, answer_id)?;
    }
    let answered: u32 = tx.query_row(
        "SELECT COUNT(*) FROM practice_answers WHERE set_id = ?1 AND status = 'done'",
        params![set_id],
        |row| row.get(0),
    )?;
    let completed = answered == set.total_questions && set.mode != "exam";
    if completed {
        tx.execute("UPDATE practice_sets SET status = 'completed', score = (SELECT COALESCE(SUM(score), 0) FROM practice_answers WHERE set_id = practice_sets.id AND status = 'done'), completed_at = ?1, updated_at = ?1 WHERE id = ?2", params![timestamp, set_id])?;
    } else {
        tx.execute("UPDATE practice_sets SET score = (SELECT COALESCE(SUM(score), 0) FROM practice_answers WHERE set_id = practice_sets.id AND status = 'done'), updated_at = ?1 WHERE id = ?2", params![timestamp, set_id])?;
    }
    let reveal = set.feedback_mode == "immediate" || (set.feedback_mode != "hints" && completed);
    // 激励层：非考试的题组完成发能量（考试走 exam_completed 口径）；
    // (source_type, ref_id) 幂等，deferred/immediate 双路径只发一次
    if completed && set.mode != "exam" {
        // D-14 顺序说明：奖励事件在下方 events 列表建立后并入（本处先暂存）。
        // ②（S4）：当日刷题能量递减——满 200 减半、满 400 停止；G-01：客观题
        // 加成按出战宠物携带与装备聚合
        // ② 当日口径与 §7.5 一致：本地零点的 UTC 时点
        let local = crate::backend::store::now_local();
        let today_threshold = local
            .replace_time(time::Time::MIDNIGHT)
            .to_offset(time::UtcOffset::UTC)
            .format(&time::format_description::well_known::Rfc3339)
            .map_err(|_| BackendError::new("internal_error", "时间格式化失败"))?;
        let already_today: i64 = tx.query_row(
            "SELECT COALESCE(SUM(amount), 0) FROM game_currency_ledger WHERE source_type IN ('practice_set_completed', 'exam_completed') AND amount > 0 AND created_at >= ?1",
            params![today_threshold],
            |row| row.get(0),
        )?;
        let bonus = crate::backend::game::active_carry_effects(&tx)?.objective_vitality_bonus_pct;
        let base = crate::backend::game::config::GRANT_PRACTICE_SET_VITALITY * (100 + bonus) / 100;
        let scaled = if already_today >= 400 {
            0
        } else if already_today >= 200 {
            base / 2
        } else {
            base
        };
        if scaled > 0 {
            set_complete_rewards = Some(crate::backend::game::grant_relaxed(
                &tx,
                "vitality",
                scaled,
                "practice_set_completed",
                &format!("practice-set-{set_id}"),
            )?);
        }
    }
    let kind = if completed {
        "practice.set_completed"
    } else if reveal {
        "practice.answer_graded"
    } else {
        "practice.answer_submitted"
    };
    let mut events = vec![Store::event(
        &tx,
        kind,
        // 129#6：载荷键集与主观题路径（subjective.rs submit）对齐——原先
        // 缺 requestId，按该键分支的事件消费者在客观题路径拿到 undefined
        //（客观题即时判分无模型请求，恒为 null）
        json!({"setId": set_id, "questionId": question_id, "answerId": answer_id, "answered": answered, "correct": reveal.then_some(correct), "requestId": null}),
    )?];
    if let Some(event) = review_event {
        events.push(event);
    }
    // G-10（S2）：题组完成的奖励事件并入同一批，commit 后统一 emit
    if let Some(mut rewards) = set_complete_rewards.take() {
        events.append(&mut rewards);
    }
    // 150#8：deferred 集合的变式掌握事件同样延迟到统一反馈公开时——
    // 变式答对即标「已巩固」与「变式 #N 通过」是答对信号，进行期不得出现。
    // 考试路径保持原状（考试强制 deferred，其变式掌握沿用既有即时口径，
    // 不在本次改动范围）
    if set.feedback_mode == "immediate" || set.mode == "exam" {
        if let Some(source_question_id) = variants::mark_mastered(&tx, question_id, correct)? {
            events.push(Store::event(
                &tx,
                "practice.mistake_mastered_by_variant",
                json!({"setId": set_id, "sourceQuestionId": source_question_id, "variantQuestionId": question_id, "answerId": answer_id}),
            )?);
            // 激励层：错题经变式巩固（消灭错题）发能量
            events.extend(crate::backend::game::grant_relaxed(
                &tx,
                "vitality",
                crate::backend::game::config::GRANT_MISTAKE_MASTERED_VITALITY,
                "mistake_mastered",
                &format!("mistake-mastered-{set_id}-{question_id}"),
            )?);
        }
    } else if completed && set.feedback_mode == "deferred" {
        // 集合完成（统一反馈公开）时补写掌握度证据与变式掌握事件
        events.extend(finalize_deferred_set(&tx, &set, &timestamp)?);
    }
    tx.commit()?;
    // B-s10（S2）：提交成功即清草稿（草稿与作答分离存储，清理幂等）
    clear_answer_draft(state, question_id)?;
    for event in events {
        emit(app, &event);
    }
    let result_set = set_row(&store.conn, set_id)?;
    let hint: String = store.conn.query_row(
        "SELECT hint FROM practice_questions WHERE id = ?1",
        params![question_id],
        |row| row.get(0),
    )?;
    Ok(AnswerResult {
        answer: AnswerView {
            id: answer_id,
            question_id,
            score: reveal.then_some(if correct { 1.0 } else { 0.0 }),
            max_score: reveal.then_some(1.0),
            correct: reveal.then_some(correct),
            feedback: if set.feedback_mode == "hints" {
                json!({"hint": hint})
            } else if reveal {
                json!({"answer": expected, "explanation": explanation})
            } else {
                json!({"status": "submitted"})
            },
            status: "done".into(),
            error: None,
            request_id: None,
            response: answer,
        },
        set: result_set,
    })
}

/// D-14（S1）：秘境题组只接受「所属运行正在进行且本题组是当前层」时的作答；
/// 普通练习与用户随机练习（无归属）不受限。这封住两条越线路径：
/// 练习页绕过秘境页直接作答秘境题组、对已结束运行的旧题组继续刷题
pub(crate) fn ensure_set_answerable(conn: &Connection, set_id: i64) -> Result<()> {
    let dungeon_run_id: Option<i64> = conn.query_row(
        "SELECT dungeon_run_id FROM practice_sets WHERE id = ?1",
        params![set_id],
        |row| row.get(0),
    )?;
    let Some(run_id) = dungeon_run_id else {
        return Ok(());
    };
    let (status, layer_set_id): (String, Option<i64>) = conn.query_row(
        "SELECT status, layer_set_id FROM game_dungeon_runs WHERE id = ?1",
        params![run_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if status == "active" && layer_set_id == Some(set_id) {
        return Ok(());
    }
    Err(BackendError::new(
        "dungeon_set_closed",
        "这道题属于已结束的秘境层，不能再作答",
    ))
}

pub fn history(state: &PracticeState) -> Result<Vec<PracticeSet>> {
    let store = state.store()?;
    // D-14（S1）：秘境代出题的题组（dungeon_run_id 非空）不出现在练习页
    // 历史——秘境层的入口只有秘境页，练习页的「恢复作答」不该触达它们
    let mut statement = store.conn.prepare(
        "SELECT id FROM practice_sets WHERE dungeon_run_id IS NULL ORDER BY id DESC LIMIT 50",
    )?;
    let ids = statement
        .query_map([], |row| row.get::<_, i64>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ids.into_iter().map(|id| set_row(&store.conn, id)).collect()
}

/// 101#5：到期未交且不再打开卷面详情的考试，惰性收卷原先只挂在
/// get_practice_set——错题本/导出长期缺该卷错题；读取错题面前对全部
/// 到期考试批量收卷（13#24 同语义，仍评分中的集合按 23#3 跳过）
pub fn finalize_expired_exams<R: Runtime>(app: &AppHandle<R>, state: &PracticeState) -> Result<()> {
    let conn = state.store()?.conn;
    let expired: Vec<i64> = {
        let mut statement =
            conn.prepare("SELECT id FROM practice_sets WHERE mode = 'exam' AND status = 'ready' AND exam_deadline IS NOT NULL")?;
        let rows = statement
            .query_map([], |row| row.get::<_, i64>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows
    };
    for id in expired {
        if let Err(error) = lazy_finalize_expired_exam(app, state, id) {
            eprintln!("expired exam {id} finalize failed: {}", error.code);
        }
    }
    Ok(())
}

pub fn mistakes<R: Runtime>(app: &AppHandle<R>, state: &PracticeState) -> Result<Vec<Mistake>> {
    // 101#5：先批量收卷到期考试，未交卷过滤才不会长期遮蔽该卷错题
    finalize_expired_exams(app, state)?;
    let store = state.store()?;
    // 80#3：上限 500——原先无界返回，每答错一行永不清理，长用的库错题本
    // 渲染节点数无上限（对照 Dashboard 100/历史 50 的有界口径；按最近错误排序）。
    // 98#1：模拟考试强制 deferred（「交卷后统一反馈」），但错题行在逐题提交时
    // 即落库且 reason 为完整解析——考试进行中打开错题本或导出会实时泄露答案；
    // 过滤 mode='exam' 且未交卷的集合，交卷（finalize 置 status='completed'）
    // 后错题重新可见（与 detail() 的遮蔽口径一致）；客观题与主观题评分两条
    // 写入路径共用本过滤
    // 150#8：deferred 非考试集合同口径——「全部完成后反馈」承诺进行期
    // 不公布对错与解析，错题行（含完整解析）同样不得在集合完成前可见
    let mut statement = store.conn.prepare("SELECT m.question_id, q.set_id, s.plan_id, s.stage_id, q.kind, q.prompt, q.node_ids_json, m.reason, m.wrong_count, m.last_wrong_at, m.mastered, m.mastered_question_id, q.options_json, q.answer_json, q.citations_json, m.error_type, m.attribution_plan_id, m.attribution_node_key, m.attribution_confidence, m.error_evidence_json FROM practice_mistakes m JOIN practice_questions q ON q.id = m.question_id JOIN practice_sets s ON s.id = q.set_id WHERE NOT ((s.mode = 'exam' OR s.feedback_mode = 'deferred') AND s.status != 'completed') ORDER BY m.last_wrong_at DESC LIMIT 500")?;
    let rows = statement.query_map([], |row| {
        let nodes: String = row.get(6)?;
        // 98#7：选项/参考答案/引用一并带出（结构已持久化在 practice_questions）
        let options: String = row.get(12)?;
        let answer: String = row.get(13)?;
        let citations: String = row.get(14)?;
        let error_evidence: String = row.get(19)?;
        // D-13（S0-②）：随机/秘境题组的 plan_id 是 NULL（v7），必须按可空读取；
        // 按非空 i64 读会 InvalidType → storage_failed，整页错题本与导出报废。
        // 视图层口径与 set_row 一致：NULL 以空串表达
        let plan_fk: Option<i64> = row.get(2)?;
        Ok(Mistake {
            question_id: row.get(0)?,
            set_id: row.get(1)?,
            plan_id: plan_fk.map(|id| format!("plan-{id}")).unwrap_or_default(),
            stage_id: row.get(3)?,
            kind: row.get(4)?,
            prompt: row.get(5)?,
            node_ids: serde_json::from_str(&nodes).unwrap_or_default(),
            reason: row.get(7)?,
            wrong_count: row.get::<_, i64>(8)? as u32,
            last_wrong_at: row.get(9)?,
            mastered: row.get(10)?,
            mastered_question_id: row.get(11)?,
            options: serde_json::from_str(&options).unwrap_or_default(),
            answer: serde_json::from_str(&answer).unwrap_or(Value::Null),
            citations: serde_json::from_str(&citations).unwrap_or(Value::Array(Vec::new())),
            error_type: row.get(15)?,
            attribution_plan_id: row.get(16)?,
            attribution_node_key: row.get(17)?,
            attribution_confidence: row.get(18)?,
            error_evidence: serde_json::from_str(&error_evidence).unwrap_or_else(|_| json!({})),
        })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

pub fn export_mistakes<R: Runtime>(app: &AppHandle<R>, state: &PracticeState) -> Result<Value> {
    Ok(json!({"version": 1, "exportedAt": now()?, "mistakes": mistakes(app, state)?}))
}

pub fn bookmark<R: Runtime>(
    app: &AppHandle<R>,
    state: &PracticeState,
    question_id: i64,
    bookmarked: bool,
) -> Result<()> {
    let store = state.store()?;
    // 13#26：题目不存在时给出类型化错误（此前 FK 违例折叠为 storage_failed，
    // 文案误导排障）
    let exists: bool = store.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM practice_questions WHERE id = ?1)",
        params![question_id],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(BackendError::new(
            "not_found",
            "题目不存在或已随练习集删除，未收藏",
        ));
    }
    let tx = store.conn.unchecked_transaction()?;
    if bookmarked {
        tx.execute("INSERT INTO practice_bookmarks (question_id, created_at) VALUES (?1, ?2) ON CONFLICT(question_id) DO NOTHING", params![question_id, now()?])?;
    } else {
        tx.execute(
            "DELETE FROM practice_bookmarks WHERE question_id = ?1",
            params![question_id],
        )?;
    }
    let event = Store::event(
        &tx,
        "practice.bookmark_changed",
        json!({"questionId": question_id, "bookmarked": bookmarked}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok(())
}

pub fn set_mistake_mastered<R: Runtime>(
    app: &AppHandle<R>,
    state: &PracticeState,
    question_id: i64,
    mastered: bool,
) -> Result<()> {
    let store = state.store()?;
    let tx = store.conn.unchecked_transaction()?;
    let changed = tx.execute(
        "UPDATE practice_mistakes SET mastered = ?1, mastered_question_id = NULL WHERE question_id = ?2",
        params![mastered, question_id],
    )?;
    if changed == 0 {
        return Err(BackendError::new("not_found", "错题不存在"));
    }
    let event = Store::event(
        &tx,
        "practice.mistake_mastery_changed",
        json!({"questionId": question_id, "mastered": mastered}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok(())
}

pub fn cancel<R: Runtime>(app: &AppHandle<R>, state: &PracticeState, id: i64) -> Result<()> {
    let flag = state
        .active
        .lock()
        .map_err(|_| BackendError::new("store_unavailable", "练习任务状态不可用"))?
        .get(&id)
        .cloned()
        .ok_or_else(|| BackendError::new("no_active_generation", "该练习没有正在生成的任务"))?;
    flag.store(true, Ordering::Release);
    let store = state.store()?;
    let request: Option<String> = store
        .conn
        .query_row(
            "SELECT request_id FROM practice_sets WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| BackendError::new("not_found", "练习集合不存在"))?;
    let tx = store.conn.unchecked_transaction()?;
    let changed = tx.execute("UPDATE practice_sets SET status = 'cancelling', updated_at = ?1 WHERE id = ?2 AND status = 'generating'", params![now()?, id])?;
    if changed == 0 {
        return Err(BackendError::new(
            "no_active_generation",
            "练习生成已经结束，不能重复取消",
        ));
    }
    let event = Store::event(
        &tx,
        "practice.generation_cancel_requested",
        json!({"setId": id}),
    )?;
    tx.commit()?;
    emit(app, &event);
    if let Some(request) = request {
        if let Err(error) = providers::cancel_chat(&state.providers, &request) {
            if error.code != "no_active_request" {
                return Err(error);
            }
        }
    }
    Ok(())
}

pub fn stop(state: &PracticeState) -> Result<()> {
    let flags = state
        .active
        .lock()
        .map_err(|_| BackendError::new("store_unavailable", "练习任务状态不可用"))?
        .values()
        .cloned()
        .collect::<Vec<_>>();
    for flag in flags {
        flag.store(true, Ordering::Release);
    }
    let store = state.store()?;
    let mut statement = store.conn.prepare("SELECT request_id FROM practice_sets WHERE status IN ('generating', 'cancelling') AND request_id IS NOT NULL")?;
    let requests = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    for request in requests {
        if let Err(error) = providers::cancel_chat(&state.providers, &request) {
            if error.code != "no_active_request" {
                return Err(error);
            }
        }
    }
    subjective::stop(state)?;
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if state
            .active
            .lock()
            .map(|active| active.is_empty())
            .unwrap_or(false)
        {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err(BackendError::new(
        "generation_active",
        "练习生成任务尚未停止",
    ))
}

pub fn recover<R: Runtime>(app: &AppHandle<R>, state: &PracticeState) -> Result<()> {
    let store = state.store()?;
    let mut statement = store.conn.prepare(
        "SELECT id, status FROM practice_sets WHERE status IN ('generating', 'cancelling')",
    )?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    for (id, previous) in rows {
        let cancelled = previous == "cancelling";
        let status = if cancelled {
            "cancelled"
        } else {
            "interrupted"
        };
        let error = if cancelled {
            BackendError::new("cancelled", "应用重启后未重新执行已取消的练习生成")
        } else {
            BackendError::new(
                "request_interrupted",
                "应用重启后未自动重试练习生成，可恢复任务",
            )
        };
        let tx = store.conn.unchecked_transaction()?;
        // 112#1：同 learning——活跃态守卫防仍存活线程的终态被覆写
        let changed = tx.execute("UPDATE practice_sets SET status = ?1, error_code = ?2, error_message = ?3, updated_at = ?4 WHERE id = ?5 AND status IN ('generating', 'cancelling')", params![status, error.code, error.message, now()?, id])?;
        if changed == 0 {
            continue;
        }
        let event = Store::event(
            &tx,
            if cancelled {
                "practice.generation_cancelled"
            } else {
                "practice.generation_interrupted"
            },
            json!({"setId": id, "error": error}),
        )?;
        tx.commit()?;
        emit(app, &event);
    }
    subjective::recover(app, state)?;
    Ok(())
}

pub fn resume<R: Runtime>(
    app: &AppHandle<R>,
    state: &PracticeState,
    id: i64,
) -> Result<PracticeSetDetail> {
    let set = set_row(&state.store()?.conn, id)?;
    if !["failed", "cancelled", "interrupted"].contains(&set.status.as_str()) {
        return detail(state, id);
    }
    let mut store = state.store()?;
    let tx = store
        .conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let previous_request: Option<String> = tx.query_row(
        "SELECT request_id FROM practice_sets WHERE id = ?1 AND status IN ('failed', 'cancelled', 'interrupted')",
        params![id],
        |row| row.get(0),
    ).optional()?.ok_or_else(|| BackendError::new("generation_active", "练习状态已改变，不能重复恢复"))?;
    // P-016：取消与模型完成的毫秒竞态下集合终态是 cancelled 而非 interrupted，
    // 但上游输出已完整落库——同 interrupted 口径复用，避免重复执行与重复计费
    let completed = matches!(set.status.as_str(), "interrupted" | "cancelled")
        && providers::completed_chat(&state.providers, previous_request.as_deref())?;
    let attempt = if completed {
        set.attempt
    } else {
        // 137#3：对齐 learning 域 25#6 防线——裸 +1 在 release 下回绕
        set.attempt
            .checked_add(1)
            .ok_or_else(|| BackendError::new("too_many_attempts", "练习重试次数已用尽"))?
    };
    let request_id = if completed {
        previous_request.unwrap()
    } else {
        format!("practice-{id}-{attempt}")
    };
    let outcome = (|| -> Result<_> {
        tx.execute("UPDATE practice_sets SET status = 'generating', attempt = ?1, request_id = ?2, error_code = NULL, error_message = NULL, updated_at = ?3 WHERE id = ?4 AND status IN ('failed', 'cancelled', 'interrupted')", params![attempt, request_id, now()?, id])?;
        Store::event(
            &tx,
            "practice.generation_resumed",
            json!({"setId": id, "attempt": attempt}),
        )
    })();
    let event = outcome?;
    // 145#2：与 generate 同款——锁内只做 contains_key 复查与登记（原子），
    // IMMEDIATE 事务移出锁窗口，commit 失败补偿移除登记
    {
        let mut active = state
            .active
            .lock()
            .map_err(|_| BackendError::new("store_unavailable", "练习任务状态不可用"))?;
        if active.contains_key(&id) {
            return Err(BackendError::new(
                "generation_active",
                "该练习已在恢复，请勿重复启动",
            ));
        }
        active.insert(id, Arc::new(AtomicBool::new(false)));
    }
    if let Err(error) = tx.commit() {
        let mut active = state
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        active.remove(&id);
        return Err(error.into());
    }
    emit(app, &event);
    launch(app.clone(), state, id)?;
    detail(state, id)
}

#[cfg(test)]
mod tests;
