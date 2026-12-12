use super::{now, PracticeState};
use crate::backend::commands::emit;
use crate::backend::error::{BackendError, Result};
use crate::backend::providers::{self, ChatMessage};
use crate::backend::store::Store;
use crate::backend::web;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};

fn revision_id(revision: &str) -> String {
    format!("{:x}", Sha256::digest(revision.as_bytes()))[..16].to_string()
}
use tauri::{AppHandle, Runtime};

fn output_json(output: &str) -> Result<Value> {
    let trimmed = output
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    let start = trimmed.find('{').unwrap_or(0);
    let end = trimmed
        .rfind('}')
        .map(|value| value + 1)
        .unwrap_or(trimmed.len());
    serde_json::from_str(trimmed.get(start..end).unwrap_or(trimmed))
        .map_err(|_| BackendError::new("invalid_model_output", "题库复核模型未返回有效 JSON"))
}

fn preference(store: &Store, key: &str, default: bool) -> Result<bool> {
    Ok(store.collection("preferences")?.value[key]
        .as_bool()
        .unwrap_or(default))
}

fn independent_models(
    state: &PracticeState,
    source_provider: &str,
    reviewer_provider: &str,
) -> Result<(String, String)> {
    let source = providers::get(&state.providers, source_provider)?;
    let reviewer = providers::get(&state.providers, reviewer_provider)?;
    if !reviewer.enabled {
        return Err(BackendError::new(
            "provider_disabled",
            "复核档案不存在或已停用",
        ));
    }
    if reviewer_provider == source_provider
        || reviewer.default_model.trim() == source.default_model.trim()
    {
        return Err(BackendError::new(
            "same_model_review",
            "题库复核必须使用与命题不同的模型",
        ));
    }
    Ok((source.default_model, reviewer.default_model))
}

pub fn review<R: Runtime>(
    app: &AppHandle<R>,
    state: &PracticeState,
    item_id: i64,
    reviewer_provider: String,
) -> Result<Value> {
    let store = state.store()?;
    let(item,kind,_plan,source_provider)=store.conn.query_row("SELECT practice_bank_items.prompt,kind,practice_bank_items.plan_id,learning_plans.provider_id FROM practice_bank_items JOIN learning_plans ON learning_plans.id=practice_bank_items.plan_id WHERE practice_bank_items.id=?1",params![item_id],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,i64>(2)?,row.get::<_,String>(3)?))).optional()?.ok_or_else(||BackendError::new("not_found","题库题不存在"))?;
    let next_valid = store
        .conn
        .query_row(
            "SELECT review_cycle_days FROM practice_bank_items WHERE id=?1",
            params![item_id],
            |row| row.get::<_, Option<i64>>(0),
        )
        .optional()?
        .flatten()
        .map(|days| (OffsetDateTime::now_utc() + Duration::days(days)).format(&Rfc3339))
        .transpose()?;
    if ["choice", "fill"].contains(&kind.as_str()) {
        store.conn.execute(
            "UPDATE practice_bank_items SET review_status='reviewed',valid_until=COALESCE(?1,valid_until),updated_at=?2 WHERE id=?3",
            params![next_valid,now()?, item_id],
        )?;
        return Ok(json!({"itemId":item_id,"status":"reviewed","method":"program"}));
    }
    if reviewer_provider.trim().is_empty() {
        store.conn.execute(
            "UPDATE practice_bank_items SET review_status='reviewed_by_program_only',valid_until=COALESCE(?1,valid_until),updated_at=?2 WHERE id=?3",
            params![next_valid, now()?, item_id],
        )?;
        return Ok(
            json!({"itemId":item_id,"status":"reviewed_by_program_only","method":"program"}),
        );
    }
    if !preference(&store, "subjectiveIndependentReview", true)? {
        return Err(BackendError::new(
            "independent_review_disabled",
            "独立主观复核已关闭，可改用仅程序校验",
        ));
    }
    let (_source_model, reviewer_model) =
        independent_models(state, &source_provider, &reviewer_provider)?;
    let revision: String = store.conn.query_row(
        "SELECT updated_at FROM practice_bank_items WHERE id=?1",
        params![item_id],
        |row| row.get(0),
    )?;
    let messages=vec![ChatMessage{role:"system".into(),content:"你是独立审题员。只输出 {\"pass\":true或false,\"reason\":\"简短理由\"}，检查题干与答案是否一致、量规是否可评分，不要重写题目。".into(),..Default::default()},ChatMessage{role:"user".into(),content:item,..Default::default()}];
    let request = providers::routing::stream_chat(
        app,
        &state.providers,
        &format!(
            "bank-review-{item_id}-{reviewer_provider}-{}",
            revision_id(&revision)
        ),
        "bank_review",
        Some(&reviewer_provider),
        &messages,
        2048,
        None,
        None,
        false,
    )?;
    if request.status != "done" {
        return Err(request
            .error
            .unwrap_or_else(|| BackendError::new("provider_error", "题库复核请求未完成")));
    }
    let result = output_json(&request.output)?;
    let pass = result["pass"].as_bool().unwrap_or(false);
    let reason = result["reason"]
        .as_str()
        .unwrap_or("未说明")
        .chars()
        .take(1000)
        .collect::<String>();
    store.conn.execute(
        "UPDATE practice_bank_items SET review_status=?1,valid_until=COALESCE(?2,valid_until),updated_at=?3 WHERE id=?4",
        params![if pass { "reviewed" } else { "rejected" },if pass {next_valid} else {None}, now()?, item_id],
    )?;
    Ok(
        json!({"itemId":item_id,"status":if pass{"reviewed"}else{"rejected"},"reason":reason,"method":"independent_model","reviewerModel":reviewer_model}),
    )
}

pub fn review_dedup<R: Runtime>(
    app: &AppHandle<R>,
    state: &PracticeState,
    item_id: i64,
    reviewer_provider: String,
) -> Result<Value> {
    let store = state.store()?;
    if !preference(&store, "semanticDedupReview", false)? {
        return Err(BackendError::new(
            "semantic_review_disabled",
            "语义去重复核默认关闭，开启后才会产生模型调用与用量",
        ));
    }
    let (item, original, source_provider, revision): (String, String, String, String) = store.conn.query_row(
        "SELECT candidate.prompt,original.prompt,learning_plans.provider_id,candidate.updated_at FROM practice_bank_items AS candidate JOIN practice_bank_items AS original ON original.id=candidate.duplicate_of AND original.id!=candidate.id JOIN learning_plans ON learning_plans.id=candidate.plan_id WHERE candidate.id=?1 AND candidate.review_status='pending_dedup'",
        params![item_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    ).optional()?.ok_or_else(|| BackendError::new("not_found", "待去重候选或其原题不存在"))?;
    let (_source_model, reviewer_model) =
        independent_models(state, &source_provider, &reviewer_provider)?;
    let messages = vec![
        ChatMessage { role: "system".into(), content: "你是独立题目去重复核员。只输出 {\"duplicate\":true或false,\"reason\":\"简短文字依据\"}。比较两题是否实质重复；公式、数字、否定词和答案要求不同不是重复。不要改题，不要作学习效果判断。".into(), ..Default::default() },
        ChatMessage { role: "user".into(), content: format!("原题：{original}\n待复核题：{item}"), ..Default::default() },
    ];
    let request = providers::routing::stream_chat(
        app,
        &state.providers,
        &format!(
            "bank-dedup-{item_id}-{reviewer_provider}-{}",
            revision_id(&revision)
        ),
        "bank_review",
        Some(&reviewer_provider),
        &messages,
        1024,
        None,
        None,
        false,
    )?;
    if request.status != "done" {
        return Err(request
            .error
            .unwrap_or_else(|| BackendError::new("provider_error", "语义去重复核未完成")));
    }
    let result = output_json(&request.output)?;
    let duplicate = result["duplicate"].as_bool().ok_or_else(|| {
        BackendError::new(
            "invalid_model_output",
            "语义复核缺少明确的 duplicate 布尔值",
        )
    })?;
    let reason = result["reason"]
        .as_str()
        .unwrap_or("未说明")
        .chars()
        .take(1000)
        .collect::<String>();
    let tx = store.write_transaction()?;
    let pending: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM practice_bank_items WHERE id=?1 AND review_status='pending_dedup' AND updated_at=?2)",
        params![item_id, revision],
        |row| row.get(0),
    )?;
    if !pending {
        return Err(BackendError::new(
            "dedup_candidate_changed",
            "候选在处理或复核期间已变化，未写入本次复核结论",
        ));
    }
    let record = json!({"reviewerProvider":reviewer_provider,"reviewerModel":reviewer_model,"duplicate":duplicate,"reason":reason,"sourceRevision":revision,"createdAt":now()?});
    tx.execute(
        "INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![format!("practice.bank_dedup_review.{item_id}"), serde_json::to_string(&record)?],
    )?;
    let event = Store::event(
        &tx,
        "practice.bank_dedup_reviewed",
        json!({"itemId":item_id,"duplicate":duplicate}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok(
        json!({"itemId":item_id,"duplicate":duplicate,"reason":reason,"reviewerModel":reviewer_model,"status":"pending_dedup"}),
    )
}

fn cache_fresh(timestamp: &str) -> bool {
    OffsetDateTime::parse(timestamp, &Rfc3339).is_ok_and(|time| {
        let age = OffsetDateTime::now_utc() - time;
        age >= Duration::ZERO && age <= Duration::days(7)
    })
}

fn sources_for_item(store: &Store, subject: &str, item_id: i64) -> Result<(String, Vec<Value>)> {
    let (plan,node,title,version):(i64,String,String,String)=store.conn.query_row("SELECT practice_bank_item_nodes.target_plan_id,learning_knowledge_nodes.node_key,learning_knowledge_nodes.title,learning_knowledge_nodes.updated_at FROM practice_bank_item_nodes JOIN learning_knowledge_nodes ON learning_knowledge_nodes.plan_id=practice_bank_item_nodes.target_plan_id AND learning_knowledge_nodes.node_key=practice_bank_item_nodes.node_key WHERE item_id=?1 ORDER BY rank LIMIT 1",params![item_id],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?))).optional()?.unwrap_or_default();
    let key = format!(
        "practice.difficulty_search.{:x}",
        Sha256::digest(format!("{subject}:{plan}:{node}:{version}").as_bytes())
    );
    let cached: Option<String> = store
        .conn
        .query_row("SELECT value FROM meta WHERE key=?1", params![key], |row| {
            row.get(0)
        })
        .optional()?;
    if let Some(cached) = cached.and_then(|raw| serde_json::from_str::<Value>(&raw).ok()) {
        if cached["fetchedAt"].as_str().is_some_and(cache_fresh) {
            if let Some(sources) = cached["sources"]
                .as_array()
                .cloned()
                .filter(|sources| !sources.is_empty())
            {
                return Ok((format!("{subject} {title} 题目 难度 评价"), sources));
            }
        }
    }
    let query = format!("{subject} {title} 题目 难度 评价");
    let search = web::search(&query, 2)?;
    let results = search["results"].as_array().cloned().unwrap_or_default();
    let mut sources = Vec::new();
    for result in &results {
        if let Some(url) = result["url"].as_str() {
            if let Ok(page) = web::fetch(url) {
                sources.push(json!({"url":page.url,"text":page.text.chars().take(12000).collect::<String>()}));
            }
        }
    }
    if sources.is_empty() {
        return Err(BackendError::new(
            "search_unavailable",
            "没有可用的难度参考来源",
        ));
    }
    store.conn.execute("INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",params![key,json!({"fetchedAt":now()?,"sources":sources}).to_string()])?;
    Ok((query, sources))
}

pub fn judge_difficulty<R: Runtime>(
    app: &AppHandle<R>,
    state: &PracticeState,
    item_id: i64,
) -> Result<Value> {
    let store = state.store()?;
    let(item,subject,plan,provider)=store.conn.query_row("SELECT prompt,subject,practice_bank_items.plan_id,provider_id FROM practice_bank_items JOIN learning_plans ON learning_plans.id=practice_bank_items.plan_id WHERE practice_bank_items.id=?1",params![item_id],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,i64>(2)?,row.get::<_,String>(3)?))).optional()?.ok_or_else(||BackendError::new("not_found","题库题不存在"))?;
    let (source, revision): (String, String) = store.conn.query_row(
        "SELECT difficulty_p_source,updated_at FROM practice_bank_items WHERE id=?1",
        params![item_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if source == "manual" {
        return Err(BackendError::new(
            "difficulty_locked",
            "人工指定的难度已锁定，不会自动重算",
        ));
    }
    let (_query, sources) = sources_for_item(&store, &subject, item_id)?;
    let messages=vec![ChatMessage{role:"system".into(),content:"你是题目难度评估员。难度系数 P 越大越简单。只输出 {\"star\":1到5,\"p\":0到1,\"ci\":0到1,\"reason\":\"依据\",\"sourceUrl\":\"给定URL\"}，不得把搜索不到说成原判断正确。".into(),..Default::default()},ChatMessage{role:"user".into(),content:format!("题目：{item}\n参考来源：{}",serde_json::to_string(&sources)?),..Default::default()}];
    let request = providers::routing::stream_chat(
        app,
        &state.providers,
        &format!(
            "bank-difficulty-{item_id}-{plan}-{}",
            revision_id(&revision)
        ),
        "bank_difficulty",
        Some(&provider),
        &messages,
        2048,
        None,
        None,
        false,
    )?;
    if request.status != "done" {
        return Err(request
            .error
            .unwrap_or_else(|| BackendError::new("provider_error", "难度评估请求未完成")));
    }
    let result = output_json(&request.output)?;
    let star = result["star"].as_i64().unwrap_or(0);
    let p = result["p"].as_f64().unwrap_or(-1.0);
    let ci = result["ci"].as_f64().unwrap_or(1.0).clamp(0.0, 1.0);
    if !(1..=5).contains(&star) || !(0.0..=1.0).contains(&p) {
        return Err(BackendError::new(
            "invalid_model_output",
            "难度模型返回了越界数值",
        ));
    }
    let tx = store.conn.unchecked_transaction()?;
    let old = tx.query_row(
        "SELECT difficulty_p,difficulty_star FROM practice_bank_items WHERE id=?1",
        params![item_id],
        |row| Ok((row.get::<_, Option<f64>>(0)?, row.get::<_, i64>(1)?)),
    )?;
    let reason = result["reason"].as_str().unwrap_or("Agent 综合判定");
    let source = result["sourceUrl"].as_str().filter(|url| {
        sources
            .iter()
            .any(|source| source["url"].as_str() == Some(url))
    });
    tx.execute("UPDATE practice_bank_items SET difficulty_star=?1,difficulty_p=?2,difficulty_ci=?3,difficulty_p_source='agent_judged',updated_at=?4 WHERE id=?5 AND difficulty_p_source!='manual'",params![star,p,ci,now()?,item_id])?;
    tx.execute("INSERT INTO practice_bank_difficulty_log(item_id,old_p,new_p,old_star,new_star,reason_code,reason_text,source_ref,changed_at) VALUES (?1,?2,?3,?4,?5,'agent_rejudged',?6,?7,?8)",params![item_id,old.0,p,old.1,star,reason,source,now()?])?;
    let event = Store::event(
        &tx,
        "practice.bank_difficulty_changed",
        json!({"itemId":item_id,"star":star}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok(json!({"itemId":item_id,"star":star,"p":p,"ci":ci,"sourceUrl":source,"reason":reason}))
}

pub fn remap<R: Runtime>(
    app: &AppHandle<R>,
    state: &PracticeState,
    source_id: i64,
    mapping: Value,
    reason: String,
) -> Result<Value> {
    if !mapping.is_object() || reason.trim().is_empty() {
        return Err(BackendError::new(
            "invalid_difficulty_mapping",
            "难度映射与变更原因不能为空",
        ));
    }
    let store = state.store()?;
    let tx = store.conn.unchecked_transaction()?;
    let mut statement=tx.prepare("SELECT id,external_label,difficulty_p,difficulty_star FROM practice_bank_items WHERE source_id=?1 AND difficulty_p_source!='manual' AND external_label IS NOT NULL")?;
    let rows = statement
        .query_map(params![source_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<f64>>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    let mut changed = 0;
    for row in rows {
        let Some(rule) = mapping.get(&row.1) else {
            continue;
        };
        let star = rule["star"].as_i64().unwrap_or(0);
        let p = rule["p"].as_f64();
        if !(1..=5).contains(&star) || p.is_some_and(|value| !(0.0..=1.0).contains(&value)) {
            return Err(BackendError::new(
                "invalid_difficulty_mapping",
                "映射包含越界星级或系数",
            ));
        }
        tx.execute("UPDATE practice_bank_items SET difficulty_star=?1,difficulty_p=?2,difficulty_p_source='external_label',updated_at=?3 WHERE id=?4",params![star,p,now()?,row.0])?;
        tx.execute("INSERT INTO practice_bank_difficulty_log(item_id,old_p,new_p,old_star,new_star,reason_code,reason_text,source_ref,changed_at) VALUES (?1,?2,?3,?4,?5,'mapping_changed',?6,?7,?8)",params![row.0,row.2,p,row.3,star,reason,source_id.to_string(),now()?])?;
        changed += 1;
    }
    tx.execute(
        "UPDATE practice_bank_sources SET mapping_json=?1 WHERE id=?2",
        params![serde_json::to_string(&mapping)?, source_id],
    )?;
    let event = Store::event(
        &tx,
        "practice.bank_difficulty_remapped",
        json!({"sourceId":source_id,"count":changed}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok(json!({"changed":changed}))
}

pub fn retire_source<R: Runtime>(
    app: &AppHandle<R>,
    state: &PracticeState,
    source_id: i64,
) -> Result<Value> {
    let store = state.store()?;
    let tx = store.conn.unchecked_transaction()?;
    let changed = tx.execute(
        "UPDATE practice_bank_items SET review_status='rejected',updated_at=?1 WHERE source_id=?2",
        params![now()?, source_id],
    )?;
    let event = Store::event(
        &tx,
        "practice.bank_source_retired",
        json!({"sourceId":source_id,"count":changed}),
    )?;
    tx.commit()?;
    emit(app, &event);
    Ok(json!({"sourceId":source_id,"rejected":changed}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::practice::bank::{self, BankItemInput};
    use crate::backend::providers::test_support::{response, server};
    use crate::backend::providers::ProfileInput;

    fn fixture() -> (PracticeState, tauri::App<tauri::test::MockRuntime>, i64) {
        let state = PracticeState::for_tests().unwrap();
        let store = state.store().unwrap();
        store.conn.execute("INSERT INTO learning_plans(id,status,provider_id,input_json,created_at,updated_at) VALUES(1,'done','p1','{\"goal\":\"数学\"}','now','now')",[]).unwrap();
        store.conn.execute("INSERT INTO learning_knowledge_nodes(plan_id,parent_key,level,node_key,title,source,created_at,updated_at) VALUES(1,NULL,1,'subject','数学','system','now','now'),(1,'subject',2,'section','代数','system','now','now'),(1,'section',3,'node','方程','plan','now','now')",[]).unwrap();
        let input: BankItemInput = serde_json::from_value(json!({
            "planId":"plan-1","subject":"数学","stage":"高中","kind":"short",
            "prompt":"说明解方程的依据","answer":"等式两边进行同解变形",
            "rubric":[{"id":"reason","description":"说明等式变形依据","points":0.5},{"id":"steps","description":"写清求解步骤","points":0.5}],
            "difficultyStar":3,"difficultyPSource":"agent_judged",
            "sourceType":"manual","reviewCycleDays":30,
            "nodes":[{"nodeKey":"node","weight":1,"relationSource":"manual","relationVerified":true}]
        })).unwrap();
        let item = bank::add_item(&store, &store.conn, &input, None).unwrap()["id"]
            .as_i64()
            .unwrap();
        (state, tauri::test::mock_app(), item)
    }

    fn profile(
        app: &tauri::App<tauri::test::MockRuntime>,
        state: &PracticeState,
        name: &str,
        url: &str,
        model: &str,
    ) -> String {
        providers::upsert(
            app.handle(),
            &state.providers,
            ProfileInput {
                id: None,
                name: name.into(),
                preset: Some("custom".into()),
                kind: "本地模型".into(),
                protocol: "OpenAI Chat".into(),
                base_url: url.into(),
                default_model: model.into(),
                models: vec![model.into()],
                enabled: Some(true),
                note: None,
                api_key: None,
            },
        )
        .unwrap()
        .id
    }

    #[test]
    fn request_generation_changes_with_content_revision() {
        assert_ne!(
            revision_id("2026-01-01T00:00:00Z"),
            revision_id("2026-01-01T00:00:01Z")
        );
        assert_eq!(revision_id("same"), revision_id("same"));
        assert_eq!(revision_id("same").len(), 16);
    }

    #[test]
    fn same_model_and_disabled_reviewer_are_rejected_before_upstream() {
        let (state, app, item) = fixture();
        profile(
            &app,
            &state,
            "命题档案",
            "http://127.0.0.1:9",
            "shared-model",
        );
        let reviewer = profile(
            &app,
            &state,
            "复核档案",
            "http://127.0.0.1:9",
            "shared-model",
        );
        let error = review(app.handle(), &state, item, reviewer.clone()).unwrap_err();
        assert_eq!(error.code, "same_model_review");
        let store = state.store().unwrap();
        store.conn.execute(
            "UPDATE provider_profiles SET default_model='other-model',models_json='[\"other-model\"]',enabled=0 WHERE id=2",
            [],
        ).unwrap();
        let error = review(app.handle(), &state, item, reviewer).unwrap_err();
        assert_eq!(error.code, "provider_disabled");
        let requests: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM provider_requests", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(requests, 0);
    }

    #[test]
    fn independent_review_reaches_selected_model_and_persists_result() {
        let (state, app, item) = fixture();
        profile(
            &app,
            &state,
            "命题档案",
            "http://127.0.0.1:9",
            "source-model",
        );
        let upstream = server(|request, stream| {
            assert!(request.contains("\"model\":\"review-model\""));
            response(stream, "200 OK", "data: {\"choices\":[{\"delta\":{\"content\":\"{\\\"pass\\\":true,\\\"reason\\\":\\\"答案与量规一致\\\"}\"}}]}\n\ndata: [DONE]\n\n");
        });
        let reviewer = profile(&app, &state, "复核档案", &upstream.url(), "review-model");
        let result = review(app.handle(), &state, item, reviewer).unwrap();
        assert_eq!(result["status"], "reviewed");
        assert_eq!(result["reason"], "答案与量规一致");
        assert_eq!(upstream.request_count(), 1);
        let (status, model): (String, String) = state.store().unwrap().conn.query_row(
            "SELECT practice_bank_items.review_status,provider_requests.model FROM practice_bank_items,provider_requests WHERE practice_bank_items.id=?1",
            params![item],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).unwrap();
        assert_eq!(status, "reviewed");
        assert_eq!(model, "review-model");
    }

    #[test]
    fn difficulty_evaluation_uses_cached_sources_and_persists_trace() {
        let (state, app, item) = fixture();
        let upstream = server(|request, stream| {
            assert!(request.contains("\"model\":\"source-model\""));
            response(stream, "200 OK", "data: {\"choices\":[{\"delta\":{\"content\":\"{\\\"star\\\":4,\\\"p\\\":0.3,\\\"ci\\\":0.2,\\\"reason\\\":\\\"需要多步推理\\\",\\\"sourceUrl\\\":\\\"https://example.com/reference\\\"}\"}}]}\n\ndata: [DONE]\n\n");
        });
        profile(&app, &state, "命题档案", &upstream.url(), "source-model");
        let store = state.store().unwrap();
        let version: String = store.conn.query_row(
            "SELECT updated_at FROM learning_knowledge_nodes WHERE plan_id=1 AND node_key='node'",
            [],
            |row| row.get(0),
        ).unwrap();
        let key = format!(
            "practice.difficulty_search.{:x}",
            Sha256::digest(format!("数学:1:node:{version}").as_bytes())
        );
        store.conn.execute(
            "INSERT INTO meta(key,value) VALUES(?1,?2)",
            params![key,json!({"fetchedAt":now().unwrap(),"sources":[{"url":"https://example.com/reference","text":"多步推理参考"}]}).to_string()],
        ).unwrap();
        let result = judge_difficulty(app.handle(), &state, item).unwrap();
        assert_eq!(result["star"], 4);
        assert_eq!(result["p"], 0.3);
        assert_eq!(result["sourceUrl"], "https://example.com/reference");
        let trace: (f64, String, String) = store.conn.query_row(
            "SELECT new_p,reason_code,source_ref FROM practice_bank_difficulty_log WHERE item_id=?1",
            params![item],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).unwrap();
        assert_eq!(
            trace,
            (
                0.3,
                "agent_rejudged".into(),
                "https://example.com/reference".into()
            )
        );
        assert_eq!(upstream.request_count(), 1);
    }

    #[test]
    fn subjective_program_only_mode_never_calls_a_model() {
        let (state, app, item) = fixture();
        let store = state.store().unwrap();
        let mut preferences = store.collection("preferences").unwrap().value;
        preferences["subjectiveIndependentReview"] = json!(false);
        store
            .replace_collection("preferences", 0, &preferences)
            .unwrap();
        let error = review(app.handle(), &state, item, "p2".into()).unwrap_err();
        assert_eq!(error.code, "independent_review_disabled");
        let result = review(app.handle(), &state, item, String::new()).unwrap();
        assert_eq!(result["status"], "reviewed_by_program_only");
        assert_eq!(result["method"], "program");
        let requests: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM provider_requests", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(requests, 0);
    }

    #[test]
    fn semantic_dedup_requires_opt_in_and_preserves_human_decision() {
        let (state, app, original) = fixture();
        let store = state.store().unwrap();
        let input: BankItemInput = serde_json::from_value(json!({
            "planId":"plan-1","subject":"数学","stage":"高中","kind":"short",
            "prompt":"解释等式同解变形","answer":"等式两边进行同解变形",
            "rubric":[{"id":"reason","description":"说明等式变形依据","points":0.5},{"id":"steps","description":"写清求解步骤","points":0.5}],
            "difficultyStar":3,"difficultyPSource":"agent_judged","sourceType":"manual",
            "nodes":[{"nodeKey":"node","weight":1,"relationSource":"manual","relationVerified":true}]
        })).unwrap();
        let candidate = bank::add_item(&store, &store.conn, &input, None).unwrap()["id"]
            .as_i64()
            .unwrap();
        store.conn.execute(
            "UPDATE practice_bank_items SET review_status='pending_dedup',duplicate_of=?1,pending_since='now' WHERE id=?2",
            params![original, candidate],
        ).unwrap();
        let error = review_dedup(app.handle(), &state, candidate, "p2".into()).unwrap_err();
        assert_eq!(error.code, "semantic_review_disabled");
        profile(
            &app,
            &state,
            "命题档案",
            "http://127.0.0.1:9",
            "source-model",
        );
        let upstream = server(|request, stream| {
            assert!(request.contains("\"model\":\"review-model\""));
            response(stream, "200 OK", "data: {\"choices\":[{\"delta\":{\"content\":\"{\\\"duplicate\\\":true,\\\"reason\\\":\\\"仅表述略有不同\\\"}\"}}]}\n\ndata: [DONE]\n\n");
        });
        let reviewer = profile(&app, &state, "复核档案", &upstream.url(), "review-model");
        let mut preferences = store.collection("preferences").unwrap().value;
        preferences["semanticDedupReview"] = json!(true);
        store
            .replace_collection("preferences", 0, &preferences)
            .unwrap();
        let result = review_dedup(app.handle(), &state, candidate, reviewer).unwrap();
        assert_eq!(result["duplicate"], true);
        assert_eq!(result["status"], "pending_dedup");
        let (status, original_id): (String, i64) = store
            .conn
            .query_row(
                "SELECT review_status,duplicate_of FROM practice_bank_items WHERE id=?1",
                params![candidate],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(status, "pending_dedup");
        assert_eq!(original_id, original);
        let record: String = store
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key=?1",
                params![format!("practice.bank_dedup_review.{candidate}")],
                |row| row.get(0),
            )
            .unwrap();
        assert!(record.contains("review-model"));
        let page = bank::list(&state, None, None, None, None, None, None, None).unwrap();
        assert_eq!(
            page["items"][1]["dedupAdvice"]["reviewerModel"],
            "review-model"
        );
        assert_eq!(upstream.request_count(), 1);
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[test]
    fn difficulty_source_cache_expires_and_rejects_invalid_timestamps() {
        let current = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
        assert!(cache_fresh(&current));
        assert!(!cache_fresh("2000-01-01T00:00:00Z"));
        assert!(!cache_fresh("invalid"));
    }
}
