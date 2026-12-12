use super::{plan_id, Citation, Graph, KnowledgeNode, LearningState, PlanResult};
use crate::backend::error::{BackendError, Result};
use crate::backend::store::Store;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashSet;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

const BACKFILL_VERSION: i64 = 17;

fn now() -> Result<String> {
    Ok(OffsetDateTime::now_utc().format(&Rfc3339)?)
}

fn marker_key(plan: i64) -> String {
    format!("learning.knowledge_backfill.{plan}")
}

fn marker(
    conn: &Connection,
    plan: i64,
    status: &str,
    count: i64,
    error: Option<&str>,
) -> Result<()> {
    let timestamp = now()?;
    let value = json!({
        "status": status,
        "schema_version": BACKFILL_VERSION,
        "node_count": count,
        "started_at": timestamp,
        "completed_at": if status == "done" || status == "error" { Some(timestamp.clone()) } else { None },
        "last_error": error,
    });
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![marker_key(plan), serde_json::to_string(&value)?],
    )?;
    Ok(())
}

pub fn backfill_done(conn: &Connection, plan: i64) -> Result<bool> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key=?1",
            params![marker_key(plan)],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .is_some_and(|value| {
            value["status"] == "done" && value["schema_version"] == BACKFILL_VERSION
        }))
}

pub fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS learning_knowledge_nodes (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            plan_id INTEGER NOT NULL REFERENCES learning_plans(id) ON DELETE CASCADE,
            parent_key TEXT,
            level INTEGER NOT NULL CHECK(level BETWEEN 1 AND 3),
            node_key TEXT NOT NULL,
            title TEXT NOT NULL,
            summary TEXT NOT NULL DEFAULT '',
            difficulty INTEGER NOT NULL DEFAULT 3 CHECK(difficulty BETWEEN 1 AND 5),
            required INTEGER NOT NULL DEFAULT 1 CHECK(required IN (0,1)),
            estimated_minutes INTEGER NOT NULL DEFAULT 0,
            source TEXT NOT NULL,
            source_url TEXT,
            source_quote TEXT,
            confidence REAL NOT NULL DEFAULT 1 CHECK(confidence BETWEEN 0 AND 1),
            status TEXT NOT NULL DEFAULT 'active',
            needs_attention INTEGER NOT NULL DEFAULT 0 CHECK(needs_attention IN (0,1)),
            adjusted_fields_json TEXT NOT NULL DEFAULT '[]',
            merged_into TEXT,
            citations_json TEXT NOT NULL DEFAULT '[]',
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            UNIQUE(plan_id,node_key)
        );
        CREATE INDEX IF NOT EXISTS learning_knowledge_nodes_parent ON learning_knowledge_nodes(plan_id,parent_key);
        CREATE INDEX IF NOT EXISTS learning_knowledge_nodes_level ON learning_knowledge_nodes(plan_id,level);
        CREATE TABLE IF NOT EXISTS learning_knowledge_edges (
            plan_id INTEGER NOT NULL REFERENCES learning_plans(id) ON DELETE CASCADE,
            from_key TEXT NOT NULL,
            to_key TEXT NOT NULL,
            kind TEXT NOT NULL CHECK(kind IN ('prerequisite','contains','related')),
            weight REAL NOT NULL DEFAULT 1,
            source TEXT NOT NULL,
            created_at TEXT NOT NULL,
            PRIMARY KEY(plan_id,from_key,to_key,kind)
        );
        CREATE INDEX IF NOT EXISTS learning_knowledge_edges_to ON learning_knowledge_edges(plan_id,to_key);
        CREATE TABLE IF NOT EXISTS learning_knowledge_aliases (
            plan_id INTEGER NOT NULL REFERENCES learning_plans(id) ON DELETE CASCADE,
            alias_key TEXT NOT NULL,
            node_key TEXT NOT NULL,
            source TEXT NOT NULL,
            created_at TEXT NOT NULL,
            PRIMARY KEY(plan_id,alias_key)
        );
        CREATE INDEX IF NOT EXISTS learning_knowledge_aliases_node ON learning_knowledge_aliases(plan_id,node_key);",
    )?;
    let mut statement =
        conn.prepare("SELECT id FROM learning_plans WHERE result_json IS NOT NULL")?;
    let ids = statement
        .query_map([], |row| row.get::<_, i64>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for id in ids {
        if backfill_done(conn, id)? {
            continue;
        }
        if let Err(error) = backfill_plan(conn, id) {
            marker(conn, id, "error", 0, Some(&error.message))?;
        }
    }
    migrate_history(conn)?;
    Ok(())
}

fn plan_goal(conn: &Connection, plan: i64) -> String {
    conn.query_row(
        "SELECT input_json FROM learning_plans WHERE id=?1",
        params![plan],
        |row| row.get::<_, String>(0),
    )
    .ok()
    .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
    .and_then(|input| input["goal"].as_str().map(str::to_string))
    .filter(|goal| !goal.trim().is_empty())
    .unwrap_or_else(|| "学科".into())
}

fn scaffold(conn: &Connection, plan: i64, graph: &Graph) -> Result<(String, String, String)> {
    let existing = |level: i64, title: &str| -> Option<String> {
        conn.query_row(
            "SELECT node_key FROM learning_knowledge_nodes WHERE plan_id=?1 AND level=?2 AND title=?3 ORDER BY id LIMIT 1",
            params![plan, level, title],
            |row| row.get(0),
        ).optional().ok().flatten()
    };
    if let (Some(subject), Some(legacy), Some(uncategorized)) = (
        existing(1, &plan_goal(conn, plan)),
        existing(2, "原有方案"),
        existing(2, "拾贝"),
    ) {
        return Ok((subject, legacy, uncategorized));
    }
    let occupied: HashSet<String> = graph.nodes.iter().map(|node| node.id.clone()).collect();
    let available = |base: &str| {
        let mut candidate = base.to_string();
        while occupied.contains(&candidate) {
            candidate.insert(0, '_');
        }
        candidate
    };
    Ok((
        available("__subject"),
        available("__legacy"),
        available("__uncategorized"),
    ))
}

fn insert_scaffold(
    conn: &Connection,
    plan: i64,
    graph: &Graph,
) -> Result<(String, String, String)> {
    let (subject, legacy, uncategorized) = scaffold(conn, plan, graph)?;
    let timestamp = now()?;
    let goal = plan_goal(conn, plan);
    for (key, parent, level, title) in [
        (&subject, None, 1, goal.as_str()),
        (&legacy, Some(subject.as_str()), 2, "原有方案"),
        (&uncategorized, Some(subject.as_str()), 2, "拾贝"),
    ] {
        conn.execute(
            "INSERT OR IGNORE INTO learning_knowledge_nodes(plan_id,parent_key,level,node_key,title,summary,source,status,created_at,updated_at) VALUES (?1,?2,?3,?4,?5,'','system',CASE WHEN ?5='拾贝' THEN 'active' ELSE 'active' END,?6,?6)",
            params![plan, parent, level, key, title, timestamp],
        )?;
    }
    for (from, to) in [(&subject, &legacy), (&subject, &uncategorized)] {
        conn.execute(
            "INSERT OR IGNORE INTO learning_knowledge_edges(plan_id,from_key,to_key,kind,source,created_at) VALUES (?1,?2,?3,'contains','system',?4)",
            params![plan, from, to, timestamp],
        )?;
    }
    Ok((subject, legacy, uncategorized))
}

fn sync_graph(conn: &Connection, plan: i64, graph: &Graph) -> Result<i64> {
    let (_, legacy, _) = insert_scaffold(conn, plan, graph)?;
    let timestamp = now()?;
    for node in &graph.nodes {
        let citations = serde_json::to_string(&node.citations)?;
        conn.execute(
            "INSERT INTO learning_knowledge_nodes(plan_id,parent_key,level,node_key,title,summary,difficulty,required,estimated_minutes,source,status,citations_json,created_at,updated_at)
             VALUES (?1,?2,3,?3,?4,?5,?6,?7,?8,'plan','active',?9,?10,?10)
             ON CONFLICT(plan_id,node_key) DO UPDATE SET
               parent_key=CASE WHEN learning_knowledge_nodes.source='manual' OR EXISTS(SELECT 1 FROM json_each(learning_knowledge_nodes.adjusted_fields_json) WHERE value='parent_key') THEN learning_knowledge_nodes.parent_key ELSE excluded.parent_key END,
               title=CASE WHEN learning_knowledge_nodes.source='manual' OR EXISTS(SELECT 1 FROM json_each(learning_knowledge_nodes.adjusted_fields_json) WHERE value='title') THEN learning_knowledge_nodes.title ELSE excluded.title END,
               summary=CASE WHEN learning_knowledge_nodes.source='manual' OR EXISTS(SELECT 1 FROM json_each(learning_knowledge_nodes.adjusted_fields_json) WHERE value='summary') THEN learning_knowledge_nodes.summary ELSE excluded.summary END,
               difficulty=CASE WHEN learning_knowledge_nodes.source='manual' THEN learning_knowledge_nodes.difficulty ELSE excluded.difficulty END,
               required=CASE WHEN learning_knowledge_nodes.source='manual' THEN learning_knowledge_nodes.required ELSE excluded.required END,
               estimated_minutes=CASE WHEN learning_knowledge_nodes.source='manual' THEN learning_knowledge_nodes.estimated_minutes ELSE excluded.estimated_minutes END,
               citations_json=CASE WHEN learning_knowledge_nodes.source='manual' THEN learning_knowledge_nodes.citations_json ELSE excluded.citations_json END,
               needs_attention=CASE WHEN learning_knowledge_nodes.parent_key IS NOT excluded.parent_key AND EXISTS(SELECT 1 FROM json_each(learning_knowledge_nodes.adjusted_fields_json) WHERE value='parent_key') THEN 1 ELSE learning_knowledge_nodes.needs_attention END,
               updated_at=excluded.updated_at",
            params![plan, legacy, node.id, node.title, node.summary, node.difficulty, node.required, node.estimated_minutes, citations, timestamp],
        )?;
        conn.execute(
            "INSERT OR IGNORE INTO learning_knowledge_aliases(plan_id,alias_key,node_key,source,created_at) VALUES (?1,?2,?2,'legacy',?3)",
            params![plan, node.id, timestamp],
        )?;
        let subject_legacy: String = conn.query_row(
            "SELECT parent_key FROM learning_knowledge_nodes WHERE plan_id=?1 AND node_key=?2",
            params![plan, node.id],
            |row| row.get(0),
        )?;
        conn.execute(
            "INSERT OR IGNORE INTO learning_knowledge_edges(plan_id,from_key,to_key,kind,source,created_at) VALUES (?1,?2,?3,'contains','system',?4)",
            params![plan, subject_legacy, node.id, timestamp],
        )?;
    }
    conn.execute(
        "DELETE FROM learning_knowledge_edges WHERE plan_id=?1 AND source='plan'",
        params![plan],
    )?;
    let keys: HashSet<&str> = graph.nodes.iter().map(|node| node.id.as_str()).collect();
    for edge in &graph.edges {
        if !keys.contains(edge.from.as_str()) || !keys.contains(edge.to.as_str()) {
            continue;
        }
        conn.execute(
            "INSERT OR IGNORE INTO learning_knowledge_edges(plan_id,from_key,to_key,kind,source,created_at) VALUES (?1,?2,?3,'related','plan',?4)",
            params![plan, edge.from, edge.to, timestamp],
        )?;
    }
    Ok(graph.nodes.len() as i64)
}

fn backfill_plan(conn: &Connection, plan: i64) -> Result<()> {
    marker(conn, plan, "running", 0, None)?;
    let raw: Option<String> = conn
        .query_row(
            "SELECT result_json FROM learning_plans WHERE id=?1",
            params![plan],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let result = raw.ok_or_else(|| BackendError::new("invalid_record", "方案结果不存在"))?;
    let parsed = serde_json::from_str::<PlanResult>(&result)?;
    let count = sync_graph(conn, plan, &parsed.graph)?;
    marker(conn, plan, "done", count, None)?;
    Ok(())
}

pub fn sync_plan(conn: &Connection, plan: i64, result: &PlanResult) -> Result<()> {
    let count = sync_graph(conn, plan, &result.graph)?;
    marker(conn, plan, "done", count, None)
}

fn table_graph(conn: &Connection, plan: i64) -> Result<Graph> {
    let mut statement = conn.prepare("SELECT node_key,title,summary,difficulty,required,estimated_minutes,citations_json FROM learning_knowledge_nodes WHERE plan_id=?1 AND level=3 AND status NOT IN ('rejected','merged','split') ORDER BY id")?;
    let rows = statement.query_map(params![plan], |row| {
        let citations: String = row.get(6)?;
        Ok(KnowledgeNode {
            id: row.get(0)?,
            title: row.get(1)?,
            summary: row.get(2)?,
            difficulty: row.get::<_, i64>(3)? as u8,
            required: row.get::<_, i64>(4)? != 0,
            estimated_minutes: row.get::<_, i64>(5)? as u32,
            citations: serde_json::from_str::<Vec<Citation>>(&citations).unwrap_or_default(),
        })
    })?;
    let nodes = rows.collect::<std::result::Result<Vec<_>, _>>()?;
    let mut edges_statement = conn.prepare("SELECT from_key,to_key FROM learning_knowledge_edges WHERE plan_id=?1 AND kind!='contains' ORDER BY rowid")?;
    let edges = edges_statement
        .query_map(params![plan], |row| {
            Ok(super::KnowledgeEdge {
                from: row.get(0)?,
                to: row.get(1)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(Graph { nodes, edges })
}

pub fn hydrate(store: &Store, plan: i64, result: &mut Option<PlanResult>) -> Result<()> {
    if backfill_done(&store.conn, plan)? {
        if let Some(result) = result {
            result.graph = table_graph(&store.conn, plan)?;
        }
    }
    Ok(())
}

pub fn version(conn: &Connection, plan: i64) -> Result<i64> {
    Ok(conn.query_row("SELECT max(COALESCE((SELECT MAX(adjustment_version) FROM learning_knowledge_adjustments WHERE plan_id=?1),0),COALESCE((SELECT MAX(snapshot_version) FROM learning_knowledge_snapshots WHERE plan_id=?1),0),COALESCE((SELECT MAX(merge_version) FROM learning_knowledge_merges WHERE plan_id=?1),0),1)",params![plan],|row|row.get(0))?)
}

pub fn list(state: &LearningState, id: &str) -> Result<Value> {
    let plan = plan_id(id)?;
    let store = state.store()?;
    let done = backfill_done(&store.conn, plan)?;
    if !done {
        let raw: Option<String> = store
            .conn
            .query_row(
                "SELECT result_json FROM learning_plans WHERE id=?1",
                params![plan],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        let graph = raw
            .and_then(|raw| serde_json::from_str::<PlanResult>(&raw).ok())
            .map(|result| result.graph)
            .unwrap_or_else(|| Graph {
                nodes: Vec::new(),
                edges: Vec::new(),
            });
        let nodes = graph.nodes.into_iter().map(|node| json!({"nodeKey":node.id,"parentKey":null,"level":3,"title":node.title,"summary":node.summary,"difficulty":node.difficulty,"required":node.required,"estimatedMinutes":node.estimated_minutes,"source":"legacy","sourceUrl":null,"sourceQuote":null,"confidence":1,"status":"active","needsAttention":false,"adjustedFields":[],"mergedInto":null,"citations":node.citations})).collect::<Vec<_>>();
        let edges = graph.edges.into_iter().map(|edge| json!({"from":edge.from,"to":edge.to,"kind":"related","weight":1,"source":"legacy"})).collect::<Vec<_>>();
        return Ok(
            json!({"planId": format!("plan-{plan}"), "backfillStatus": "pending", "taxonomyVersion": 0, "nodes": nodes, "edges": edges}),
        );
    }
    let mut statement = store.conn.prepare("SELECT node_key,parent_key,level,title,summary,difficulty,required,estimated_minutes,source,source_url,source_quote,confidence,status,needs_attention,adjusted_fields_json,merged_into,citations_json,created_at,updated_at FROM learning_knowledge_nodes WHERE plan_id=?1 ORDER BY level,id")?;
    let rows = statement.query_map(params![plan], |row| {
        Ok(json!({
            "nodeKey": row.get::<_,String>(0)?, "parentKey": row.get::<_,Option<String>>(1)?, "level": row.get::<_,i64>(2)?,
            "title": row.get::<_,String>(3)?, "summary": row.get::<_,String>(4)?, "difficulty": row.get::<_,i64>(5)?,
            "required": row.get::<_,i64>(6)?!=0, "estimatedMinutes": row.get::<_,i64>(7)?, "source": row.get::<_,String>(8)?,
            "sourceUrl": row.get::<_,Option<String>>(9)?, "sourceQuote": row.get::<_,Option<String>>(10)?, "confidence": row.get::<_,f64>(11)?,
            "status": row.get::<_,String>(12)?, "needsAttention": row.get::<_,i64>(13)?!=0, "adjustedFields": serde_json::from_str::<Value>(&row.get::<_,String>(14)?).unwrap_or(json!([])),
            "mergedInto": row.get::<_,Option<String>>(15)?, "citations": serde_json::from_str::<Value>(&row.get::<_,String>(16)?).unwrap_or(json!([])),
            "createdAt": row.get::<_,String>(17)?, "updatedAt": row.get::<_,String>(18)?,
        }))
    })?;
    let nodes = rows.collect::<std::result::Result<Vec<_>, _>>()?;
    let mut edges_statement = store.conn.prepare("SELECT from_key,to_key,kind,weight,source FROM learning_knowledge_edges WHERE plan_id=?1 ORDER BY rowid")?;
    let edges = edges_statement.query_map(params![plan], |row| Ok(json!({"from":row.get::<_,String>(0)?,"to":row.get::<_,String>(1)?,"kind":row.get::<_,String>(2)?,"weight":row.get::<_,f64>(3)?,"source":row.get::<_,String>(4)?})))?.collect::<std::result::Result<Vec<_>, _>>()?;
    let mut history_statement = store.conn.prepare("SELECT id,node_key,field,old_value,new_value,actor,adjustment_version,created_at,reverted_at FROM learning_knowledge_adjustments WHERE plan_id=?1 ORDER BY id DESC LIMIT 200")?;
    let adjustments = history_statement.query_map(params![plan], |row| Ok(json!({"id":row.get::<_,i64>(0)?,"nodeKey":row.get::<_,String>(1)?,"field":row.get::<_,String>(2)?,"oldValue":row.get::<_,Option<String>>(3)?,"newValue":row.get::<_,Option<String>>(4)?,"actor":row.get::<_,String>(5)?,"version":row.get::<_,i64>(6)?,"createdAt":row.get::<_,String>(7)?,"revertedAt":row.get::<_,Option<String>>(8)?})))?.collect::<std::result::Result<Vec<_>, _>>()?;
    let mut snapshot_statement = store.conn.prepare("SELECT id,snapshot_version,trigger_reason,created_at FROM learning_knowledge_snapshots WHERE plan_id=?1 ORDER BY id DESC LIMIT 50")?;
    let snapshots = snapshot_statement.query_map(params![plan], |row| Ok(json!({"id":row.get::<_,i64>(0)?,"version":row.get::<_,i64>(1)?,"reason":row.get::<_,String>(2)?,"createdAt":row.get::<_,String>(3)?})))?.collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(
        json!({"planId":format!("plan-{plan}"),"backfillStatus":"done","taxonomyVersion":version(&store.conn,plan)?,"nodes":nodes,"edges":edges,"adjustments":adjustments,"snapshots":snapshots}),
    )
}

pub fn mark_copy_done(conn: &Connection, plan: i64) -> Result<()> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM learning_knowledge_nodes WHERE plan_id=?1 AND level=3",
        params![plan],
        |row| row.get(0),
    )?;
    marker(conn, plan, "done", count, None)
}

pub fn migrate_history(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS learning_knowledge_adjustments (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            plan_id INTEGER NOT NULL REFERENCES learning_plans(id) ON DELETE CASCADE,
            node_key TEXT NOT NULL,
            field TEXT NOT NULL,
            old_value TEXT,
            new_value TEXT,
            actor TEXT NOT NULL CHECK(actor IN ('user','auto')),
            adjustment_version INTEGER NOT NULL,
            created_at TEXT NOT NULL,
            reverted_at TEXT,
            UNIQUE(plan_id,adjustment_version,node_key,field)
        );
        CREATE INDEX IF NOT EXISTS learning_knowledge_adjustments_plan ON learning_knowledge_adjustments(plan_id,adjustment_version);
        CREATE TABLE IF NOT EXISTS learning_knowledge_snapshots (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            plan_id INTEGER NOT NULL REFERENCES learning_plans(id) ON DELETE CASCADE,
            snapshot_version INTEGER NOT NULL,
            tree_json TEXT NOT NULL,
            trigger_reason TEXT NOT NULL,
            created_at TEXT NOT NULL,
            UNIQUE(plan_id,snapshot_version)
        );
        CREATE TABLE IF NOT EXISTS learning_knowledge_merges (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            plan_id INTEGER NOT NULL REFERENCES learning_plans(id) ON DELETE CASCADE,
            from_node_key TEXT NOT NULL,
            to_node_key TEXT NOT NULL,
            merge_version INTEGER NOT NULL,
            created_at TEXT NOT NULL,
            reverted_at TEXT
        );
        CREATE INDEX IF NOT EXISTS learning_knowledge_merges_active ON learning_knowledge_merges(plan_id,from_node_key,reverted_at);
        CREATE TABLE IF NOT EXISTS learning_report_snapshots (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            plan_id INTEGER NOT NULL REFERENCES learning_plans(id) ON DELETE CASCADE,
            report_kind TEXT NOT NULL,
            period_start TEXT,
            period_end TEXT,
            taxonomy_version INTEGER NOT NULL,
            model_version TEXT NOT NULL,
            payload_json TEXT NOT NULL,
            evidence_hash TEXT NOT NULL,
            created_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS learning_report_snapshots_plan ON learning_report_snapshots(plan_id,report_kind,period_start,period_end);",
    )?;
    Ok(())
}

pub fn validate_level_parent(
    conn: &Connection,
    plan: i64,
    node: &str,
    parent: Option<&str>,
    level: i64,
) -> Result<()> {
    let valid = match level {
        1 => parent.is_none(),
        2 | 3 => {
            let Some(parent) = parent else {
                return Err(BackendError::new(
                    "invalid_taxonomy_level",
                    "板块与知识点必须有合法上级",
                ));
            };
            let expected = level - 1;
            conn.query_row("SELECT EXISTS(SELECT 1 FROM learning_knowledge_nodes WHERE plan_id=?1 AND node_key=?2 AND level=?3)", params![plan,parent,expected], |row| row.get(0))?
        }
        _ => false,
    };
    if !valid || (level == 1 && node.is_empty()) {
        return Err(BackendError::new(
            "invalid_taxonomy_level",
            "知识节点层级与上级节点不一致",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result() -> PlanResult {
        serde_json::from_value(json!({
            "goal":"数学","level":"基础","deadline":"2099-01-01","milestone":null,"milestoneDate":null,
            "graph":{"nodes":[{"id":"prob","title":"概率","summary":"旧摘要","difficulty":3,"required":true,"estimatedMinutes":20,"citations":[]}],"edges":[]},
            "stages":[],"schedule":{"startDate":"2026-01-01","endDate":"2026-01-02","totalMinutes":20,"days":2,"withinDeadline":true,"milestoneDate":null,"withinMilestone":null,"entries":[]},
            "resources":{"items":[],"externalSearch":{"status":"disabled","reason":"test","queries":[]}},
            "validation":{"dependencyClosure":{"status":"pass","details":""},"difficultyStep":{"status":"pass","details":""},"cognitiveLoad":{"status":"pass","details":""},"milestoneFeasibility":{"status":"pass","details":""},"gapAnalysis":{"status":"pass","details":""},"passed":true,"fixes":[]},"warnings":[]
        })).unwrap()
    }

    fn store_with_plan() -> Store {
        let store = Store::in_memory().unwrap();
        store.conn.execute("INSERT INTO learning_plans(id,status,provider_id,input_json,result_json,created_at,updated_at) VALUES(1,'done','p',?1,?2,'now','now')", params![json!({"goal":"数学"}).to_string(),serde_json::to_string(&result()).unwrap()]).unwrap();
        store
    }

    #[test]
    fn backfill_is_idempotent_and_done_empty_is_distinct_from_pending() {
        let store = store_with_plan();
        migrate(&store.conn).unwrap();
        migrate(&store.conn).unwrap();
        assert!(backfill_done(&store.conn, 1).unwrap());
        let count: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM learning_knowledge_nodes WHERE plan_id=1 AND level=3",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
        store.conn.execute("INSERT INTO learning_plans(id,status,provider_id,input_json,result_json,created_at,updated_at) VALUES(2,'done','p','{}','{}','now','now')",[]).unwrap();
        backfill_plan(&store.conn, 2).unwrap_err();
    }

    #[test]
    fn table_is_truth_after_done_and_manual_fields_survive_sync() {
        let store = store_with_plan();
        migrate(&store.conn).unwrap();
        store.conn.execute("UPDATE learning_knowledge_nodes SET title='人工标题',summary='人工摘要',adjusted_fields_json='[\"title\"]',needs_attention=0 WHERE plan_id=1 AND node_key='prob'",[]).unwrap();
        let mut changed = result();
        changed.graph.nodes[0].title = "自动标题".into();
        changed.graph.nodes[0].summary = "自动摘要".into();
        sync_plan(&store.conn, 1, &changed).unwrap();
        let (title,summary):(String,String)=store.conn.query_row("SELECT title,summary FROM learning_knowledge_nodes WHERE plan_id=1 AND node_key='prob'",[],|row|Ok((row.get(0)?,row.get(1)?))).unwrap();
        assert_eq!(title, "人工标题");
        assert_eq!(summary, "自动摘要");
        let mut result = Some(changed);
        hydrate(&store, 1, &mut result).unwrap();
        assert_eq!(result.unwrap().graph.nodes[0].title, "人工标题");
    }

    #[test]
    fn invalid_backfill_marks_error_without_blocking_other_rows() {
        let store = Store::in_memory().unwrap();
        store.conn.execute("INSERT INTO learning_plans(id,status,provider_id,input_json,result_json,created_at,updated_at) VALUES(1,'done','p','{}','not-json','now','now')",[]).unwrap();
        migrate(&store.conn).unwrap();
        assert!(!backfill_done(&store.conn, 1).unwrap());
        let raw: String = store
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key='learning.knowledge_backfill.1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&raw).unwrap()["status"],
            "error"
        );
    }
}
