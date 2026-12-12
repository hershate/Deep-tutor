use super::PracticeState;
use crate::backend::error::{BackendError, Result};
use crate::backend::learning;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};

fn composite(plan: i64, key: &str) -> String {
    format!("{plan}:{key}")
}
fn node_status(mastery: Option<f64>) -> &'static str {
    match mastery {
        None => "untested",
        Some(value) if value >= 0.95 => "mastered",
        Some(_) => "learning",
    }
}

#[derive(Clone)]
struct Relation {
    plan: i64,
    key: String,
    weight: f64,
    raw: f64,
    basis: String,
    rank: i64,
    role: String,
    provisional: i64,
    source: String,
    confidence: Option<f64>,
    verified: i64,
    path: String,
    archived: i64,
}

fn relation(row: &rusqlite::Row<'_>) -> rusqlite::Result<Relation> {
    Ok(Relation {
        plan: row.get(0)?,
        key: row.get(1)?,
        weight: row.get(2)?,
        raw: row.get(3)?,
        basis: row.get(4)?,
        rank: row.get(5)?,
        role: row.get(6)?,
        provisional: row.get(7)?,
        source: row.get(8)?,
        confidence: row.get(9)?,
        verified: row.get(10)?,
        path: row.get(11)?,
        archived: row.get(12)?,
    })
}

fn relations(conn: &Connection, question: Option<i64>, item: Option<i64>) -> Result<Vec<Relation>> {
    let (sql, id) = if question.is_some() {
        ("SELECT target_plan_id,node_key,weight,raw_weight,weight_basis,rank,role,provisional,relation_source,relation_confidence,relation_verified,target_path_json,target_archived FROM practice_question_nodes WHERE question_id=?1 ORDER BY rank",question.or(item))
    } else {
        ("SELECT target_plan_id,node_key,weight,raw_weight,weight_basis,rank,role,provisional,relation_source,relation_confidence,relation_verified,'[]',0 FROM practice_bank_item_nodes WHERE item_id=?1 ORDER BY rank",item)
    };
    let mut statement = conn.prepare(sql)?;
    let rows = statement
        .query_map(params![id], relation)?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn question_network(
    state: &PracticeState,
    question_id: Option<i64>,
    bank_item_id: Option<i64>,
    focus_plan_id: Option<String>,
    focus_node_key: Option<String>,
    cursor: Option<i64>,
    limit: Option<i64>,
) -> Result<Value> {
    if question_id.is_some() && bank_item_id.is_some()
        || focus_plan_id.is_some() != focus_node_key.is_some()
    {
        return Err(BackendError::new(
            "invalid_network_target",
            "题目与题库正本只能选择一个，焦点方案和节点必须同时提供",
        ));
    }
    let store = state.store()?;
    let focus = match (focus_plan_id.as_deref(), focus_node_key.as_deref()) {
        (Some(plan), Some(key)) => {
            let plan = learning::plan_id(plan)?;
            let title=store.conn.query_row("SELECT title FROM learning_knowledge_nodes WHERE plan_id=?1 AND node_key=?2 AND level=3",params![plan,key],|row|row.get::<_,String>(0)).optional()?.ok_or_else(||BackendError::new("not_found","搜索的知识节点不存在"))?;
            Some((plan, key.to_string(), title))
        }
        _ => None,
    };
    let mut question_id = question_id;
    let mut bank_item_id = bank_item_id;
    if let Some((plan, key, _)) = &focus {
        if question_id.is_none() && bank_item_id.is_none() {
            question_id=store.conn.query_row("SELECT question_id FROM practice_question_nodes WHERE target_plan_id=?1 AND node_key=?2 ORDER BY question_id LIMIT 1",params![plan,key],|row|row.get(0)).optional()?;
            if question_id.is_none() {
                bank_item_id=store.conn.query_row("SELECT item_id FROM practice_bank_item_nodes WHERE target_plan_id=?1 AND node_key=?2 ORDER BY item_id LIMIT 1",params![plan,key],|row|row.get(0)).optional()?;
            }
        }
    }
    let mut center = if let Some(id) = question_id {
        store.conn.query_row("SELECT id,prompt,kind,difficulty FROM practice_questions WHERE id=?1",params![id],|row|Ok(json!({"id":format!("q:{}",row.get::<_,i64>(0)?),"questionId":row.get::<_,i64>(0)?,"prompt":row.get::<_,String>(1)?,"kind":row.get::<_,String>(2)?,"difficultyStar":row.get::<_,i64>(3)?,"snapshot":true}))).optional()?.ok_or_else(||BackendError::new("not_found","题目不存在"))?
    } else if let Some(id) = bank_item_id {
        store.conn.query_row("SELECT id,prompt,kind,difficulty_star,difficulty_p_source,source_ref,source_license,review_status FROM practice_bank_items WHERE id=?1",params![id],|row|Ok(json!({"id":format!("b:{}",row.get::<_,i64>(0)?),"bankItemId":row.get::<_,i64>(0)?,"prompt":row.get::<_,String>(1)?,"kind":row.get::<_,String>(2)?,"difficultyStar":row.get::<_,i64>(3)?,"difficultySource":row.get::<_,String>(4)?,"sourceRef":row.get::<_,Option<String>>(5)?,"sourceLicense":row.get::<_,Option<String>>(6)?,"reviewStatus":row.get::<_,String>(7)?,"snapshot":false}))).optional()?.ok_or_else(||BackendError::new("not_found","题库题不存在"))?
    } else if let Some((plan, key, title)) = &focus {
        json!({"id":format!("k:{plan}:{key}"),"prompt":title,"kind":"knowledge","snapshot":false})
    } else {
        json!({"id":"q:0","prompt":"选择一道题查看知识网络","kind":"unknown","snapshot":true})
    };
    let mut mappings = relations(&store.conn, question_id, bank_item_id)?;
    if let Some((plan, key, _)) = &focus {
        if !mappings
            .iter()
            .any(|mapping| mapping.plan == *plan && mapping.key == *key)
        {
            mappings.push(Relation {
                plan: *plan,
                key: key.clone(),
                weight: 1.0,
                raw: 1.0,
                basis: "search".into(),
                rank: 1,
                role: "core".into(),
                provisional: 0,
                source: "search".into(),
                confidence: None,
                verified: 0,
                path: "[]".into(),
                archived: 0,
            });
        }
    }
    let total = mappings.len() as i64;
    let offset = cursor.unwrap_or(0).max(0);
    if offset > total {
        return Err(BackendError::new(
            "invalid_network_cursor",
            "网络游标超出当前关系范围",
        ));
    }
    let limit = limit.unwrap_or(66).clamp(1, 66);
    let page: Vec<Relation> = mappings
        .into_iter()
        .skip(offset as usize)
        .take(limit as usize)
        .collect();
    let read = page.len() as i64;
    let target_plans: BTreeSet<i64> = page.iter().map(|mapping| mapping.plan).collect();
    let mut aliases = HashMap::<String, Vec<String>>::new();
    let plan_json = serde_json::to_string(&target_plans)?;
    let mut alias_statement=store.conn.prepare("SELECT plan_id,alias_key,node_key FROM learning_knowledge_aliases WHERE plan_id IN (SELECT value FROM json_each(?1))")?;
    let alias_rows = alias_statement.query_map(params![plan_json], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    for row in alias_rows {
        let (plan, alias, key) = row?;
        aliases
            .entry(composite(plan, &key))
            .or_default()
            .push(alias);
    }
    let mut mastery = HashMap::new();
    for plan in &target_plans {
        let overview = super::mastery::overview(state, &format!("plan-{plan}"))?;
        for node in overview["nodes"].as_array().into_iter().flatten() {
            mastery.insert(
                composite(*plan, node["nodeKey"].as_str().unwrap_or("")),
                node.clone(),
            );
        }
    }
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut identities = HashSet::new();
    for mapping in page {
        let identity = composite(mapping.plan, &mapping.key);
        identities.insert(identity.clone());
        let current=store.conn.query_row("SELECT parent_key,title,summary,status,needs_attention FROM learning_knowledge_nodes WHERE plan_id=?1 AND node_key=?2 AND level=3",params![mapping.plan,mapping.key],|row|Ok((row.get::<_,Option<String>>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,String>(3)?,row.get::<_,i64>(4)?))).optional()?;
        let archived = mapping.archived != 0
            || current
                .as_ref()
                .is_none_or(|node| matches!(node.3.as_str(), "merged" | "split" | "rejected"));
        let history = mastery.get(&identity);
        let mastery_value = history.and_then(|node| node["mastery"].as_f64());
        let status = if archived {
            "archived"
        } else {
            node_status(mastery_value)
        };
        nodes.push(json!({"id":identity,"planId":format!("plan-{}",mapping.plan),"nodeKey":mapping.key,"level":3,"title":current.as_ref().map(|node|node.1.clone()).unwrap_or_else(||mapping.key.clone()),"summary":current.as_ref().map(|node|node.2.clone()).unwrap_or_default(),"mastery":mastery_value,"rawMastery":mastery_value,"evidenceCount":history.and_then(|node|node["evidenceCount"].as_i64()).unwrap_or(0),"status":status,"archived":archived,"path":serde_json::from_str::<Value>(&mapping.path).unwrap_or(json!([])),"aliases":aliases.get(&identity).cloned().unwrap_or_default()}));
        edges.push(json!({"from":center["id"],"to":identity,"kind":if center["kind"]=="knowledge"{"focus"}else{"assesses"},"weight":mapping.weight,"rawWeight":mapping.raw,"weightBasis":mapping.basis,"rank":mapping.rank,"role":mapping.role,"provisional":mapping.provisional!=0,"relationSource":mapping.source,"confidence":mapping.confidence,"verified":mapping.verified!=0}));
        let mut parent = current.and_then(|node| node.0);
        let mut child = mapping.key;
        for _ in 0..2 {
            let Some(parent_key) = parent else {
                break;
            };
            let parent_identity = composite(mapping.plan, &parent_key);
            if identities.insert(parent_identity.clone()) {
                let row=store.conn.query_row("SELECT parent_key,title,summary,level FROM learning_knowledge_nodes WHERE plan_id=?1 AND node_key=?2",params![mapping.plan,parent_key],|row|Ok((row.get::<_,Option<String>>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,i64>(3)?))).optional()?;
                let Some((next, title, summary, level)) = row else {
                    break;
                };
                nodes.push(json!({"id":parent_identity,"planId":format!("plan-{}",mapping.plan),"nodeKey":parent_key,"level":level,"title":title,"summary":summary,"status":"container","archived":false}));
                parent = next;
            } else {
                break;
            }
            edges.push(json!({"from":parent_identity,"to":composite(mapping.plan,&child),"kind":"contains","weight":1.0}));
            child = parent_key;
        }
    }
    let titles: HashMap<String, Value> = nodes
        .iter()
        .map(|node| {
            (
                node["id"].as_str().unwrap_or("").to_string(),
                node["title"].clone(),
            )
        })
        .collect();
    let parents: HashMap<String, String> = edges
        .iter()
        .filter(|edge| edge["kind"] == "contains")
        .map(|edge| {
            (
                edge["to"].as_str().unwrap_or("").to_string(),
                edge["from"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    for node in &mut nodes {
        if node["path"].as_array().is_some_and(|path| !path.is_empty()) {
            continue;
        }
        let mut path = vec![node["title"].clone()];
        let mut current = node["id"].as_str().unwrap_or("").to_string();
        for _ in 0..3 {
            let Some(id) = parents.get(&current) else {
                break;
            };
            let Some(title) = titles.get(id) else {
                break;
            };
            path.push(title.clone());
            current = id.clone();
        }
        path.reverse();
        node["path"] = json!(path);
    }
    edges.truncate(350);
    let plans = serde_json::to_string(&target_plans)?;
    let mut statement=store.conn.prepare("SELECT plan_id,from_key,to_key,kind,weight,source FROM learning_knowledge_edges WHERE kind IN ('related','prerequisite') AND plan_id IN (SELECT value FROM json_each(?1))")?;
    let rows = statement
        .query_map(params![plans], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, f64>(4)?,
                row.get::<_, String>(5)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for (plan, from, to, kind, weight, source) in rows {
        let from = composite(plan, &from);
        let to = composite(plan, &to);
        if identities.contains(&from) && identities.contains(&to) {
            edges.push(json!({"from":from,"to":to,"kind":kind,"weight":weight,"source":source}));
        }
    }
    edges.truncate(400);
    let mut truncated = offset + read < total;
    if nodes.len() > 200 {
        nodes.truncate(200);
        truncated = true;
    }
    let ids: HashSet<String> = nodes
        .iter()
        .filter_map(|node| node["id"].as_str().map(str::to_string))
        .collect();
    edges.retain(|edge| {
        (edge["from"] == center["id"] || ids.contains(edge["from"].as_str().unwrap_or("")))
            && ids.contains(edge["to"].as_str().unwrap_or(""))
    });
    edges.truncate(400);
    truncated |= edges.len() >= 400;
    center["truncated"] = json!(truncated);
    Ok(
        json!({"center":center,"nodes":nodes,"edges":edges,"totalRelations":total,"nextCursor":if truncated{Some(offset+read)}else{None},"truncated":truncated}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::practice::PracticeState;

    pub(super) fn fixture() -> PracticeState {
        let state = PracticeState::for_tests().unwrap();
        let store = state.store().unwrap();
        for plan in [1, 2, 3] {
            store.conn.execute("INSERT INTO learning_plans(id,status,provider_id,input_json,created_at,updated_at) VALUES (?1,'done','p','{\"goal\":\"数学\"}','now','now')",[plan]).unwrap();
            store.conn.execute("INSERT INTO learning_knowledge_nodes(plan_id,parent_key,level,node_key,title,summary,source,created_at,updated_at) VALUES (?1,NULL,1,'subject','数学','','system','now','now'),(?1,'subject',2,'section','代数','','system','now','now'),(?1,'section',3,'node','方程','','plan','now','now')",[plan]).unwrap();
            learning::taxonomy::mark_copy_done(&store.conn, plan).unwrap();
        }
        store.conn.execute("INSERT INTO practice_sets(id,mode,status,plan_id,provider_id,difficulty,feedback_mode,kinds_json,total_questions,max_score,created_at,updated_at) VALUES(1,'plan','ready',1,'p','basic','immediate','[]',1,1,'now','now')",[]).unwrap();
        store.conn.execute("INSERT INTO practice_questions(id,set_id,position,kind,prompt,options_json,answer_json,hint,explanation,citations_json,node_ids_json,difficulty) VALUES(1,1,0,'choice','x+1=2','[\"0\",\"1\"]','0','秘密答案','秘密解析','[]','[\"node\"]',1)",[]).unwrap();
        store.conn.execute("INSERT INTO practice_question_nodes(question_id,target_plan_id,node_key,weight,raw_weight,weight_basis,rank,role,relation_source,relation_verified) VALUES(1,2,'node',1,1,'manual',1,'core','manual',1)",[]).unwrap();
        state
    }

    #[test]
    fn network_exposes_cross_plan_relations_without_answers_or_fake_focus() {
        let state = fixture();
        let result = question_network(&state, Some(1), None, None, None, None, None).unwrap();
        assert_eq!(result["center"]["id"], "q:1");
        assert_eq!(result["totalRelations"], 1);
        assert!(result["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|edge| edge["kind"] == "assesses" && edge["weight"] == 1.0));
        assert!(result["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["id"] == "2:node"));
        let serialized = result.to_string();
        assert!(!serialized.contains("秘密答案") && !serialized.contains("秘密解析"));
        let error = question_network(
            &state,
            None,
            None,
            Some("plan-2".into()),
            Some("missing".into()),
            None,
            None,
        )
        .unwrap_err();
        assert_eq!(error.code, "not_found");
        let focused = question_network(
            &state,
            None,
            None,
            Some("plan-3".into()),
            Some("node".into()),
            None,
            None,
        )
        .unwrap();
        assert_eq!(focused["center"]["kind"], "knowledge");
        assert!(focused["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["id"] == "3:node"));
    }

    #[test]
    fn network_limits_real_nodes_edges_and_returns_a_cursor() {
        let state = fixture();
        let store = state.store().unwrap();
        for index in 0..100 {
            let key = format!("extra-{index}");
            store.conn.execute("INSERT INTO learning_knowledge_nodes(plan_id,parent_key,level,node_key,title,source,created_at,updated_at) VALUES(2,'section',3,?1,?1,'plan','now','now')",params![key]).unwrap();
            store.conn.execute("INSERT INTO practice_question_nodes(question_id,target_plan_id,node_key,weight,raw_weight,weight_basis,rank,role,relation_source,relation_verified) VALUES(1,2,?1,0.01,0.01,'manual',?2,'support','manual',1)",params![key,index]).unwrap();
        }
        let result = question_network(&state, Some(1), None, None, None, None, None).unwrap();
        assert!(result["nodes"].as_array().unwrap().len() <= 200);
        assert!(result["edges"].as_array().unwrap().len() <= 400);
        assert!(result["nextCursor"].as_i64().is_some());
        assert!(result["truncated"].as_bool().unwrap());
    }
}

#[cfg(test)]
mod smoke_fixture {
    use super::*;

    #[test]
    #[ignore]
    fn network_smoke_fixture() {
        let state = tests::fixture();
        let dto = question_network(&state, Some(1), None, None, None, None, None).unwrap();
        println!("NETWORK_FIXTURE={}", serde_json::to_string(&dto).unwrap());
    }
}
