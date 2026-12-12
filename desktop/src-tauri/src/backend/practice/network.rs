use super::PracticeState;
use crate::backend::error::{BackendError, Result};
use crate::backend::learning;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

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

pub fn question_network(
    state: &PracticeState,
    question_id: Option<i64>,
    bank_item_id: Option<i64>,
    focus_plan_id: Option<String>,
    focus_node_key: Option<String>,
    cursor: Option<i64>,
    limit: Option<i64>,
) -> Result<Value> {
    if question_id.is_some() && bank_item_id.is_some() {
        return Err(BackendError::new(
            "invalid_network_target",
            "题目与题库正本只能选择一个",
        ));
    }
    let store = state.store()?;
    let mut question_id = question_id;
    let mut bank_item_id = bank_item_id;
    if question_id.is_none() && bank_item_id.is_none() {
        if let (Some(plan), Some(key)) = (focus_plan_id.as_deref(), focus_node_key.as_deref()) {
            let plan = learning::plan_id(plan)?;
            question_id=store.conn.query_row("SELECT question_id FROM practice_question_nodes WHERE target_plan_id=?1 AND node_key=?2 ORDER BY question_id LIMIT 1",params![plan,key],|row|row.get(0)).optional()?;
            if question_id.is_none() {
                bank_item_id=store.conn.query_row("SELECT item_id FROM practice_bank_item_nodes WHERE target_plan_id=?1 AND node_key=?2 ORDER BY item_id LIMIT 1",params![plan,key],|row|row.get(0)).optional()?;
            }
        }
    }
    let offset = cursor.unwrap_or(0).max(0);
    let limit = limit.unwrap_or(200).clamp(1, 200);
    let (mut center, mut mappings) = if let Some(question) = question_id {
        let center=store.conn.query_row("SELECT id,prompt,kind,difficulty FROM practice_questions WHERE id=?1",params![question],|row|Ok(json!({"id":format!("q:{}",row.get::<_,i64>(0)?),"questionId":row.get::<_,i64>(0)?,"prompt":row.get::<_,String>(1)?,"kind":row.get::<_,String>(2)?,"difficultyStar":row.get::<_,i64>(3)?,"snapshot":true})))?;
        let mut statement=store.conn.prepare("SELECT target_plan_id,node_key,weight,raw_weight,weight_basis,rank,role,provisional,relation_source,relation_confidence,relation_verified,target_path_json,target_archived FROM practice_question_nodes WHERE question_id=?1 ORDER BY rank")?;
        let rows = statement
            .query_map(params![question], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, f64>(2)?,
                    row.get::<_, f64>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, Option<f64>>(9)?,
                    row.get::<_, i64>(10)?,
                    row.get::<_, String>(11)?,
                    row.get::<_, i64>(12)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        (center, rows)
    } else if let Some(item) = bank_item_id {
        let center=store.conn.query_row("SELECT id,prompt,kind,difficulty_star,difficulty_p_source,source_ref,source_license,review_status FROM practice_bank_items WHERE id=?1",params![item],|row|Ok(json!({"id":format!("b:{}",row.get::<_,i64>(0)?),"bankItemId":row.get::<_,i64>(0)?,"prompt":row.get::<_,String>(1)?,"kind":row.get::<_,String>(2)?,"difficultyStar":row.get::<_,i64>(3)?,"difficultySource":row.get::<_,String>(4)?,"sourceRef":row.get::<_,Option<String>>(5)?,"sourceLicense":row.get::<_,Option<String>>(6)?,"reviewStatus":row.get::<_,String>(7)?,"snapshot":false})))?;
        let mut statement=store.conn.prepare("SELECT target_plan_id,node_key,weight,raw_weight,weight_basis,rank,role,provisional,relation_source,relation_confidence,relation_verified,'[]',0 FROM practice_bank_item_nodes WHERE item_id=?1 ORDER BY rank")?;
        let rows = statement
            .query_map(params![item], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, f64>(2)?,
                    row.get::<_, f64>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, Option<f64>>(9)?,
                    row.get::<_, i64>(10)?,
                    row.get::<_, String>(11)?,
                    row.get::<_, i64>(12)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        (center, rows)
    } else {
        (
            json!({"id":"q:0","prompt":"选择一道题查看知识网络","kind":"unknown","snapshot":true}),
            Vec::new(),
        )
    };
    if let (Some(plan), Some(key)) = (focus_plan_id.as_deref(), focus_node_key.as_deref()) {
        let plan = learning::plan_id(plan)?;
        if center["id"] == "q:0" {
            center["prompt"] = json!(key);
            center["kind"] = json!("knowledge");
        }
        if !mappings
            .iter()
            .any(|mapping| mapping.0 == plan && mapping.1 == key)
        {
            mappings.push((
                plan,
                key.to_string(),
                1.0,
                1.0,
                "search".into(),
                1,
                "core".into(),
                0,
                "search".into(),
                None,
                0,
                "[]".into(),
                0,
            ));
        }
    }
    let total = mappings.len() as i64;
    mappings = mappings
        .into_iter()
        .skip(offset as usize)
        .take(limit as usize)
        .collect::<Vec<_>>();
    let target_plans: HashSet<i64> = mappings.iter().map(|mapping| mapping.0).collect();
    let mut mastery = HashMap::new();
    for plan in target_plans {
        let overview = super::mastery::overview(state, &format!("plan-{plan}"))?;
        for node in overview["nodes"].as_array().into_iter().flatten() {
            mastery.insert(
                composite(plan, node["nodeKey"].as_str().unwrap_or("")),
                node.clone(),
            );
        }
    }
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut identities = HashSet::new();
    for mapping in mappings {
        let (
            plan,
            key,
            weight,
            raw_weight,
            basis,
            rank,
            role,
            provisional,
            relation_source,
            confidence,
            verified,
            path,
            archived,
        ) = mapping;
        let identity = composite(plan, &key);
        identities.insert(identity.clone());
        let current=store.conn.query_row("SELECT parent_key,title,summary,status,needs_attention FROM learning_knowledge_nodes WHERE plan_id=?1 AND node_key=?2 AND level=3",params![plan,key],|row|Ok((row.get::<_,Option<String>>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,String>(3)?,row.get::<_,i64>(4)?))).ok();
        let archived = archived != 0 || current.is_none();
        let history = mastery.get(&identity);
        let mastery_value = history.and_then(|node| node["mastery"].as_f64());
        let status = if archived {
            "archived"
        } else {
            node_status(mastery_value)
        };
        nodes.push(json!({"id":identity,"planId":format!("plan-{plan}"),"nodeKey":key,"level":3,"title":current.as_ref().map(|node|node.1.clone()).unwrap_or_else(||key.clone()),"summary":current.as_ref().map(|node|node.2.clone()).unwrap_or_default(),"mastery":mastery_value,"rawMastery":mastery_value,"evidenceCount":history.and_then(|node|node["evidenceCount"].as_i64()).unwrap_or(0),"status":status,"archived":archived,"path":serde_json::from_str::<Value>(&path).unwrap_or(json!([]))}));
        edges.push(json!({"from":center["id"],"to":identity,"kind":"assesses","weight":weight,"rawWeight":raw_weight,"weightBasis":basis,"rank":rank,"role":role,"provisional":provisional!=0,"relationSource":relation_source,"confidence":confidence,"verified":verified!=0}));
        let mut parent = current.and_then(|node| node.0);
        let mut child = key;
        let mut depth = 0;
        while let Some(parent_key) = parent {
            if depth >= 2 {
                break;
            }
            depth += 1;
            let parent_identity = composite(plan, &parent_key);
            if identities.insert(parent_identity.clone()) {
                let row=store.conn.query_row("SELECT parent_key,title,summary,level FROM learning_knowledge_nodes WHERE plan_id=?1 AND node_key=?2",params![plan,parent_key],|row|Ok((row.get::<_,Option<String>>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,i64>(3)?))).ok();
                nodes.push(json!({"id":parent_identity,"planId":format!("plan-{plan}"),"nodeKey":parent_key,"level":row.as_ref().map(|row|row.3).unwrap_or(if depth==2{2}else{1}),"title":row.as_ref().map(|row|row.1.clone()).unwrap_or_else(||parent_key.clone()),"summary":row.as_ref().map(|row|row.2.clone()).unwrap_or_default(),"status":"container","archived":row.is_none()}));
                parent = row.and_then(|row| row.0);
            } else {
                break;
            }
            edges.push(json!({"from":parent_identity,"to":composite(plan,&child),"kind":"contains","weight":1.0}));
            child = parent_key;
        }
    }
    if identities.len() > 1 {
        let mut statement=store.conn.prepare("SELECT plan_id,from_key,to_key,kind,weight,source FROM learning_knowledge_edges WHERE kind IN ('related','prerequisite')")?;
        let rows = statement
            .query_map([], |row| {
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
                edges
                    .push(json!({"from":from,"to":to,"kind":kind,"weight":weight,"source":source}));
            }
        }
    }
    edges.truncate(400);
    Ok(
        json!({"center":center,"nodes":nodes,"edges":edges,"totalRelations":total,"nextCursor":if (offset as usize)+((total as usize).min(limit as usize))<(total as usize){Some(offset+limit)}else{None},"truncated":edges.len()>=400||(offset as usize)+(limit as usize)<total as usize}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn composite_identity_keeps_cross_plan_keys_distinct() {
        assert_ne!(composite(1, "node"), composite(2, "node"));
        assert_eq!(node_status(None), "untested");
        assert_eq!(node_status(Some(0.95)), "mastered");
        assert_eq!(node_status(Some(0.9499)), "learning");
    }
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::backend::practice::PracticeState;

    #[test]
    fn network_exposes_cross_plan_relations_without_answers() {
        let state = PracticeState::for_tests().unwrap();
        let store = state.store().unwrap();
        for plan in [1, 2] {
            store.conn.execute("INSERT INTO learning_plans(id,status,provider_id,input_json,created_at,updated_at) VALUES (?1,'done','p','{\"goal\":\"数学\"}','now','now')", [plan]).unwrap();
            store.conn.execute("INSERT INTO learning_knowledge_nodes(plan_id,parent_key,level,node_key,title,summary,source,created_at,updated_at) VALUES (?1,NULL,1,'subject','数学','','system','now','now'),(?1,'subject',2,'section','代数','','system','now','now'),(?1,'section',3,'node','方程','','plan','now','now')", [plan]).unwrap();
            crate::backend::learning::taxonomy::mark_copy_done(&store.conn, plan).unwrap();
        }
        store.conn.execute("INSERT INTO practice_sets(id,mode,status,plan_id,provider_id,difficulty,feedback_mode,kinds_json,total_questions,max_score,created_at,updated_at) VALUES(1,'plan','ready',1,'p','basic','immediate','[]',1,1,'now','now')", []).unwrap();
        store.conn.execute("INSERT INTO practice_questions(id,set_id,position,kind,prompt,options_json,answer_json,hint,explanation,citations_json,node_ids_json,difficulty) VALUES(1,1,0,'choice','x+1=2','[\"0\",\"1\"]','0','秘密答案','秘密解析','[]','[\"node\"]',1)", []).unwrap();
        store.conn.execute("INSERT INTO practice_question_nodes(question_id,target_plan_id,node_key,weight,raw_weight,weight_basis,rank,role,relation_source,relation_verified) VALUES(1,2,'node',0.75,0.8,'normalized',1,'core','model',1)", []).unwrap();
        let result = question_network(&state, Some(1), None, None, None, None, None).unwrap();
        assert_eq!(result["center"]["id"], "q:1");
        assert_eq!(result["totalRelations"], 1);
        assert!(result["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|edge| edge["kind"] == "assesses" && edge["weight"] == 0.75));
        assert!(result["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["id"] == "2:node"));
        let serialized = result.to_string();
        assert!(!serialized.contains("秘密答案"));
        assert!(!serialized.contains("秘密解析"));
        let focused = question_network(
            &state,
            None,
            None,
            Some("plan-2".into()),
            Some("missing".into()),
            None,
            None,
        )
        .unwrap();
        assert_eq!(focused["center"]["id"], "q:0");
        assert_eq!(focused["center"]["kind"], "knowledge");
    }
}
