use super::{now, PracticeState};
use crate::backend::commands::emit;
use crate::backend::error::{BackendError, Result};
use crate::backend::providers::{self, ChatMessage};
use crate::backend::store::Store;
use crate::backend::web;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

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

pub fn review<R: Runtime>(
    app: &AppHandle<R>,
    state: &PracticeState,
    item_id: i64,
    reviewer_provider: String,
) -> Result<Value> {
    let store = state.store()?;
    let(item,kind,_plan,source_provider)=store.conn.query_row("SELECT practice_bank_items.prompt,kind,practice_bank_items.plan_id,learning_plans.provider_id FROM practice_bank_items JOIN learning_plans ON learning_plans.id=practice_bank_items.plan_id WHERE practice_bank_items.id=?1",params![item_id],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,i64>(2)?,row.get::<_,String>(3)?))).optional()?.ok_or_else(||BackendError::new("not_found","题库题不存在"))?;
    if ["choice", "fill"].contains(&kind.as_str()) {
        store.conn.execute(
            "UPDATE practice_bank_items SET review_status='reviewed',updated_at=?1 WHERE id=?2",
            params![now()?, item_id],
        )?;
        return Ok(json!({"itemId":item_id,"status":"reviewed","method":"program"}));
    }
    if reviewer_provider == source_provider {
        return Err(BackendError::new(
            "same_model_review",
            "主观题复核必须选择与命题不同的供应商档案",
        ));
    }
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
        "UPDATE practice_bank_items SET review_status=?1,updated_at=?2 WHERE id=?3",
        params![if pass { "reviewed" } else { "rejected" }, now()?, item_id],
    )?;
    Ok(
        json!({"itemId":item_id,"status":if pass{"reviewed"}else{"rejected"},"reason":reason,"method":"independent_model"}),
    )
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
    let query = format!("{subject} 题目 难度 评价");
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

    #[test]
    fn request_generation_changes_with_content_revision() {
        assert_ne!(
            revision_id("2026-01-01T00:00:00Z"),
            revision_id("2026-01-01T00:00:01Z")
        );
        assert_eq!(revision_id("same"), revision_id("same"));
        assert_eq!(revision_id("same").len(), 16);
    }
}
