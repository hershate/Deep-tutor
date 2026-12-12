use super::{now, PracticeState};
use crate::backend::error::Result;
use crate::backend::learning;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

pub const MODEL_VERSION: &str = "bkt-weighted-v1";
pub const PARAMETER_VERSION: &str = "bkt-gs-table-v1";
pub const MASTERY_THRESHOLD: f64 = 0.95;

pub fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS learning_node_mastery(
        plan_id INTEGER NOT NULL REFERENCES learning_plans(id) ON DELETE CASCADE,
        node_key TEXT NOT NULL,mastery REAL NOT NULL CHECK(mastery BETWEEN 0 AND 1),
        p_init REAL NOT NULL,p_learn REAL NOT NULL,evidence_count INTEGER NOT NULL DEFAULT 0,
        last_evidence_at TEXT,model_version TEXT NOT NULL,taxonomy_version INTEGER NOT NULL DEFAULT 1,
        updated_at TEXT NOT NULL,PRIMARY KEY(plan_id,node_key));
        CREATE TABLE IF NOT EXISTS learning_mastery_observations(
        answer_id INTEGER NOT NULL REFERENCES practice_answers(id) ON DELETE CASCADE,
        target_plan_id INTEGER NOT NULL REFERENCES learning_plans(id) ON DELETE CASCADE,
        node_key TEXT NOT NULL,question_id INTEGER NOT NULL REFERENCES practice_questions(id) ON DELETE CASCADE,
        weight REAL NOT NULL,g REAL NOT NULL,s REAL NOT NULL,star INTEGER NOT NULL,score_ratio REAL NOT NULL,
        correct INTEGER NOT NULL CHECK(correct IN (0,1)),before_mastery REAL NOT NULL,after_mastery REAL NOT NULL,
        model_version TEXT NOT NULL,details_json TEXT NOT NULL DEFAULT '{}',created_at TEXT NOT NULL,
        PRIMARY KEY(answer_id,target_plan_id,node_key));
        CREATE INDEX IF NOT EXISTS learning_mastery_observations_node ON learning_mastery_observations(target_plan_id,node_key,answer_id);")?;
    crate::backend::store::ensure_column(
        conn,
        "learning_mastery_observations",
        "details_json",
        "details_json TEXT NOT NULL DEFAULT '{}'",
    )?;
    for (name, declaration) in [
        ("error_type", "error_type TEXT NOT NULL DEFAULT 'unknown'"),
        ("attribution_plan_id", "attribution_plan_id INTEGER"),
        ("attribution_node_key", "attribution_node_key TEXT"),
        ("attribution_confidence", "attribution_confidence REAL"),
        (
            "error_evidence_json",
            "error_evidence_json TEXT NOT NULL DEFAULT '{}'",
        ),
    ] {
        crate::backend::store::ensure_column(conn, "practice_mistakes", name, declaration)?;
    }
    Ok(())
}

pub fn parameters(star: i64, options: usize) -> (f64, f64) {
    match star {
        1 => (0.30, 0.05),
        2 => (0.25, 0.10),
        3 => (0.20, 0.15),
        4 => (0.15, 0.20),
        5 => (0.10, 0.30),
        _ => ((1.0 / options.max(1) as f64).min(0.30), 0.10),
    }
}

pub fn updated_mastery(before: f64, weight: f64, g: f64, s: f64, correct: bool) -> f64 {
    let p = before.clamp(0.000001, 0.999999);
    let odds = p / (1.0 - p);
    let ratio = if correct {
        (1.0 - s) / g
    } else {
        s / (1.0 - g)
    };
    let weighted = (odds * ratio.powf(weight.clamp(0.000001, 1.0))).max(0.0);
    let posterior = weighted / (1.0 + weighted);
    posterior + (1.0 - posterior) * 0.20
}

#[derive(Debug)]
struct Mapping {
    plan: i64,
    node: String,
    weight: f64,
    verified: bool,
    source: String,
    weight_basis: String,
    difficulty_source: String,
    archived: bool,
}
fn mappings(tx: &Connection, question_id: i64) -> Result<Vec<Mapping>> {
    let mut statement=tx.prepare("SELECT target_plan_id,node_key,weight,relation_verified,relation_source,weight_basis,difficulty_p_source,target_archived FROM practice_question_nodes WHERE question_id=?1 ORDER BY rank")?;
    let rows = statement
        .query_map(params![question_id], |row| {
            Ok(Mapping {
                plan: row.get(0)?,
                node: row.get(1)?,
                weight: row.get(2)?,
                verified: row.get::<_, i64>(3)? != 0,
                source: row.get(4)?,
                weight_basis: row.get(5)?,
                difficulty_source: row.get(6)?,
                archived: row.get::<_, i64>(7)? != 0,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if !rows.is_empty() {
        return Ok(rows);
    }
    let(row_plan,nodes):(Option<i64>,String)=tx.query_row("SELECT practice_sets.plan_id,practice_questions.node_ids_json FROM practice_questions JOIN practice_sets ON practice_sets.id=practice_questions.set_id WHERE practice_questions.id=?1",params![question_id],|row|Ok((row.get(0)?,row.get(1)?)))?;
    let Some(plan) = row_plan else {
        return Ok(Vec::new());
    };
    let nodes: Vec<String> = serde_json::from_str(&nodes).unwrap_or_default();
    if nodes.is_empty() {
        return Ok(Vec::new());
    }
    let weight = 1.0 / nodes.len() as f64;
    for node in &nodes {
        tx.execute("INSERT OR IGNORE INTO practice_question_nodes(question_id,target_plan_id,node_key,target_path_json,weight,raw_weight,weight_basis,rank,role,relation_source) VALUES (?1,?2,?3,?4,?5,?5,'legacy_equal',1,'core','legacy')",params![question_id,plan,node,json!([node]).to_string(),weight])?;
    }
    Ok(nodes
        .into_iter()
        .map(|node| Mapping {
            plan,
            node,
            weight,
            verified: false,
            source: "legacy".into(),
            weight_basis: "legacy_equal".into(),
            difficulty_source: "agent_judged".into(),
            archived: false,
        })
        .collect())
}

fn attribute(
    tx: &Connection,
    question_id: i64,
    star: i64,
    candidates: &[(i64, String, f64, f64, i64)],
    wrong_count: i64,
) -> Result<()> {
    if candidates.is_empty() {
        return Ok(());
    }
    let best = candidates
        .iter()
        .max_by(|left, right| left.2.total_cmp(&right.2))
        .unwrap();
    let all_mastered = candidates
        .iter()
        .all(|candidate| candidate.3 >= 0.95 && candidate.4 >= 3);
    let error_type = if candidates.iter().any(|candidate| candidate.3 < 0.5) {
        "not_mastered"
    } else if star <= 2 && all_mastered && wrong_count > 1 {
        "careless"
    } else {
        "unknown"
    };
    let evidence = json!({"formulaVersion":"attribution-v1","candidates":candidates.iter().map(|candidate|json!({"planId":format!("plan-{}",candidate.0),"nodeKey":candidate.1,"score":candidate.2,"mastery":candidate.3,"evidenceCount":candidate.4})).collect::<Vec<_>>(),"note":"相对归因强度，不是条件概率"});
    tx.execute("UPDATE practice_mistakes SET error_type=?1,attribution_plan_id=?2,attribution_node_key=?3,attribution_confidence=NULL,error_evidence_json=?4 WHERE question_id=?5",params![error_type,best.0,best.1,serde_json::to_string(&evidence)?,question_id])?;
    Ok(())
}

pub fn record_answer(tx: &Connection, question_id: i64, answer_id: i64) -> Result<()> {
    let(score,max_score,correct,star,options,set_plan):(f64,f64,bool,i64,String,Option<i64>)=tx.query_row("SELECT practice_answers.score,practice_answers.max_score,practice_answers.correct,practice_questions.difficulty,practice_questions.options_json,practice_sets.plan_id FROM practice_answers JOIN practice_questions ON practice_questions.id=practice_answers.question_id JOIN practice_sets ON practice_sets.id=practice_answers.set_id WHERE practice_answers.id=?1 AND practice_answers.status='done'",params![answer_id],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?)))?;
    let response: String = tx.query_row(
        "SELECT response_json FROM practice_answers WHERE id=?1",
        params![answer_id],
        |row| row.get(0),
    )?;
    let abandoned:bool=tx.query_row("SELECT COALESCE(json_extract(feedback_json,'$.abandoned'),0) FROM practice_answers WHERE id=?1",params![answer_id],|row|row.get(0))?;
    if response == "null" || abandoned {
        return Ok(());
    }
    let score_ratio = if max_score > 0.0 {
        score / max_score
    } else {
        0.0
    };
    let correct = if max_score > 1.0 {
        score_ratio >= 0.6
    } else {
        correct
    };
    let options = serde_json::from_str::<Value>(&options)
        .ok()
        .and_then(|value| value.as_array().map(|array| array.len()))
        .unwrap_or(4);
    let (g, s) = parameters(star, options);
    let mappings = mappings(tx, question_id)?;
    let timestamp = now()?;
    let mut attribution = Vec::new();
    for mapping in mappings {
        if set_plan != Some(mapping.plan) && mapping.source != "legacy" && !mapping.verified {
            continue;
        }
        if mapping.archived {
            continue;
        }
        let target_active:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM learning_knowledge_nodes WHERE plan_id=?1 AND node_key=?2 AND level=3 AND status IN ('active','pending_review'))",params![mapping.plan,mapping.node],|row|row.get(0))?;
        if !target_active {
            continue;
        }
        let taxonomy_version = learning::taxonomy::version(tx, mapping.plan)?;
        let current=tx.query_row("SELECT mastery,p_init,evidence_count FROM learning_node_mastery WHERE plan_id=?1 AND node_key=?2",params![mapping.plan,mapping.node],|row|Ok((row.get::<_,f64>(0)?,row.get::<_,f64>(1)?,row.get::<_,i64>(2)?))).optional()?;
        let (before, p_init, evidence_count) = current.unwrap_or((0.30, 0.30, 0));
        let after = updated_mastery(before, mapping.weight, g, s, correct);
        let details = json!({"questionId":question_id,"snapshotKey":format!("practice_question_nodes:{question_id}:{}:{}",mapping.plan,mapping.node),"originPlanId":set_plan,"difficultySource":mapping.difficulty_source,"parameterVersion":PARAMETER_VERSION,"weightBasis":mapping.weight_basis,"relationSource":mapping.source,"relationVerified":mapping.verified,"taxonomyVersion":taxonomy_version});
        let inserted=tx.execute("INSERT INTO learning_mastery_observations(answer_id,target_plan_id,node_key,question_id,weight,g,s,star,score_ratio,correct,before_mastery,after_mastery,model_version,details_json,created_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15) ON CONFLICT(answer_id,target_plan_id,node_key) DO NOTHING",params![answer_id,mapping.plan,mapping.node,question_id,mapping.weight,g,s,star,score_ratio,correct,before,after,MODEL_VERSION,serde_json::to_string(&details)?,timestamp])?;
        if inserted == 0 {
            continue;
        }
        tx.execute("INSERT INTO learning_node_mastery(plan_id,node_key,mastery,p_init,p_learn,evidence_count,last_evidence_at,model_version,taxonomy_version,updated_at) VALUES (?1,?2,?3,?4,0.20,1,?5,?6,?7,?5) ON CONFLICT(plan_id,node_key) DO UPDATE SET mastery=excluded.mastery,evidence_count=evidence_count+1,last_evidence_at=excluded.last_evidence_at,model_version=excluded.model_version,taxonomy_version=excluded.taxonomy_version,updated_at=excluded.updated_at",params![mapping.plan,mapping.node,after,p_init,timestamp,MODEL_VERSION,taxonomy_version])?;
        let score = mapping.weight * (1.0 - before) * (1.0 + (star - 1) as f64 / 4.0);
        attribution.push((mapping.plan, mapping.node, score, before, evidence_count));
    }
    if !correct {
        let wrong_count = tx
            .query_row(
                "SELECT wrong_count FROM practice_mistakes WHERE question_id=?1",
                params![question_id],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0);
        attribute(tx, question_id, star, &attribution, wrong_count)?;
    }
    Ok(())
}

pub fn record_set(tx: &Connection, set_id: i64) -> Result<()> {
    let mut statement=tx.prepare("SELECT question_id,id FROM practice_answers WHERE set_id=?1 AND status='done' AND response_json!='null' ORDER BY id")?;
    let rows = statement
        .query_map(params![set_id], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for (question, answer) in rows {
        record_answer(tx, question, answer)?;
    }
    Ok(())
}

fn current_key(tx: &Connection, plan: i64, key: &str) -> Result<String> {
    let mut current = key.to_string();
    for _ in 0..8 {
        let next=tx.query_row("SELECT to_node_key FROM learning_knowledge_merges WHERE plan_id=?1 AND from_node_key=?2 AND reverted_at IS NULL ORDER BY id DESC LIMIT 1",params![plan,current],|row|row.get::<_,String>(0)).optional()?;
        match next {
            Some(next) if next != current => current = next,
            _ => break,
        }
    }
    Ok(current)
}

pub fn overview(state: &PracticeState, plan_id: &str) -> Result<Value> {
    let plan = learning::plan_id(plan_id)?;
    let store = state.store()?;
    let taxonomy = learning::taxonomy::list(&state.learning, plan_id)?;
    let nodes = taxonomy["nodes"].as_array().cloned().unwrap_or_default();
    let mut values = HashMap::<String, (f64, i64)>::new();
    let mut evidence_sets = HashMap::<String, HashSet<i64>>::new();
    let mut observation_statement=store.conn.prepare("SELECT answer_id,target_plan_id,node_key FROM learning_mastery_observations WHERE target_plan_id=?1")?;
    let observations = observation_statement
        .query_map(params![plan], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for (answer, target, node) in observations {
        let current = current_key(&store.conn, target, &node)?;
        evidence_sets.entry(current).or_default().insert(answer);
    }
    let mut statement = store.conn.prepare(
        "SELECT node_key,mastery,evidence_count FROM learning_node_mastery WHERE plan_id=?1",
    )?;
    let rows = statement
        .query_map(params![plan], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, f64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for (key, mastery, _count) in rows {
        let current = current_key(&store.conn, plan, &key)?;
        let entry = values.entry(current).or_insert((0.0, 0));
        entry.0 += mastery;
        entry.1 += 1;
    }
    let mut output_nodes = Vec::new();
    for node in &nodes {
        if node["level"] != 3 {
            continue;
        }
        let key = node["nodeKey"].as_str().unwrap_or("");
        let value = values.get(key);
        let evidence = evidence_sets.get(key).map_or(0, HashSet::len) as i64;
        let mastery = value
            .filter(|value| value.1 > 0)
            .map(|value| value.0 / value.1 as f64);
        let state = if evidence == 0 {
            "untested"
        } else if mastery.is_some_and(|value| value >= MASTERY_THRESHOLD) {
            "mastered"
        } else {
            "learning"
        };
        output_nodes.push(json!({"nodeKey":key,"parentKey":node["parentKey"],"title":node["title"],"mastery":mastery,"rawMastery":mastery,"evidenceCount":evidence,"status":state,"pending":node["status"]=="pending_review","required":node["required"],"historical":matches!(node["status"].as_str(),Some("merged")|Some("split")|Some("rejected"))}));
    }
    let mut sections = HashMap::<String, Vec<&Value>>::new();
    for node in &output_nodes {
        sections
            .entry(node["parentKey"].as_str().unwrap_or("").to_string())
            .or_default()
            .push(node);
    }
    let mut section_values = Vec::new();
    for section in nodes.iter().filter(|node| node["level"] == 2) {
        let key = section["nodeKey"].as_str().unwrap_or("");
        if section["title"] == "拾贝" {
            let pending = output_nodes
                .iter()
                .filter(|node| node["parentKey"] == key)
                .count();
            section_values.push(json!({"nodeKey":key,"title":"拾贝","masteryPercent":null,"measuredCount":0,"totalCount":0,"pendingCount":pending}));
            continue;
        }
        let children = sections.get(key).cloned().unwrap_or_default();
        let eligible = children
            .iter()
            .filter(|node| {
                node["required"].as_bool() == Some(true)
                    && node["historical"].as_bool() != Some(true)
                    && node["pending"].as_bool() != Some(true)
            })
            .copied()
            .collect::<Vec<_>>();
        let measured = eligible
            .iter()
            .filter_map(|node| node["mastery"].as_f64())
            .collect::<Vec<_>>();
        let percent = if measured.is_empty() {
            None
        } else {
            Some((measured.iter().sum::<f64>() / measured.len() as f64 * 100.0).round() as i64)
        };
        section_values.push(json!({"nodeKey":key,"title":section["title"],"masteryPercent":percent,"measuredCount":measured.len(),"totalCount":eligible.len(),"pendingCount":0}));
    }
    Ok(
        json!({"planId":format!("plan-{plan}"),"modelVersion":MODEL_VERSION,"threshold":MASTERY_THRESHOLD,"nodes":output_nodes,"sections":section_values}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bkt_includes_learning_and_weight_extremes() {
        let full = updated_mastery(0.3, 1.0, 0.2, 0.15, true);
        let weighted = updated_mastery(0.3, 0.01, 0.2, 0.15, true);
        assert!(full > weighted && weighted > 0.3);
        assert!(updated_mastery(0.8, 1.0, 0.1, 0.3, false) < 0.8);
        assert!(updated_mastery(0.8, 1.0, 0.3, 0.05, false).is_finite());
    }
    #[test]
    fn star_priority_and_threshold_are_explicit() {
        assert_eq!(parameters(5, 4), (0.10, 0.30));
        assert_eq!(parameters(0, 4), (0.25, 0.10));
        assert_eq!(MASTERY_THRESHOLD, 0.95);
    }
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::backend::practice::PracticeState;

    pub(super) fn fixture() -> PracticeState {
        let state = PracticeState::for_tests().unwrap();
        let store = state.store().unwrap();
        for plan in [1, 2] {
            store.conn.execute("INSERT INTO learning_plans(id,status,provider_id,input_json,created_at,updated_at) VALUES (?1,'done','p','{\"goal\":\"数学\"}','now','now')", [plan]).unwrap();
            store.conn.execute("INSERT INTO learning_knowledge_nodes(plan_id,parent_key,level,node_key,title,source,created_at,updated_at) VALUES (?1,NULL,1,'subject','数学','system','now','now'),(?1,'subject',2,'section','代数','system','now','now'),(?1,'section',3,'node','方程','plan','now','now'),(?1,'section',3,'merged','合并节点','plan','now','now')", [plan]).unwrap();
            learning::taxonomy::mark_copy_done(&store.conn, plan).unwrap();
        }
        store.conn.execute("INSERT INTO practice_sets(id,mode,status,plan_id,provider_id,difficulty,feedback_mode,kinds_json,total_questions,max_score,created_at,updated_at) VALUES(1,'plan','ready',1,'p','basic','immediate','[]',1,1,'now','now')", []).unwrap();
        store.conn.execute("INSERT INTO practice_questions(id,set_id,position,kind,prompt,options_json,answer_json,hint,explanation,citations_json,node_ids_json,difficulty) VALUES(1,1,0,'choice','x+1=2','[\"0\",\"1\"]','0','','','[]','[\"node\"]',1)", []).unwrap();
        store.conn.execute("INSERT INTO practice_answers(id,question_id,set_id,response_json,score,max_score,correct,feedback_json,status,created_at) VALUES(1,1,1,'0',1,1,1,'{}','done','now')", []).unwrap();
        store.conn.execute("INSERT INTO practice_question_nodes(question_id,target_plan_id,node_key,weight,raw_weight,weight_basis,rank,role,relation_source,relation_verified) VALUES(1,2,'node',1,1,'model',1,'core','model',0)", []).unwrap();
        state
    }

    #[test]
    fn cross_plan_confirmation_is_idempotent_and_merge_is_bounded() {
        let state = fixture();
        let store = state.store().unwrap();
        let tx = store.conn.unchecked_transaction().unwrap();
        record_answer(&tx, 1, 1).unwrap();
        let count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM learning_mastery_observations",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
        tx.execute("UPDATE practice_question_nodes SET relation_verified=1", [])
            .unwrap();
        record_answer(&tx, 1, 1).unwrap();
        record_answer(&tx, 1, 1).unwrap();
        let count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM learning_mastery_observations",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
        let details: Value = tx
            .query_row(
                "SELECT details_json FROM learning_mastery_observations WHERE answer_id=1",
                [],
                |row| row.get::<_, String>(0),
            )
            .map(|raw| serde_json::from_str(&raw))
            .unwrap()
            .unwrap();
        assert_eq!(details["parameterVersion"], PARAMETER_VERSION);
        assert_eq!(details["difficultySource"], "agent_judged");
        assert!(details["snapshotKey"]
            .as_str()
            .unwrap()
            .starts_with("practice_question_nodes:1:2:"));
        let mastery: f64 = tx
            .query_row(
                "SELECT mastery FROM learning_node_mastery WHERE plan_id=2 AND node_key='node'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(mastery > 0.3);
        tx.execute("INSERT INTO learning_knowledge_merges(id,plan_id,from_node_key,to_node_key,merge_version,created_at) VALUES(1,2,'node','merged',1,'now')", []).unwrap();
        tx.commit().unwrap();
        let result = overview(&state, "plan-2").unwrap();
        let merged = result["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|node| node["nodeKey"] == "merged")
            .unwrap();
        assert!(merged["mastery"].as_f64().unwrap() <= 1.0);
        assert!(merged["mastery"].as_f64().unwrap() > 0.3);
    }

    #[test]
    fn archived_targets_do_not_gain_new_mastery() {
        let state = fixture();
        let store = state.store().unwrap();
        let tx = store.conn.unchecked_transaction().unwrap();
        tx.execute("UPDATE practice_question_nodes SET relation_verified=1", [])
            .unwrap();
        tx.execute("UPDATE learning_knowledge_nodes SET status='merged' WHERE plan_id=2 AND node_key='node'",[]).unwrap();
        record_answer(&tx, 1, 1).unwrap();
        let count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM learning_mastery_observations",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn abandoned_answers_do_not_update_mastery() {
        let state = fixture();
        let store = state.store().unwrap();
        let tx = store.conn.unchecked_transaction().unwrap();
        tx.execute("UPDATE practice_question_nodes SET relation_verified=1", [])
            .unwrap();
        tx.execute(
            "UPDATE practice_answers SET feedback_json='{\"abandoned\":true}' WHERE id=1",
            [],
        )
        .unwrap();
        record_answer(&tx, 1, 1).unwrap();
        let count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM learning_mastery_observations",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }
}

#[cfg(test)]
mod aggregate_tests {
    use super::integration_tests::fixture;
    use super::*;

    #[test]
    fn aggregation_excludes_optional_pending_and_duplicate_answers() {
        let state = fixture();
        let store = state.store().unwrap();
        let tx = store.conn.unchecked_transaction().unwrap();
        tx.execute("UPDATE practice_question_nodes SET relation_verified=1", [])
            .unwrap();
        record_answer(&tx, 1, 1).unwrap();
        tx.execute("INSERT INTO learning_knowledge_merges(id,plan_id,from_node_key,to_node_key,merge_version,created_at) VALUES(1,2,'node','merged',1,'now')",[]).unwrap();
        tx.execute("UPDATE learning_knowledge_nodes SET status='merged' WHERE plan_id=2 AND node_key='node'",[]).unwrap();
        tx.execute("INSERT INTO learning_knowledge_nodes(plan_id,parent_key,level,node_key,title,required,source,created_at,updated_at) VALUES(2,'section',3,'optional','选修',0,'plan','now','now'),(2,'section',3,'pending','待归位',1,'plan','now','now'),(2,'section',3,'other','第二源',1,'plan','now','now')",[]).unwrap();
        tx.execute("UPDATE learning_knowledge_nodes SET status='pending_review' WHERE plan_id=2 AND node_key='pending'",[]).unwrap();
        for key in ["optional", "pending"] {
            tx.execute("INSERT INTO learning_node_mastery(plan_id,node_key,mastery,p_init,p_learn,evidence_count,model_version,updated_at) VALUES(2,?1,0.99,0.3,0.2,3,'bkt-weighted-v1','now')",params![key]).unwrap();
        }
        tx.execute("INSERT INTO learning_node_mastery(plan_id,node_key,mastery,p_init,p_learn,evidence_count,model_version,updated_at) VALUES(2,'other',0.3,0.3,0.2,1,'bkt-weighted-v1','now')",[]).unwrap();
        tx.execute("INSERT INTO learning_mastery_observations(answer_id,target_plan_id,node_key,question_id,weight,g,s,star,score_ratio,correct,before_mastery,after_mastery,model_version,created_at) VALUES(1,2,'other',1,1,0.3,0.05,1,1,1,0.3,0.3,'bkt-weighted-v1','now')",[]).unwrap();
        tx.execute("INSERT INTO learning_knowledge_merges(id,plan_id,from_node_key,to_node_key,merge_version,created_at) VALUES(2,2,'other','merged',2,'now')",[]).unwrap();
        tx.execute("UPDATE learning_knowledge_nodes SET status='merged' WHERE plan_id=2 AND node_key='other'",[]).unwrap();
        tx.commit().unwrap();
        let result = overview(&state, "plan-2").unwrap();
        let merged = result["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|node| node["nodeKey"] == "merged")
            .unwrap();
        assert_eq!(merged["evidenceCount"], 1, "同一作答合并后不得重复计数");
        assert_eq!(result["sections"][0]["measuredCount"], 1);
        assert_eq!(result["sections"][0]["totalCount"], 1);
        assert_ne!(result["sections"][0]["masteryPercent"], 95);
    }
}
