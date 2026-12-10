mod archive;
pub mod commands;
#[cfg(test)]
mod tests;
mod transfer;

use super::commands::emit;
use super::error::Result;
use super::learning::LearningState;
use super::store::Store;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Runtime};

#[cfg(test)]
pub(crate) use archive::TABLES;
pub use archive::{BackupPreview, BackupResult};

pub fn export<R: Runtime>(
    app: &AppHandle<R>,
    store: &Store,
    state: &LearningState,
    destination: &Path,
) -> Result<BackupResult> {
    archive::export(app, store, state, destination)
}

pub fn preview(state: &LearningState, store: &Store, path: &Path) -> Result<BackupPreview> {
    // 13#19：预演跑导入同款 dry_run（回滚事务），ID 冲突与引用断链
    // 提前在预览阶段报出真实原因，而不是“预览可导入、导入最后一步失败”
    let mut backup = archive::open(path, state)?;
    // 102#4：dry_run 与导入共用 import_rows，跳行/置空警告随预览返回
    let (_, warnings) = transfer::dry_run(&mut backup, store, state)?;
    let mut preview = backup.preview()?;
    preview.warnings = warnings;
    Ok(preview)
}

pub fn import<R: Runtime>(
    app: &AppHandle<R>,
    store: &Store,
    state: &LearningState,
    path: &Path,
) -> Result<Value> {
    let mut backup = archive::open(path, state)?;
    let (counts, import_warnings) = transfer::import(&mut backup, store, state)?;
    // P-035：导入告警分两类，原实现把两类混入同一数组——transfer 层的
    // 跳行/请求列置空/同名账号合并与原件缺失是不可逆的数据降级（重启不会
    // 改变），只有九域 recover 失败才会在重启时由常规 recover 补跑。前端
    // 对整个数组套用「重启后自动重试」模板，与事实相反。
    let mut degradation_warnings: Vec<String> = import_warnings;
    let mut retry_warnings: Vec<String> = Vec::new();
    // 57#3：导入后校验资料行有对应原件（随档携带或本机已有）——导出时的
    // 缺失只留在导出回执，恢复方原先拿到「数据行在、文件缺」的档案毫无
    // 提示；现在按 backupImportWarnings 显式列出
    {
        let root = state
            .workspace_path()
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let bundled: std::collections::HashSet<&str> = backup
            .manifest
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        let mut statement = store
            .conn
            .prepare("SELECT sha256, kind FROM materials WHERE sha256 IS NOT NULL")?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(statement);
        let mut missing_originals: Vec<String> = rows
            .into_iter()
            .filter_map(|(sha256, kind)| {
                let relative =
                    format!("materials/originals/{sha256}.{}", kind.to_ascii_lowercase());
                (!bundled.contains(relative.as_str()) && !root.join(&relative).exists())
                    .then_some(relative)
            })
            .collect();
        missing_originals.sort();
        missing_originals.dedup();
        if !missing_originals.is_empty() {
            let preview: Vec<&str> = missing_originals
                .iter()
                .take(3)
                .map(String::as_str)
                .collect();
            degradation_warnings.push(format!(
                "{} 份资料的原件不在备份与本机（导出时缺失或内容不符被跳过），预览与导出该原件会失败：{}{}",
                missing_originals.len(),
                preview.join("、"),
                if missing_originals.len() > 3 { " 等" } else { "" }
            ));
        }
    }
    // P-035：分享索引重建只在导入路径里跑（启动流程不调用），失败后不会
    // 被重启补跑——归入「不会自动恢复」一类
    if let Err(error) = super::sharing::reindex(&super::sharing::SharingState::new(state)) {
        degradation_warnings.push(format!("分享索引重建失败：{}", error.message));
    }
    let files = backup.manifest.files.len();
    let event = Store::event(
        &store.conn,
        "backup.imported",
        json!({"counts": counts, "files": files, "appendOnly": true}),
    )?;
    emit(app, &event);
    // 13#20：数据已在导入事务提交后落盘；后续恢复步骤失败不再把整条
    // import 报为失败（用户按提示重试会造成全量重复追加），改为在
    // 快照状态里附警告，应用重启时的常规 recover 会补跑这些步骤
    for (name, result) in [
        ("learning", super::learning::recover(app, state).map(|_| ())),
        (
            "agent",
            super::agent::recover(
                app,
                &super::agent::AgentState::new(
                    state.database_path(),
                    &state.provider_state(),
                    state,
                ),
            )
            .map(|_| ()),
        ),
        (
            "practice",
            super::practice::recover(
                app,
                &super::practice::PracticeState::new(
                    state.database_path(),
                    &state.provider_state(),
                    state,
                ),
            )
            .map(|_| ()),
        ),
        (
            "proactive",
            super::engagement::recover_proactive(
                app,
                &super::engagement::EngagementState::new(state),
            )
            .map(|_| ()),
        ),
        (
            "projects",
            super::projects::recover(app, &super::projects::ProjectState::new(state)).map(|_| ()),
        ),
        (
            "knowledge",
            super::knowledge::recover(
                app,
                &super::knowledge::KnowledgeState::new(
                    state.database_path(),
                    &state.provider_state(),
                    &state.material_state(),
                ),
            )
            .map(|_| ()),
        ),
        (
            "providers",
            super::providers::recover_chats(app, &state.provider_state()).map(|_| ()),
        ),
        (
            "routing",
            super::providers::routing::recover(app, &state.provider_state()).map(|_| ()),
        ),
        (
            "materials",
            super::materials::recover(app, &state.material_state()).map(|_| ()),
        ),
        (
            "sync",
            super::sync::recover(app, &super::sync::SyncService::new(state)).map(|_| ()),
        ),
    ] {
        if let Err(error) = result {
            // P-035：这九域的失败才会在重启时被常规 recover 补跑
            retry_warnings.push(format!("{name} 恢复未完成：{}", error.message));
        }
    }
    let mut snapshot = store.app_state()?;
    // P-035：两类告警分列两个键——backupImportWarnings 是不会自动恢复的
    // 数据降级，backupImportRetryWarnings 是重启后自动重试的恢复失败
    if !degradation_warnings.is_empty() {
        snapshot["backupImportWarnings"] = json!(degradation_warnings);
    }
    if !retry_warnings.is_empty() {
        snapshot["backupImportRetryWarnings"] = json!(retry_warnings);
    }
    Ok(snapshot)
}
