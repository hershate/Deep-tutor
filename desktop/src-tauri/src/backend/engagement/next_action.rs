use super::{adopted_plan_id, now, timestamp, EngagementState};
use crate::backend::error::Result;
use crate::backend::learning::PlanResult;
use crate::backend::store;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NextActionTarget {
    pub page: String,
    pub plan_id: Option<String>,
    pub stage_id: Option<String>,
    pub node_id: Option<String>,
    pub set_id: Option<i64>,
    pub question_id: Option<i64>,
    pub question_kind: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NextAction {
    pub state: String,
    pub action: String,
    pub target: NextActionTarget,
    pub reason: String,
}

fn target(page: &str) -> NextActionTarget {
    NextActionTarget {
        page: page.into(),
        plan_id: None,
        stage_id: None,
        node_id: None,
        set_id: None,
        question_id: None,
        question_kind: None,
    }
}

fn action(state: &str, action: &str, reason: String, target: NextActionTarget) -> NextAction {
    NextAction {
        state: state.into(),
        action: action.into(),
        target,
        reason,
    }
}

fn node_ids(value: &str) -> Result<Vec<String>> {
    Ok(serde_json::from_str(value)?)
}

pub fn next_action(state: &EngagementState) -> Result<NextAction> {
    let store = state.store()?;
    next_action_with(&store.conn)
}

pub fn next_action_with(conn: &Connection) -> Result<NextAction> {
    let today = store::now_local().date().to_string();
    let now = timestamp(now()?)?;
    resolve(conn, &today, &now)
}

fn resolve(conn: &Connection, today: &str, now: &str) -> Result<NextAction> {
    let provider_ready: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM provider_profiles WHERE enabled = 1 AND trim(name) != '' AND trim(base_url) != '' AND trim(default_model) != '')",
        [],
        |row| row.get(0),
    )?;
    if !provider_ready {
        return Ok(action(
            "provider_missing",
            "configure_provider",
            "尚未配置可用的模型档案".into(),
            target("providers"),
        ));
    }
    let Some(plan_id) = adopted_plan_id(conn) else {
        return Ok(action(
            "plan_missing",
            "create_plan",
            "尚未采用学习方案".into(),
            target("generator"),
        ));
    };
    let due_card: Option<i64> = conn.query_row(
        "SELECT id FROM review_cards WHERE deleted = 0 AND suspended = 0 AND due_at <= ?1 ORDER BY due_at, id LIMIT 1",
        params![now],
        |row| row.get(0),
    ).optional()?;
    if let Some(card_id) = due_card {
        return Ok(action(
            "review_due",
            "review",
            format!("记忆卡 #{card_id} 已到期"),
            target("review"),
        ));
    }

    let result_json: Option<String> = conn
        .query_row(
            "SELECT result_json FROM learning_plans WHERE id = ?1",
            params![plan_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let result = result_json
        .map(|value| serde_json::from_str::<PlanResult>(&value))
        .transpose()?;
    let scheduled = conn.query_row(
        "SELECT stage_id, node_ids_json FROM learning_plan_schedule_tasks AS schedule
         WHERE plan_id = ?1 AND date = ?2
           AND NOT EXISTS(SELECT 1 FROM learning_reading_progress AS progress
                          WHERE progress.plan_id = schedule.plan_id AND progress.stage_id = schedule.stage_id AND completed = 1)
         ORDER BY task_id LIMIT 1",
        params![plan_id, today],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    ).optional()?;
    if let Some((stage_id, nodes)) = scheduled {
        let mut target = target("study");
        target.plan_id = Some(format!("plan-{plan_id}"));
        target.node_id = node_ids(&nodes)?.first().cloned();
        target.stage_id = Some(stage_id.clone());
        let title = result
            .as_ref()
            .and_then(|result| result.stages.iter().find(|stage| stage.id == stage_id))
            .map(|stage| stage.title.as_str())
            .unwrap_or("当日阶段");
        return Ok(action(
            "scheduled_study",
            "study",
            format!("当日排期的「{title}」尚未完成阅读"),
            target,
        ));
    }

    let practice_stage: Option<String> = conn.query_row(
        "SELECT stage_id FROM learning_reading_progress AS progress
         WHERE plan_id = ?1 AND completed = 1
           AND NOT EXISTS(SELECT 1 FROM practice_sets AS sets
                          WHERE sets.plan_id = progress.plan_id AND sets.stage_id = progress.stage_id
                            AND mode = 'targeted' AND variant_of IS NULL AND status = 'completed')
         ORDER BY updated_at DESC, stage_id LIMIT 1",
        params![plan_id],
        |row| row.get(0),
    ).optional()?;
    if let Some(stage_id) = practice_stage {
        let scheduled_nodes: Option<String> = conn.query_row(
            "SELECT node_ids_json FROM learning_plan_schedule_tasks WHERE plan_id = ?1 AND stage_id = ?2 ORDER BY date DESC, task_id LIMIT 1",
            params![plan_id, stage_id],
            |row| row.get(0),
        ).optional()?;
        let stage = result
            .as_ref()
            .and_then(|result| result.stages.iter().find(|stage| stage.id == stage_id));
        let nodes = match scheduled_nodes {
            Some(value) => node_ids(&value)?,
            None => stage
                .map(|stage| stage.node_ids.clone())
                .unwrap_or_default(),
        };
        let mut target = target("practice");
        target.plan_id = Some(format!("plan-{plan_id}"));
        target.stage_id = Some(stage_id.clone());
        target.node_id = nodes.first().cloned();
        let title = stage
            .map(|stage| stage.title.as_str())
            .unwrap_or("已完成阶段");
        return Ok(action(
            "practice_pending",
            "practice",
            format!("「{title}」已完成阅读，尚无完成的对应练习"),
            target,
        ));
    }

    let mistake = conn.query_row(
        "SELECT sets.id, sets.stage_id, questions.node_ids_json, questions.id, questions.kind FROM practice_mistakes AS mistakes
         JOIN practice_questions AS questions ON questions.id = mistakes.question_id
         JOIN practice_sets AS sets ON sets.id = questions.set_id
         WHERE sets.plan_id = ?1 AND mistakes.mastered = 0
         ORDER BY mistakes.last_wrong_at DESC, mistakes.question_id DESC LIMIT 1",
        params![plan_id],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?, row.get::<_, String>(2)?, row.get::<_, i64>(3)?, row.get::<_, String>(4)?)),
    ).optional()?;
    if let Some((set_id, stage_id, nodes, question_id, question_kind)) = mistake {
        let mut target = target("practice");
        target.plan_id = Some(format!("plan-{plan_id}"));
        target.stage_id = stage_id;
        target.node_id = node_ids(&nodes)?.first().cloned();
        target.set_id = Some(set_id);
        target.question_id = Some(question_id);
        target.question_kind = Some(question_kind);
        return Ok(action(
            "mistake_pending",
            "variant",
            "当前方案仍有未掌握错题".into(),
            target,
        ));
    }

    let report_id: Option<String> = conn
        .query_row(
            "SELECT notifications.id FROM notifications
         JOIN learning_reading_progress AS progress
           ON progress.plan_id = ?1 AND progress.completed = 1
          AND notifications.id = 'stage-report:' || progress.plan_id || ':' || progress.stage_id
         WHERE notifications.kind = 'report' AND notifications.read_at IS NULL
         ORDER BY notifications.created_at DESC, notifications.id DESC LIMIT 1",
            params![plan_id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(report_id) = report_id {
        if let Some(stage_id) = report_id.strip_prefix(&format!("stage-report:{plan_id}:")) {
            let mut target = target("reports");
            target.plan_id = Some(format!("plan-{plan_id}"));
            target.stage_id = Some(stage_id.into());
            return Ok(action(
                "report_unread",
                "report",
                "阶段学习已完成，报告尚未阅读".into(),
                target,
            ));
        }
    }

    Ok(action(
        "free",
        "free",
        "当前没有待处理事项，可自由选择学习活动".into(),
        target("today"),
    ))
}
