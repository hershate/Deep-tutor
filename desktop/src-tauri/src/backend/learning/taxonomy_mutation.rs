use super::taxonomy_actions::{ensure_snapshot, record_adjustment, valid_key};
use super::{plan_id, LearningState};
use crate::backend::commands::emit;
use crate::backend::error::{BackendError, Result};
use crate::backend::store::Store;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashSet;
use tauri::{AppHandle, Runtime};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

fn now() -> Result<String> {
    Ok(OffsetDateTime::now_utc().format(&Rfc3339)?)
}

fn source_parent(conn: &rusqlite::Connection, plan: i64, key: &str) -> Result<Option<String>> {
    conn.query_row("SELECT parent_key FROM learning_knowledge_nodes WHERE plan_id=?1 AND node_key=?2 AND level=3 AND status='active'",params![plan,key],|row|row.get(0)).optional()?.ok_or_else(||BackendError::new("not_found","源知识节点不存在、已合并或已拆分"))
}

pub fn merge_nodes<R: Runtime>(
    app: &AppHandle<R>,
    state: &LearningState,
    id: &str,
    from_keys: Vec<String>,
    to_key: &str,
    to_title: Option<String>,
) -> Result<Value> {
    let plan = plan_id(id)?;
    let sources: HashSet<String> = from_keys.iter().cloned().collect();
    if sources.len() < 2 || sources.contains(to_key) || !valid_key(to_key) {
        return Err(BackendError::new(
            "invalid_node_merge",
            "合并至少需要两个不同的源节点，目标 key 必须有效且不能是源节点",
        ));
    }
    let title = to_title.unwrap_or_else(|| to_key.to_string());
    if title.trim().is_empty() || title.len() > 500 {
        return Err(BackendError::new(
            "invalid_node_merge",
            "合并后的标题不能为空或超过 500 字节",
        ));
    }
    let store = state.store()?;
    let tx = store.conn.unchecked_transaction()?;
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM learning_knowledge_nodes WHERE plan_id=?1 AND node_key=?2)",
        params![plan, to_key],
        |row| row.get(0),
    )?;
    if exists {
        return Err(BackendError::new(
            "invalid_node_merge",
            "目标 key 已存在，请选择新的合并节点",
        ));
    }
    let first = from_keys
        .first()
        .ok_or_else(|| BackendError::new("invalid_node_merge", "缺少源节点"))?;
    let parent = source_parent(&tx, plan, first)?;
    for key in &sources {
        source_parent(&tx, plan, key)?;
    }
    ensure_snapshot(&tx, plan, "before_merge")?;
    let timestamp = now()?;
    tx.execute("INSERT INTO learning_knowledge_nodes(plan_id,parent_key,level,node_key,title,source,created_at,updated_at) VALUES (?1,?2,3,?3,?4,'manual',?5,?5)",params![plan,parent,to_key,title,timestamp])?;
    tx.execute("INSERT INTO learning_knowledge_edges(plan_id,from_key,to_key,kind,source,created_at) SELECT ?1,?2,?3,'contains','manual',?4 WHERE ?2 IS NOT NULL",params![plan,parent,to_key,timestamp])?;
    let source_json = serde_json::to_string(&sources)?;
    let mut statement=tx.prepare("SELECT DISTINCT item_id FROM practice_bank_item_nodes WHERE target_plan_id=?1 AND node_key IN (SELECT value FROM json_each(?2))")?;
    let items = statement
        .query_map(params![plan, source_json], |row| row.get::<_, i64>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    for item in items {
        tx.execute("INSERT INTO practice_bank_item_nodes(item_id,target_plan_id,node_key,weight,raw_weight,weight_basis,rank,role,provisional,relation_source,relation_verified,created_at) SELECT item_id,target_plan_id,?1,SUM(weight),SUM(raw_weight),'normalized',MIN(rank),'core',0,'manual',1,?2 FROM practice_bank_item_nodes WHERE item_id=?3 AND target_plan_id=?4 AND node_key IN (SELECT value FROM json_each(?5)) GROUP BY item_id,target_plan_id ON CONFLICT(item_id,target_plan_id,node_key) DO UPDATE SET weight=weight+excluded.weight,raw_weight=raw_weight+excluded.raw_weight,weight_basis='normalized',relation_source='manual',relation_verified=1,provisional=0",params![to_key,timestamp,item,plan,source_json])?;
        tx.execute("DELETE FROM practice_bank_item_nodes WHERE item_id=?1 AND target_plan_id=?2 AND node_key IN (SELECT value FROM json_each(?3))",params![item,plan,source_json])?;
        tx.execute("UPDATE practice_bank_item_nodes SET weight=weight/(SELECT SUM(weight) FROM practice_bank_item_nodes WHERE item_id=?1) WHERE item_id=?1",params![item])?;
    }
    let version: i64 = tx.query_row(
        "SELECT COALESCE(MAX(merge_version),0)+1 FROM learning_knowledge_merges WHERE plan_id=?1",
        params![plan],
        |row| row.get(0),
    )?;
    for key in &sources {
        tx.execute("UPDATE learning_knowledge_nodes SET status='merged',merged_into=?1,updated_at=?2 WHERE plan_id=?3 AND node_key=?4",params![to_key,timestamp,plan,key])?;
        tx.execute("INSERT INTO learning_knowledge_merges(plan_id,from_node_key,to_node_key,merge_version,created_at) VALUES (?1,?2,?3,?4,?5)",params![plan,key,to_key,version,timestamp])?;
    }
    record_adjustment(
        &tx,
        plan,
        to_key,
        "merge",
        json!(sources),
        json!({"to":to_key,"title":title}),
        &timestamp,
    )?;
    let event = Store::event(
        &tx,
        "taxonomy.nodes_merged",
        json!({"planId":format!("plan-{plan}"),"from":sources,"to":to_key}),
    )?;
    tx.commit()?;
    emit(app, &event);
    super::taxonomy::list(state, id)
}

pub fn split_node<R: Runtime>(
    app: &AppHandle<R>,
    state: &LearningState,
    id: &str,
    node_key: &str,
    children: Vec<Value>,
) -> Result<Value> {
    let plan = plan_id(id)?;
    if !(2..=8).contains(&children.len()) {
        return Err(BackendError::new(
            "invalid_node_split",
            "拆分需要 2–8 个目标知识点",
        ));
    }
    let mut keys = HashSet::new();
    let distribute = children
        .iter()
        .any(|child| child["weight"].as_f64().is_some_and(|weight| weight > 0.0));
    let weight_sum: f64 = children
        .iter()
        .map(|child| child["weight"].as_f64().unwrap_or(0.0))
        .sum();
    if distribute
        && (!weight_sum.is_finite()
            || weight_sum <= 0.0
            || children.iter().any(|child| {
                child["weight"]
                    .as_f64()
                    .is_none_or(|weight| !weight.is_finite() || weight <= 0.0)
            }))
    {
        return Err(BackendError::new(
            "invalid_node_split",
            "拆分分配时每个新节点都必须有正的有限权重",
        ));
    }
    for child in &children {
        let key = child["nodeKey"].as_str().unwrap_or("");
        let title = child["title"].as_str().unwrap_or("").trim();
        if !valid_key(key)
            || title.is_empty()
            || title.len() > 500
            || key == node_key
            || !keys.insert(key.to_string())
        {
            return Err(BackendError::new(
                "invalid_node_split",
                "拆分目标 key 重复或无效，或者标题无效",
            ));
        }
    }
    let store = state.store()?;
    let tx = store.conn.unchecked_transaction()?;
    let parent = source_parent(&tx, plan, node_key)?;
    for key in &keys {
        let occupied:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM learning_knowledge_nodes WHERE plan_id=?1 AND node_key=?2)",params![plan,key],|row|row.get(0))?;
        if occupied {
            return Err(BackendError::new(
                "invalid_node_split",
                "拆分目标 key 已存在",
            ));
        }
    }
    ensure_snapshot(&tx, plan, "before_split")?;
    let timestamp = now()?;
    for child in &children {
        let key = child["nodeKey"].as_str().expect("已校验");
        let title = child["title"].as_str().expect("已校验").trim();
        tx.execute("INSERT INTO learning_knowledge_nodes(plan_id,parent_key,level,node_key,title,source,status,created_at,updated_at) VALUES (?1,?2,3,?3,?4,'manual','active',?5,?5)",params![plan,parent,key,title,timestamp])?;
        tx.execute("INSERT INTO learning_knowledge_edges(plan_id,from_key,to_key,kind,source,created_at) SELECT ?1,?2,?3,'contains','manual',?4 WHERE ?2 IS NOT NULL",params![plan,parent,key,timestamp])?;
    }
    if distribute {
        let mut items=tx.prepare("SELECT DISTINCT item_id FROM practice_bank_item_nodes WHERE target_plan_id=?1 AND node_key=?2")?;
        let ids = items
            .query_map(params![plan, node_key], |row| row.get::<_, i64>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(items);
        for item in ids {
            for (index, child) in children.iter().enumerate() {
                let key = child["nodeKey"].as_str().expect("已校验");
                let share = child["weight"].as_f64().expect("已校验") / weight_sum;
                tx.execute("INSERT INTO practice_bank_item_nodes(item_id,target_plan_id,node_key,weight,raw_weight,weight_basis,rank,role,provisional,relation_source,relation_confidence,relation_evidence_json,relation_verified,created_at) SELECT item_id,target_plan_id,?1,weight*?2,raw_weight*?2,'split_normalized',rank*100+?3,role,0,'manual',NULL,relation_evidence_json,1,?4 FROM practice_bank_item_nodes WHERE item_id=?5 AND target_plan_id=?6 AND node_key=?7",params![key,share,index as i64,timestamp,item,plan,node_key])?;
            }
            tx.execute("DELETE FROM practice_bank_item_nodes WHERE item_id=?1 AND target_plan_id=?2 AND node_key=?3",params![item,plan,node_key])?;
        }
    } else {
        tx.execute("UPDATE practice_bank_item_nodes SET provisional=1 WHERE target_plan_id=?1 AND node_key=?2",params![plan,node_key])?;
    }
    tx.execute("UPDATE learning_knowledge_nodes SET status='split',updated_at=?1 WHERE plan_id=?2 AND node_key=?3",params![timestamp,plan,node_key])?;
    record_adjustment(
        &tx,
        plan,
        node_key,
        "split",
        json!(node_key),
        json!({"children":keys,"distributed":distribute}),
        &timestamp,
    )?;
    let event = Store::event(
        &tx,
        "taxonomy.node_split",
        json!({"planId":format!("plan-{plan}"),"nodeKey":node_key,"children":keys,"distributed":distribute}),
    )?;
    tx.commit()?;
    emit(app, &event);
    super::taxonomy::list(state, id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::learning::taxonomy_actions::{adjust, rollback};

    pub(super) fn fixture() -> (LearningState, tauri::App<tauri::test::MockRuntime>) {
        let state = LearningState::for_tests().unwrap();
        let store = state.store().unwrap();
        store.conn.execute("INSERT INTO learning_plans(id,status,provider_id,input_json,created_at,updated_at) VALUES(1,'done','p','{\"goal\":\"数学\"}','now','now'),(2,'done','p','{\"goal\":\"物理\"}','now','now')",[]).unwrap();
        store.conn.execute("INSERT INTO learning_knowledge_nodes(plan_id,parent_key,level,node_key,title,source,created_at,updated_at) VALUES(1,NULL,1,'subject','数学','system','now','now'),(1,'subject',2,'section','代数','system','now','now'),(1,'subject',2,'other','几何','system','now','now'),(1,'section',3,'a','方程','plan','now','now'),(1,'section',3,'b','函数','plan','now','now'),(2,NULL,1,'subject','物理','system','now','now'),(2,'subject',2,'other','力学','system','now','now'),(2,'other',3,'other-node','运动','plan','now','now')",[]).unwrap();
        for plan in [1, 2] {
            super::super::taxonomy::mark_copy_done(&store.conn, plan).unwrap();
        }
        store.conn.execute("INSERT INTO practice_bank_items(id,plan_id,subject,stage,kind,prompt,source_type,normalized_hash,created_at,updated_at) VALUES(1,1,'数学','高中','fill','1+1=?','manual','a','now','now'),(2,1,'数学','高中','fill','2+2=?','manual','b','now','now')",[]).unwrap();
        store.conn.execute("INSERT INTO practice_bank_item_nodes(item_id,target_plan_id,node_key,weight,raw_weight,weight_basis,rank,role,relation_source,relation_verified,created_at) VALUES(1,1,'a',0.6,0.6,'manual',1,'core','manual',1,'now'),(1,1,'b',0.4,0.4,'manual',2,'support','manual',1,'now'),(2,2,'other-node',1,1,'manual',1,'core','manual',1,'now')",[]).unwrap();
        store.conn.execute("INSERT INTO learning_node_evidence(plan_id,node_id,kind,score,max_score,details_json,created_at) VALUES(1,'a','practice.objective',1,1,'{\"immutable\":true}','now')",[]).unwrap();
        (state, tauri::test::mock_app())
    }

    #[test]
    fn merge_split_and_rollback_restore_current_relations_not_evidence() {
        let (state, app) = fixture();
        merge_nodes(
            app.handle(),
            &state,
            "plan-1",
            vec!["a".into(), "b".into()],
            "combined",
            Some("方程与函数".into()),
        )
        .unwrap();
        let store = state.store().unwrap();
        let weight:f64=store.conn.query_row("SELECT weight FROM practice_bank_item_nodes WHERE item_id=1 AND node_key='combined'",[],|row|row.get(0)).unwrap();
        assert!((weight - 1.0).abs() < 1e-9);
        let snapshot: i64 = store
            .conn
            .query_row(
                "SELECT id FROM learning_knowledge_snapshots WHERE plan_id=1 ORDER BY id LIMIT 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        split_node(
            app.handle(),
            &state,
            "plan-1",
            "combined",
            vec![
                json!({"nodeKey":"left","title":"左支","weight":0.25}),
                json!({"nodeKey":"right","title":"右支","weight":0.75}),
            ],
        )
        .unwrap();
        let count:i64=store.conn.query_row("SELECT COUNT(*) FROM practice_bank_item_nodes WHERE item_id=1 AND node_key IN ('left','right')",[],|row|row.get(0)).unwrap();
        assert_eq!(count, 2);
        rollback(app.handle(), &state, "plan-1", snapshot).unwrap();
        let restored:Vec<(String,f64)>=store.conn.prepare("SELECT node_key,weight FROM practice_bank_item_nodes WHERE item_id=1 ORDER BY node_key").unwrap().query_map([],|row|Ok((row.get(0)?,row.get(1)?))).unwrap().collect::<std::result::Result<Vec<_>,_>>().unwrap();
        assert_eq!(restored, vec![("a".into(), 0.6), ("b".into(), 0.4)]);
        let evidence: String = store
            .conn
            .query_row(
                "SELECT details_json FROM learning_node_evidence WHERE node_id='a'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(evidence, "{\"immutable\":true}");
        let active:i64=store.conn.query_row("SELECT COUNT(*) FROM learning_knowledge_merges WHERE plan_id=1 AND reverted_at IS NULL",[],|row|row.get(0)).unwrap();
        assert_eq!(active, 0);
        assert!(store
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM learning_knowledge_adjustments WHERE field='merge')",
                [],
                |row| row.get::<_, bool>(0)
            )
            .unwrap());
    }

    #[test]
    fn copy_protects_external_references_and_parent_changes_cannot_cycle() {
        let (state, app) = fixture();
        let error =
            super::super::taxonomy_actions::copy_tree(app.handle(), &state, "plan-1", "plan-2")
                .unwrap_err();
        assert_eq!(error.code, "taxonomy_relation_conflict");
        let store = state.store().unwrap();
        assert!(store.conn.query_row("SELECT EXISTS(SELECT 1 FROM learning_knowledge_nodes WHERE plan_id=2 AND node_key='other-node')",[],|row|row.get::<_,bool>(0)).unwrap());
        let error = adjust(
            app.handle(),
            &state,
            "plan-1",
            "section",
            None,
            None,
            Some("other".into()),
        )
        .unwrap_err();
        assert_eq!(error.code, "invalid_taxonomy_level");
        let parent:String=store.conn.query_row("SELECT parent_key FROM learning_knowledge_nodes WHERE plan_id=1 AND node_key='section'",[],|row|row.get(0)).unwrap();
        assert_eq!(parent, "subject");
    }
}

#[cfg(test)]
mod undo_tests {
    use super::super::taxonomy_actions::{adjust, undo_adjustment};
    use super::tests::fixture;

    #[test]
    fn parent_undo_restores_edges_and_stale_undo_is_rejected() {
        let (state, app) = fixture();
        let changed = adjust(
            app.handle(),
            &state,
            "plan-1",
            "a",
            None,
            None,
            Some("other".into()),
        )
        .unwrap();
        let id = changed["adjustments"][0]["id"].as_i64().unwrap();
        undo_adjustment(app.handle(), &state, "plan-1", id).unwrap();
        let store = state.store().unwrap();
        let (parent,edge):(String,String)=store.conn.query_row("SELECT n.parent_key,e.from_key FROM learning_knowledge_nodes n JOIN learning_knowledge_edges e ON e.plan_id=n.plan_id AND e.to_key=n.node_key AND e.kind='contains' WHERE n.plan_id=1 AND n.node_key='a'",[],|row|Ok((row.get(0)?,row.get(1)?))).unwrap();
        assert_eq!((parent, edge), ("section".into(), "section".into()));
        let first = adjust(
            app.handle(),
            &state,
            "plan-1",
            "a",
            Some("第一次修改".into()),
            None,
            None,
        )
        .unwrap();
        let first_id = first["adjustments"][0]["id"].as_i64().unwrap();
        adjust(
            app.handle(),
            &state,
            "plan-1",
            "a",
            Some("第二次修改".into()),
            None,
            None,
        )
        .unwrap();
        let error = undo_adjustment(app.handle(), &state, "plan-1", first_id).unwrap_err();
        assert_eq!(error.code, "adjustment_conflict");
        let title: String = store
            .conn
            .query_row(
                "SELECT title FROM learning_knowledge_nodes WHERE plan_id=1 AND node_key='a'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(title, "第二次修改");
    }
}
