use super::{next_action, now, timestamp, EngagementState};
use crate::backend::commands::emit;
use crate::backend::error::{BackendError, Result};
use crate::backend::learning::{self, lecture};
use crate::backend::practice::{self, GenerateInput};
use crate::backend::store::{self, BackendEvent, Store};
use crate::backend::BackendState;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::json;
use std::sync::Mutex;
use tauri::{AppHandle, Runtime};
use time::format_description::well_known::Rfc3339;
use time::{Duration, Time};

pub const DAILY_LECTURE_UNIT_LIMIT: u32 = 6;
pub const DAILY_PRACTICE_QUESTION_LIMIT: u32 = 10;
static RUN_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProactiveJob {
    pub kind: String,
    pub plan_id: String,
    pub stage_id: String,
    pub status: String,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProactiveOverview {
    pub enabled: bool,
    pub lecture_unit_limit: u32,
    pub practice_question_limit: u32,
    pub used_lecture_units: u32,
    pub used_practice_questions: u32,
    pub jobs: Vec<ProactiveJob>,
    pub limitations: Vec<String>,
}

#[derive(Clone)]
struct JobSpec {
    kind: &'static str,
    plan_id: i64,
    stage_id: String,
    amount: u32,
}

fn now_text() -> Result<String> {
    timestamp(now()?)
}

fn mark(
    conn: &Connection,
    id: &str,
    status: &str,
    error: Option<&BackendError>,
) -> Result<BackendEvent> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE proactive_jobs SET status = ?1, error_code = ?2, error_message = ?3, updated_at = ?4 WHERE id = ?5",
        params![status, error.map(|error| error.code.as_str()), error.map(|error| error.message.as_str()), now_text()?, id],
    )?;
    let event = Store::event(
        &tx,
        "plan.proactive_updated",
        json!({"jobId": id, "status": status}),
    )?;
    tx.commit()?;
    Ok(event)
}

fn insert_job(conn: &Connection, spec: &JobSpec) -> Result<BackendEvent> {
    let id = format!("{}:{}:{}", spec.kind, spec.plan_id, spec.stage_id);
    let tx = conn.unchecked_transaction()?;
    let timestamp = now_text()?;
    tx.execute(
        "INSERT OR IGNORE INTO proactive_jobs (id, kind, plan_id, stage_id, status, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, 'queued', ?5, ?5)",
        params![id, spec.kind, spec.plan_id, spec.stage_id, timestamp],
    )?;
    let event = Store::event(
        &tx,
        "plan.proactive_updated",
        json!({"jobId": id, "status": "queued"}),
    )?;
    tx.commit()?;
    Ok(event)
}

fn latest_practice_set(
    conn: &Connection,
    plan_id: i64,
    stage_id: &str,
) -> Result<Option<(i64, String)>> {
    conn.query_row(
        "SELECT id, status FROM practice_sets WHERE plan_id = ?1 AND stage_id = ?2 AND mode = 'targeted' AND variant_of IS NULL ORDER BY id DESC LIMIT 1",
        params![plan_id, stage_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional().map_err(Into::into)
}

fn targets(state: &EngagementState) -> Result<Vec<JobSpec>> {
    let next = next_action(state)?;
    let (Some(plan_text), Some(stage_id)) = (next.target.plan_id, next.target.stage_id) else {
        return Ok(Vec::new());
    };
    let plan_id = learning::plan_id(&plan_text)?;
    let plan = learning::get(&state.learning, &plan_text)?;
    let Some(result) = plan.result else {
        return Ok(Vec::new());
    };
    let mut specs = Vec::new();
    let practice = |stage_id: String| JobSpec {
        kind: "practice",
        plan_id,
        stage_id,
        amount: 5,
    };
    if next.action == "study" {
        if let Some(stage) = result.stages.iter().find(|stage| stage.id == stage_id) {
            specs.push(JobSpec {
                kind: "lecture",
                plan_id,
                stage_id: stage_id.clone(),
                amount: stage.node_ids.len() as u32,
            });
        }
        specs.push(practice(stage_id));
    } else if next.action == "practice" {
        specs.push(practice(stage_id.clone()));
        if let Some(index) = result.stages.iter().position(|stage| stage.id == stage_id) {
            if let Some(next_stage) = result.stages.get(index + 1) {
                specs.push(JobSpec {
                    kind: "lecture",
                    plan_id,
                    stage_id: next_stage.id.clone(),
                    amount: next_stage.node_ids.len() as u32,
                });
            }
        }
    }
    Ok(specs)
}

fn ensure<R: Runtime>(
    app: &AppHandle<R>,
    backend: &BackendState,
    spec: &JobSpec,
    used_units: u32,
    used_questions: u32,
    limitations: &mut Vec<String>,
) -> Result<()> {
    let id = format!("{}:{}:{}", spec.kind, spec.plan_id, spec.stage_id);
    let state = EngagementState::new(&backend.learning);
    let store = state.store()?;
    let existing: Option<String> = store
        .conn
        .query_row(
            "SELECT status FROM proactive_jobs WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .optional()?;
    if existing
        .as_deref()
        .is_some_and(|status| ["done", "running", "queued", "failed"].contains(&status))
    {
        return Ok(());
    }
    if spec.kind == "lecture" {
        let done: bool = store.conn.query_row(
            "SELECT COALESCE((SELECT status = 'done' FROM learning_lectures WHERE plan_id = ?1 AND stage_id = ?2), 0)",
            params![spec.plan_id, spec.stage_id],
            |row| row.get(0),
        )?;
        if done {
            if existing.is_some() {
                emit(app, &mark(&store.conn, &id, "done", None)?);
            }
            return Ok(());
        }
        if used_units + spec.amount > DAILY_LECTURE_UNIT_LIMIT {
            limitations.push(format!("讲义单元已达每日上限 {DAILY_LECTURE_UNIT_LIMIT}"));
            return Ok(());
        }
    } else {
        if let Some((_, status)) = latest_practice_set(&store.conn, spec.plan_id, &spec.stage_id)? {
            if ["ready", "completed"].contains(&status.as_str()) {
                if existing.is_some() {
                    emit(app, &mark(&store.conn, &id, "done", None)?);
                }
                return Ok(());
            }
        }
        if used_questions + spec.amount > DAILY_PRACTICE_QUESTION_LIMIT {
            limitations.push(format!(
                "练习题已达每日上限 {DAILY_PRACTICE_QUESTION_LIMIT}"
            ));
            return Ok(());
        }
    }
    if existing.is_none() {
        emit(app, &insert_job(&store.conn, spec)?);
    }
    let result = if spec.kind == "lecture" {
        lecture::generate(
            app,
            &backend.learning,
            &format!("plan-{}", spec.plan_id),
            &spec.stage_id,
            false,
        )
        .map(|_| ())
    } else if let Some((set_id, status)) =
        latest_practice_set(&store.conn, spec.plan_id, &spec.stage_id)?
    {
        if ["failed", "cancelled", "interrupted"].contains(&status.as_str()) {
            practice::resume(app, &backend.practice, set_id).map(|_| ())
        } else {
            Ok(())
        }
    } else {
        practice::generate(
            app,
            &backend.practice,
            GenerateInput {
                plan_id: Some(format!("plan-{}", spec.plan_id)),
                stage_id: Some(spec.stage_id.clone()),
                node_id: None,
                count: Some(5),
                difficulty: Some("adaptive".into()),
                feedback_mode: Some("immediate".into()),
                kinds: Some(vec![
                    "choice".into(),
                    "fill".into(),
                    "short".into(),
                    "essay".into(),
                ]),
                mode: Some("targeted".into()),
                variant_of: None,
                time_limit_minutes: None,
                pass_score_percent: None,
                subject_line: None,
                subject_stage: None,
                dungeon_run_id: None,
            },
        )
        .map(|_| ())
    };
    if let Err(error) = result {
        if ![
            "lecture_already_running",
            "generation_active",
            "variant_generation_active",
        ]
        .contains(&error.code.as_str())
        {
            emit(app, &mark(&store.conn, &id, "failed", Some(&error))?);
        }
    }
    Ok(())
}

fn usage(conn: &Connection) -> Result<(u32, u32, String, String)> {
    let local = store::now_local();
    let start = local
        .replace_time(Time::MIDNIGHT)
        .to_offset(time::UtcOffset::UTC)
        .format(&Rfc3339)?;
    let end = (local + Duration::days(1))
        .replace_time(Time::MIDNIGHT)
        .to_offset(time::UtcOffset::UTC)
        .format(&Rfc3339)?;
    let units: u32 = conn.query_row(
        "SELECT COUNT(*) FROM learning_lecture_units AS units
         JOIN proactive_jobs AS jobs ON jobs.kind = 'lecture' AND jobs.plan_id = units.plan_id AND jobs.stage_id = units.stage_id
         WHERE units.status = 'done' AND units.updated_at >= ?1 AND units.updated_at < ?2",
        params![start, end],
        |row| row.get(0),
    )?;
    let questions: u32 = conn.query_row(
        "SELECT COUNT(*) FROM practice_questions AS questions
         JOIN practice_sets AS sets ON sets.id = questions.set_id
         JOIN practice_generation_metrics AS metrics ON metrics.set_id = sets.id
         JOIN proactive_jobs AS jobs ON jobs.kind = 'practice' AND jobs.plan_id = sets.plan_id AND jobs.stage_id = sets.stage_id
         WHERE metrics.started_at >= ?1 AND metrics.started_at < ?2",
        params![start, end],
        |row| row.get(0),
    )?;
    Ok((units, questions, start, end))
}

fn reconcile<R: Runtime>(app: &AppHandle<R>, backend: &BackendState) -> Result<()> {
    let state = EngagementState::new(&backend.learning);
    let store = state.store()?;
    let jobs: Vec<(String, String, i64, String)> = {
        let mut statement = store.conn.prepare("SELECT id, kind, plan_id, stage_id FROM proactive_jobs WHERE status IN ('queued', 'running', 'interrupted', 'failed')")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };
    let mut changed = false;
    for (id, kind, plan_id, stage_id) in jobs {
        let (status, error_code, error_message): (String, Option<String>, Option<String>) = if kind
            == "lecture"
        {
            store.conn.query_row(
                "SELECT status, error_code, error_message FROM learning_lectures WHERE plan_id = ?1 AND stage_id = ?2",
                params![plan_id, stage_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            ).optional()?.unwrap_or(("interrupted".into(), Some("task_interrupted".into()), Some("提前生成任务已中断".into())))
        } else if let Some((_, status)) = latest_practice_set(&store.conn, plan_id, &stage_id)? {
            (status, None, None)
        } else {
            (
                "interrupted".into(),
                Some("task_interrupted".into()),
                Some("提前生成任务已中断".into()),
            )
        };
        let next = match status.as_str() {
            "done" | "ready" | "completed" => "done",
            "failed" | "cancelled" | "interrupted" => "failed",
            _ => "running",
        };
        let error = if next == "failed" {
            Some(BackendError::new(
                error_code.as_deref().unwrap_or("task_failed"),
                error_message.as_deref().unwrap_or("提前生成失败"),
            ))
        } else {
            None
        };
        let current: String = store.conn.query_row(
            "SELECT status FROM proactive_jobs WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )?;
        let current_error: Option<String> = store.conn.query_row(
            "SELECT error_code FROM proactive_jobs WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )?;
        if current != next || (next == "failed" && current_error.is_none()) {
            emit(app, &mark(&store.conn, &id, next, error.as_ref())?);
            changed = true;
        }
    }
    let _ = changed;
    Ok(())
}

fn overview_with<R: Runtime>(
    app: &AppHandle<R>,
    backend: &BackendState,
    limitations: Vec<String>,
) -> Result<ProactiveOverview> {
    reconcile(app, backend)?;
    let state = EngagementState::new(&backend.learning);
    let store = state.store()?;
    let (used_lecture_units, used_practice_questions, _, _) = usage(&store.conn)?;
    let enabled = store.collection("preferences")?.value["proactiveGeneration"]
        .as_bool()
        .unwrap_or(false);
    let mut statement = store.conn.prepare("SELECT kind, plan_id, stage_id, status, error_message FROM proactive_jobs WHERE status IN ('queued', 'running', 'interrupted', 'failed') ORDER BY updated_at DESC LIMIT 10")?;
    let jobs = statement
        .query_map([], |row| {
            let kind: String = row.get(0)?;
            let plan_id: i64 = row.get(1)?;
            Ok(ProactiveJob {
                kind,
                plan_id: format!("plan-{plan_id}"),
                stage_id: row.get(2)?,
                status: row.get(3)?,
                error: row.get(4)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(ProactiveOverview {
        enabled,
        lecture_unit_limit: DAILY_LECTURE_UNIT_LIMIT,
        practice_question_limit: DAILY_PRACTICE_QUESTION_LIMIT,
        used_lecture_units,
        used_practice_questions,
        jobs,
        limitations,
    })
}

pub fn overview<R: Runtime>(
    app: &AppHandle<R>,
    backend: &BackendState,
) -> Result<ProactiveOverview> {
    overview_with(app, backend, Vec::new())
}

pub fn run<R: Runtime>(app: &AppHandle<R>, backend: &BackendState) -> Result<ProactiveOverview> {
    let _guard = RUN_LOCK
        .lock()
        .map_err(|_| BackendError::new("store_unavailable", "提前生成调度锁不可用"))?;
    let state = EngagementState::new(&backend.learning);
    let enabled = state.store()?.collection("preferences")?.value["proactiveGeneration"]
        .as_bool()
        .unwrap_or(false);
    if !enabled {
        return overview_with(app, backend, Vec::new());
    }
    let (used_units, used_questions, _, _) = usage(&state.store()?.conn)?;
    let mut limitations = Vec::new();
    for spec in targets(&state)? {
        ensure(
            app,
            backend,
            &spec,
            used_units,
            used_questions,
            &mut limitations,
        )?;
    }
    overview_with(app, backend, limitations)
}

pub fn recover_proactive<R: Runtime>(app: &AppHandle<R>, state: &EngagementState) -> Result<()> {
    let store = state.store()?;
    let tx = store.conn.unchecked_transaction()?;
    let changed = tx.execute(
        "UPDATE proactive_jobs SET status = 'interrupted', updated_at = ?1 WHERE status IN ('queued', 'running')",
        params![now_text()?],
    )?;
    if changed > 0 {
        let event = Store::event(
            &tx,
            "plan.proactive_updated",
            json!({"status": "interrupted", "count": changed}),
        )?;
        tx.commit()?;
        emit(app, &event);
    }
    Ok(())
}
