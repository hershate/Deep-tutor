use super::error::Result;
use super::store::{BackendEvent, Collection, Mutation};
#[cfg(test)]
use super::store::{EventPage, Store};
use super::BackendState;
use serde_json::Value;
#[cfg(test)]
use std::sync::MutexGuard;
use tauri::{AppHandle, Emitter, Runtime, State};

#[cfg(test)]
fn store<'a>(state: &'a State<'_, BackendState>) -> Result<MutexGuard<'a, Store>> {
    // 73#16：锁中毒（持锁线程 panic unwind）恢复而非永久拒绝——rusqlite
    // 事务在 unwind 时 Drop 回滚，连接保持一致，可安全复用
    Ok(state
        .store
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()))
}

/// 80#1：写路径轻量回执——只回 versions/lastEventId/workspaceId，不再整包
/// 返回全部集合（写放大 ×2 的下载半边；UI 由本地构造快照即时更新，
/// 后续事件仍走去抖全量快照兜底一致）
fn light_receipt(mutation: Mutation) -> Result<Value> {
    use serde_json::json;
    Ok(json!({
        "versions": mutation.state.get("versions").cloned().unwrap_or(Value::Null),
        "lastEventId": mutation.state.get("lastEventId").cloned().unwrap_or(json!(0)),
        "workspaceId": mutation.state.get("workspaceId").cloned().unwrap_or(json!(0)),
    }))
}

fn finish<R: Runtime>(app: &AppHandle<R>, mutation: Mutation) -> Result<Value> {
    if let Some(event) = mutation.event {
        emit(app, &event);
    }
    Ok(mutation.state)
}

pub(crate) fn emit<R: Runtime>(app: &AppHandle<R>, event: &BackendEvent) {
    if let Err(error) = app.emit("backend://event", event) {
        eprintln!("backend event {} delivery failed: {error}", event.kind);
    }
}

// 72#2：资源管理器定位从前端插件权限收回后端——原先 WebView 持有
// opener:allow-reveal-item-in-dir（无 scope），被注入脚本可定位本机任意
// 路径。现仅放行两类目标：当前工作区数据根（设置页入口）与本进程近期
// 真实写出过的导出回执（reveal::TTL 24h/上限 64 条）
#[tauri::command]
pub fn reveal_path<R: Runtime>(
    app: AppHandle<R>,
    startup: State<'_, crate::startup::StartupState>,
    path: String,
) -> Result<()> {
    use tauri_plugin_opener::OpenerExt;
    let target = super::lexical_absolute(std::path::Path::new(&path));
    let data_root = super::lexical_absolute(&startup.data_root());
    if !super::reveal::is_known(&target) && target != data_root {
        return Err(super::error::BackendError::new(
            "reveal_not_allowed",
            "只能定位数据目录或本应用刚导出的文件",
        ));
    }
    app.opener()
        .reveal_item_in_dir(&target)
        .map_err(|_| super::error::BackendError::new("reveal_failed", "资源管理器定位失败"))
}

// 103#6：读路径全量重建（四集合全读 + preferences 反序列化，90#9 注释
// 自述的成本）原先同步命令在主线程执行——事件密集期每个 120ms 去抖簇
// 一次 getAppState，主线程反复被全量重建占用；移后台（读类 principal
// 用 _existing）
#[tauri::command(async)]
pub async fn bootstrap<R: Runtime + 'static>(app: AppHandle<R>) -> Result<Value> {
    let principal = super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::security::with_principal(principal, || {
            use tauri::Manager;
            let state = app.state::<BackendState>();
            let guard = state
                .store
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.bootstrap()
        })
    })
    .await
    .map_err(|_| super::error::BackendError::new("internal_error", "状态读取任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn get_app_state<R: Runtime + 'static>(app: AppHandle<R>) -> Result<Value> {
    let principal = super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::security::with_principal(principal, || {
            use tauri::Manager;
            let state = app.state::<BackendState>();
            let guard = state
                .store
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.app_state()
        })
    })
    .await
    .map_err(|_| super::error::BackendError::new("internal_error", "状态读取任务执行异常终止"))?
}

// 127#1：get_collection 是重读命令（notes/projects 万条级全量读 + 逐行
// 反序列化）却仍是同步命令在主线程执行——Community 页事件密集期反复
// 触发，窗口冻结面随数据量线性放大；移后台对齐 103#6（读类 principal
// 用 _existing）
#[tauri::command(async)]
pub async fn get_app_state_versions<R: Runtime + 'static>(app: AppHandle<R>) -> Result<Value> {
    let principal = super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::security::with_principal(principal, || {
            use tauri::Manager;
            let state = app.state::<BackendState>();
            let guard = state
                .store
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.state_versions()
        })
    })
    .await
    .map_err(|_| {
        super::error::BackendError::new("internal_error", "状态版本读取任务执行异常终止")
    })?
}

#[tauri::command(async)]
pub async fn get_collection<R: Runtime + 'static>(
    app: AppHandle<R>,
    namespace: String,
) -> Result<Collection> {
    let principal = super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::security::with_principal(principal, || {
            use tauri::Manager;
            let state = app.state::<BackendState>();
            let guard = state
                .store
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.collection(&namespace)
        })
    })
    .await
    .map_err(|_| super::error::BackendError::new("internal_error", "状态读取任务执行异常终止"))?
}

// 127#2：replace_collection 是高频写路径（打字保存/勾选任务）却在主线程
// 串行完成「读旧全量+校验重序列化+删全表+重插全表」——万条集合时冻结
// 窗口达数百毫秒-秒级；移后台对齐 reset_application（73#10），写路径带
// principal 传播（114#1 口径）
#[tauri::command(async)]
pub async fn replace_collection<R: Runtime + 'static>(
    app: AppHandle<R>,
    namespace: String,
    expected_revision: i64,
    value: Value,
) -> Result<Value> {
    let principal = super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::security::with_principal(principal, || {
            // 锁作用域收敛：emit 必须在 MutexGuard 释放后执行——事件监听
            // 回调（含前端快照校准与测试断言）会再次 lock 同一把锁
            let mutation = {
                use tauri::Manager;
                let state = app.state::<BackendState>();
                let guard = state
                    .store
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.replace_collection(&namespace, expected_revision, &value)?
            };
            if let Some(event) = &mutation.event {
                emit(&app, event);
            }
            light_receipt(mutation)
        })
    })
    .await
    .map_err(|_| super::error::BackendError::new("internal_error", "状态写入任务执行异常终止"))?
}

// 141#2：save_draft/get_draft/delete_draft 与 127#2 的 replace_collection 同
// 症状——同步命令在主线程取全局 store 互斥锁，备份导入/重置（spawn_blocking
// 持锁可达数十秒）期间打字自动保存把主线程堵死（>5s 被 Windows 标「未响应」）；
// 移后台对齐 127#2（principal 传播同口径）
#[tauri::command(async)]
pub async fn save_draft<R: Runtime + 'static>(
    app: AppHandle<R>,
    id: String,
    value: Value,
    expected_revision: Option<i64>,
) -> Result<Value> {
    let principal = super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::security::with_principal(principal, || {
            // 锁作用域收敛：emit 必须在 MutexGuard 释放后执行（127#2 同款）
            let mutation = {
                use tauri::Manager;
                let state = app.state::<BackendState>();
                let guard = state
                    .store
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.put_draft(&id, &value, expected_revision)?
            };
            if let Some(event) = &mutation.event {
                emit(&app, event);
            }
            light_receipt(mutation)
        })
    })
    .await
    .map_err(|_| super::error::BackendError::new("internal_error", "草稿保存任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn get_draft<R: Runtime + 'static>(app: AppHandle<R>, id: String) -> Result<Collection> {
    let principal = super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::security::with_principal(principal, || {
            use tauri::Manager;
            let state = app.state::<BackendState>();
            let guard = state
                .store
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.draft(&id)
        })
    })
    .await
    .map_err(|_| super::error::BackendError::new("internal_error", "草稿读取任务执行异常终止"))?
}

#[tauri::command(async)]
pub async fn delete_draft<R: Runtime + 'static>(app: AppHandle<R>, id: String) -> Result<Value> {
    let principal = super::security::session_principal_existing(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::security::with_principal(principal, || {
            // 锁作用域收敛：emit 必须在 MutexGuard 释放后执行（127#2 同款）
            let mutation = {
                use tauri::Manager;
                let state = app.state::<BackendState>();
                let guard = state
                    .store
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.delete_draft(&id)?
            };
            if let Some(event) = &mutation.event {
                emit(&app, event);
            }
            light_receipt(mutation)
        })
    })
    .await
    .map_err(|_| super::error::BackendError::new("internal_error", "草稿删除任务执行异常终止"))?
}

// 73#10/73#14：停机集合改用 guard::stop_all（原先六个串行 `?` 首败即弃、
// 漏 materials/focus 两域且与 guard 注释宣称的「同一实现」不符）；
// reset 大事务 + remove_dir_all 整目录删除（上限 ~10GB）移后台线程，
// 不再在主线程冻结秒到数十秒
#[tauri::command(async)]
pub async fn reset_application<R: Runtime + 'static>(app: AppHandle<R>) -> Result<Value> {
    use tauri::Manager;
    let principal = super::security::session_principal(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        super::security::with_principal(principal, || {
            let state = app.state::<BackendState>();
            // P-012：停机后的任何失败出口都必须复位闸门并恢复后台（决策
            // 25：操作失败≠后台停机）——原先 stop_all/凭据枚举/快照/清理任一
            // 失败即早退，资料解析闸门停在关闭（同会话新导入永远「排队中」）、
            // 同步调度器停摆、崩溃残留 running 行不翻行，直到进程重启或
            // 下一次成功重置。失败一律走统一恢复点（与维护/备份同口径）
            let outcome = (|| -> Result<Value> {
                // REVIEW：停机在切换写锁之外——stop_all 最坏约 50s（sync 域
                // deadline，73#9），而 guard 在每条 IPC 派发瞬间都要取
                // WORKSPACE_SWITCH 读锁，写锁在位期间全应用 IPC 被阻塞，
                // 重置这种用户日常路径会表现为「整体无响应」
                super::security::guard::stop_all(&state)?;
                // 150#9：与登录切换互斥——guard 的 WORKSPACE_SWITCH 读锁只在
                // IPC 派发瞬间持有，不覆盖本命令体；命令体先 stop_all 再取
                // store 锁，其间可发生工作区切换，导致清空另一用户的工作区。
                // 持切换写锁直到重置结束（与 PAT 认证路径同口径）
                super::security::guard::exclusive(|| -> Result<Value> {
                    // 150#9：进入关键段时复核工作区归属——命令发起后可能发生过
                    // 切换，此时不得清空另一用户的工作区
                    super::security::guard::ensure_workspace(&app, principal)?;
                    let provider_ids = super::providers::credential_ids(&state.providers)?;
                    let backup = super::materials::prepare_reset(&state.materials)?;
                    let result = {
                        state
                            .store
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .reset()
                    };
                    match result {
                        Ok(mutation) => {
                            let file_result =
                                super::materials::finish_reset(&state.materials, backup, true);
                            let credential_result = super::providers::purge_credentials(
                                &state.providers,
                                &provider_ids,
                            );
                            file_result?;
                            credential_result?;
                            super::plugins::reset_files(&state.plugins)?;
                            // 65#2：reset 清空了 agent/sync 两域表行，但两目录的文件原先
                            // 不在任何清理面——「数据已清空」后 scratch 产物与同步副本仍
                            // 在盘上。成功路径尽力删除两目录；失败的残留由孤儿扫描兜底
                            // 73#10：目录删除（上限 ~10GB）移后台一次性线程——reset
                            // 返回不等删除完成，失败仅孤儿扫描兜底
                            if let Some(user_root) = state.learning.workspace_path().parent() {
                                let agent_dir = user_root.join("agent-workspaces");
                                let sync_dir = user_root.join("sync");
                                std::thread::spawn(move || {
                                    let _ = std::fs::remove_dir_all(agent_dir);
                                    let _ = std::fs::remove_dir_all(sync_dir);
                                });
                            }
                            // 107#1：重置停机后同样走统一恢复点——复位资料解析闸门，
                            // 同会话内新库可继续解析（原先进程不重启就静默停摆）
                            super::security::guard::resume_background(&app);
                            finish(&app, mutation)
                        }
                        Err(error) => {
                            super::materials::finish_reset(&state.materials, backup, false)?;
                            Err(error)
                        }
                    }
                })?
            })();
            // P-012：失败出口统一恢复后台——成功路径已在临界段内调用
            // resume_background（107#1），失败路径在此补齐，闸门与调度器
            // 不因一次失败的重置而永久停摆
            if outcome.is_err() {
                super::security::guard::resume_background(&app);
            }
            outcome
        })
    })
    .await
    .map_err(|_| super::error::BackendError::new("internal_error", "重置任务执行异常终止"))?
}

#[cfg(test)]
#[tauri::command]
pub fn events_since(state: State<'_, BackendState>, last_id: i64) -> Result<EventPage> {
    store(&state)?.events_since(last_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};
    use tauri::ipc::{CallbackFn, InvokeBody};
    use tauri::webview::InvokeRequest;
    use tauri::{Listener, Manager, WebviewWindowBuilder};

    fn test_app() -> tauri::App<tauri::test::MockRuntime> {
        let materials = crate::backend::materials::MaterialState::for_tests().unwrap();
        let app = tauri::test::mock_builder()
            .manage(BackendState {
                store: Mutex::new(Store::new(materials.test_database_path()).unwrap()),
                materials,
                providers: crate::backend::providers::ProviderState::for_tests().unwrap(),
                learning: crate::backend::learning::LearningState::for_tests().unwrap(),
                agent: crate::backend::agent::AgentState::for_tests().unwrap(),
                practice: crate::backend::practice::PracticeState::for_tests().unwrap(),
                review: crate::backend::review::ReviewState::for_tests().unwrap(),
                knowledge: crate::backend::knowledge::KnowledgeState::for_tests().unwrap(),
                community: crate::backend::community::CommunityState::for_tests().unwrap(),
                plugins: crate::backend::plugins::PluginState::for_tests().unwrap(),
                sharing: crate::backend::sharing::SharingState::for_tests().unwrap(),
            })
            .invoke_handler(tauri::generate_handler![
                bootstrap,
                get_app_state,
                get_app_state_versions,
                get_collection,
                replace_collection,
                events_since,
                reset_application,
                crate::backend::materials::commands::import_material_files,
                crate::backend::materials::commands::import_material_archive,
                crate::backend::materials::commands::import_material_text,
                crate::backend::materials::commands::list_materials,
                crate::backend::materials::commands::get_material,
                crate::backend::materials::commands::get_material_media_info,
                crate::backend::materials::commands::read_material_media_chunk,
                crate::backend::materials::commands::verify_material_media,
                crate::backend::materials::commands::enqueue_material_parse,
                crate::backend::materials::commands::cancel_material_parse,
                crate::backend::materials::commands::delete_material,
                crate::backend::materials::commands::export_material_original,
                crate::backend::materials::commands::export_material_text,
                crate::backend::engagement::commands::get_learning_profile,
                crate::backend::engagement::commands::save_learning_profile,
                crate::backend::providers::commands::export_usage_csv_file,
                crate::backend::plugins::commands::save_plugin_asset,
            ])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        app
    }

    fn ipc(
        app: &tauri::App<tauri::test::MockRuntime>,
        command: &str,
        arguments: Value,
    ) -> std::result::Result<Value, Value> {
        let window = app.get_webview_window("main").unwrap();
        tauri::test::get_ipc_response(
            &window,
            InvokeRequest {
                cmd: command.to_string(),
                callback: CallbackFn(0),
                error: CallbackFn(1),
                url: "http://tauri.localhost".parse().unwrap(),
                body: InvokeBody::Json(arguments),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.to_string(),
            },
        )
        .map(|body| body.deserialize::<Value>().unwrap())
    }

    /// 46#2：二进制应答命令（tauri::ipc::Response）的 IPC 级读取——
    /// mock 通道返回 InvokeBody::Raw，JSON 反序列化只得 Null
    fn ipc_raw(
        app: &tauri::App<tauri::test::MockRuntime>,
        command: &str,
        arguments: Value,
    ) -> std::result::Result<Vec<u8>, Value> {
        let window = app.get_webview_window("main").unwrap();
        tauri::test::get_ipc_response(
            &window,
            InvokeRequest {
                cmd: command.to_string(),
                callback: CallbackFn(0),
                error: CallbackFn(1),
                url: "http://tauri.localhost".parse().unwrap(),
                body: InvokeBody::Json(arguments),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.to_string(),
            },
        )
        .map(|body| match body {
            tauri::ipc::InvokeResponseBody::Raw(bytes) => bytes,
            tauri::ipc::InvokeResponseBody::Json(value) => serde_json::to_vec(&value).unwrap(),
        })
    }

    #[test]
    fn ipc_emits_committed_events_and_typed_errors() {
        let app = test_app();
        assert_eq!(
            ipc(&app, "bootstrap", json!({})).unwrap()["tasks"],
            json!([])
        );
        let received = Arc::new(Mutex::new(Vec::new()));
        let received_events = Arc::clone(&received);
        let event_app = app.handle().clone();
        app.listen("backend://event", move |message| {
            let event: Value = serde_json::from_str(message.payload()).unwrap();
            let state = event_app.state::<BackendState>();
            let tasks = state
                .store
                .lock()
                .unwrap()
                .collection("tasks")
                .unwrap()
                .value;
            received_events
                .lock()
                .unwrap()
                .push(json!({"event": event, "tasks": tasks}));
        });
        let task = json!({"id": 1, "title": "IPC 任务", "subject": "数学", "duration": 20, "done": false, "kind": "学习"});
        let state = ipc(
            &app,
            "replace_collection",
            json!({
                "namespace": "tasks", "expectedRevision": 0, "value": [task]
            }),
        )
        .unwrap();
        assert_eq!(state["lastEventId"], 1);
        // 80#1：写路径返回轻量回执——不再整包回全部集合
        assert!(state.get("tasks").is_none());
        let versions = ipc(&app, "get_app_state_versions", json!({})).unwrap();
        assert_eq!(versions["versions"]["tasks"], 1);
        assert_eq!(versions["lastEventId"], 1);
        assert!(versions.get("tasks").is_none());
        let collection = ipc(&app, "get_collection", json!({"namespace": "tasks"})).unwrap();
        assert_eq!(collection["revision"], 1);
        assert_eq!(collection["value"][0]["title"], "IPC 任务");
        let observed = received.lock().unwrap();
        assert_eq!(observed.len(), 1);
        assert_eq!(observed[0]["event"]["id"], 1);
        assert_eq!(observed[0]["event"]["kind"], "state.changed");
        assert_eq!(observed[0]["event"]["payload"]["namespace"], "tasks");
        assert_eq!(observed[0]["tasks"][0]["title"], "IPC 任务");
        drop(observed);

        let page = ipc(&app, "events_since", json!({"lastId": 0})).unwrap();
        assert_eq!(page["events"].as_array().unwrap().len(), 1);
        assert_eq!(page["events"][0]["id"], 1);
        assert_eq!(page["hasMore"], false);
        let error = ipc(
            &app,
            "replace_collection",
            json!({
                "namespace": "tasks", "expectedRevision": 0, "value": []
            }),
        )
        .unwrap_err();
        assert_eq!(error["code"], "revision_conflict");
        assert_eq!(received.lock().unwrap().len(), 1);
        assert_eq!(
            ipc(&app, "events_since", json!({"lastId": 1})).unwrap()["events"],
            json!([])
        );

        let reset = ipc(&app, "reset_application", json!({})).unwrap();
        assert_eq!(reset["tasks"], json!([]));
        assert_eq!(reset["lastEventId"], 2);
        assert_eq!(received.lock().unwrap().len(), 2);
    }

    #[test]
    fn reset_removes_historical_event_payloads_and_keeps_monotonic_ids() {
        let app = test_app();
        let state = app.state::<BackendState>();
        let previous = {
            let store = state.store.lock().unwrap();
            Store::event(
                &store.conn,
                "provider.chat_delta",
                json!({"requestId":"private-request","text":"不应保留的模型内容","reasoning":false}),
            )
            .unwrap()
            .id
        };
        let reset = ipc(&app, "reset_application", json!({})).unwrap();
        assert!(reset["lastEventId"].as_i64().unwrap() > previous);
        let store = state.store.lock().unwrap();
        let remaining: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM events", [], |row| row.get(0))
            .unwrap();
        assert_eq!(remaining, 1);
        let kind: String = store
            .conn
            .query_row("SELECT kind FROM events", [], |row| row.get(0))
            .unwrap();
        assert_eq!(kind, "application.reset");
        let leaked: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM events WHERE payload LIKE '%不应保留的模型内容%'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(leaked, 0);
    }

    // 65#2：reset 成功后 agent-workspaces 与 sync 目录的文件证据一并清除
    #[test]
    fn reset_application_clears_agent_and_sync_directories() {
        let app = test_app();
        let user_root = app
            .state::<BackendState>()
            .learning
            .workspace_path()
            .parent()
            .unwrap()
            .to_path_buf();
        std::fs::create_dir_all(user_root.join("agent-workspaces/9/scratch")).unwrap();
        std::fs::write(user_root.join("agent-workspaces/9/scratch/a.json"), "{}").unwrap();
        std::fs::create_dir_all(user_root.join("sync")).unwrap();
        std::fs::write(user_root.join("sync/sync-1-0.json"), "{}").unwrap();
        ipc(&app, "reset_application", json!({})).unwrap();
        // 73#10：目录删除移后台一次性线程（上限 ~10GB，不再阻塞命令返回）——
        // 有界轮询等待删除完成
        let mut cleared = false;
        for _ in 0..200 {
            if !user_root.join("agent-workspaces").exists() && !user_root.join("sync").exists() {
                cleared = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(cleared, "后台目录删除未在限时内完成");
        assert!(!user_root.join("agent-workspaces").exists());
        assert!(!user_root.join("sync").exists());
    }

    /// P-012：重置失败出口必须复位闸门并恢复后台（决策 25：操作失败≠后台
    /// 停机）——原先 stop_all/凭据枚举/快照/清理任一失败即早退，资料解析
    /// 闸门停在关闭（同会话新导入永远「排队中」）、同步调度器停摆，崩溃
    /// 残留的 running 行不翻行，直到进程重启或下一次成功重置。
    #[test]
    fn reset_failure_restores_the_materials_gate() {
        // 装配与生产同口径：materials 与 learning 共用同一个 MaterialState
        // （闸门是 Arc<AtomicBool>，统一恢复点走 learning.material_state()）
        let guard = tempfile::tempdir().unwrap();
        let path = guard.path().join("app.db");
        let materials = crate::backend::materials::MaterialState::new(&path).unwrap();
        let probe = materials.shared();
        let providers = crate::backend::providers::ProviderState::for_tests().unwrap();
        let learning = crate::backend::learning::LearningState::new(&path, &providers, &materials);
        let app = tauri::test::mock_builder()
            .manage(BackendState {
                store: Mutex::new(Store::new(&path).unwrap()),
                materials: materials.shared(),
                providers: providers.shared(),
                learning: learning.shared(),
                agent: crate::backend::agent::AgentState::new(&path, &providers, &learning),
                practice: crate::backend::practice::PracticeState::new(
                    &path, &providers, &learning,
                ),
                review: crate::backend::review::ReviewState::new(&path, &learning),
                knowledge: crate::backend::knowledge::KnowledgeState::new(
                    &path, &providers, &materials,
                ),
                community: crate::backend::community::CommunityState::new(&path),
                plugins: crate::backend::plugins::PluginState::new(&path).unwrap(),
                sharing: crate::backend::sharing::SharingState::new(&learning),
            })
            .invoke_handler(tauri::generate_handler![reset_application])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        // 注入确定性失败：插件根路径换成普通文件——plugins::reset_files 的
        // remove_dir_all 必然报错，重置在清库之后失败
        let plugins_root = app.state::<BackendState>().plugins.root_for_tests();
        std::fs::remove_dir_all(&plugins_root).unwrap();
        std::fs::write(&plugins_root, b"not a directory").unwrap();
        let error = ipc(&app, "reset_application", json!({})).unwrap_err();
        assert_eq!(error["code"], "storage_failed", "{error}");
        assert!(
            probe.accepting_gate(),
            "重置失败后资料解析闸门必须复位（决策 25：操作失败≠后台停机）"
        );
    }

    // 65#6：被项目版本引用的资料删除须友好拒绝，不得静默 SET NULL 断链
    #[test]
    fn delete_material_referenced_by_project_version_is_rejected() {
        let app = test_app();
        let created = ipc(
            &app,
            "import_material_text",
            json!({"title": "被项目引用", "content": "版本证据"}),
        )
        .unwrap();
        let id = created["material"]["id"].as_i64().unwrap();
        {
            let state = app.state::<BackendState>();
            let store = state.store.lock().unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO project_versions (project_id, version_number, content, material_id, status, attempt, provider_id, created_at, updated_at) VALUES (1, 1, '版本', ?1, 'ready', 1, 'p1', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    rusqlite::params![id],
                )
                .unwrap();
        }
        let error = ipc(&app, "delete_material", json!({"id": id})).unwrap_err();
        assert_eq!(error["code"], "material_in_use");
        assert!(error["message"].as_str().unwrap().contains("项目版本"));
    }

    // 65#5：导出目的地位于当前数据根或旧默认目录内均拒绝（迁移后旧默认
    // 目录仍存历史库与原件）
    #[test]
    fn export_destination_inside_default_root_is_rejected() {
        let app = test_app();
        let data_root = tempfile::tempdir().unwrap();
        let default_root = tempfile::tempdir().unwrap();
        app.manage(crate::startup::StartupState::for_tests(
            data_root.path(),
            default_root.path(),
        ));
        let error = ipc(
            &app,
            "export_usage_csv_file",
            json!({"destination": data_root.path().join("usage.csv").to_string_lossy()}),
        )
        .unwrap_err();
        assert_eq!(error["code"], "unsafe_export_destination");
        let error = ipc(
            &app,
            "export_usage_csv_file",
            json!({"destination": default_root.path().join("usage.csv").to_string_lossy()}),
        )
        .unwrap_err();
        assert_eq!(error["code"], "unsafe_export_destination");
        let outside = tempfile::tempdir().unwrap();
        ipc(
            &app,
            "export_usage_csv_file",
            json!({"destination": outside.path().join("usage.csv").to_string_lossy()}),
        )
        .unwrap();
    }

    // P-056：父目录不存在时仍须拒绝——canonicalize 产出 `\\?\` verbatim 前缀，
    // 词法回退形态无此前缀，按组件精确比较恒不匹配，遏制曾被绕过，数据根内
    // 可新建子目录并写盘
    #[test]
    fn export_destination_with_missing_parent_inside_root_is_rejected() {
        let app = test_app();
        let data_root = tempfile::tempdir().unwrap();
        let default_root = tempfile::tempdir().unwrap();
        app.manage(crate::startup::StartupState::for_tests(
            data_root.path(),
            default_root.path(),
        ));
        let error = ipc(
            &app,
            "export_usage_csv_file",
            json!({"destination": data_root.path().join("尚未创建").join("导出.csv").to_string_lossy()}),
        )
        .unwrap_err();
        assert_eq!(error["code"], "unsafe_export_destination");
        let error = ipc(
            &app,
            "export_usage_csv_file",
            json!({"destination": default_root.path().join("尚未创建").join("导出.csv").to_string_lossy()}),
        )
        .unwrap_err();
        assert_eq!(error["code"], "unsafe_export_destination");
        // 数据根之外的同形路径仍放行
        let outside = tempfile::tempdir().unwrap();
        ipc(
            &app,
            "export_usage_csv_file",
            json!({"destination": outside.path().join("尚未创建").join("导出.csv").to_string_lossy()}),
        )
        .unwrap();
    }

    // 64#1：取消解析的 IPC 全链——queued 态取消立即转 cancelled，队列恢复
    // 后不复活；无任务时类型化拒绝
    #[test]
    fn cancel_material_parse_ipc_handles_queued_and_idle_states() {
        let app = test_app();
        let created = ipc(
            &app,
            "import_material_text",
            json!({"title": "待取消.txt", "content": "取消正文"}),
        )
        .unwrap();
        let id = created["material"]["id"].as_i64().unwrap();
        {
            let state = app.state::<BackendState>();
            crate::backend::materials::pause_queue_for_tests(&state.materials, true);
        }
        ipc(&app, "enqueue_material_parse", json!({"id": id})).unwrap();
        let cancelling = ipc(&app, "cancel_material_parse", json!({"id": id})).unwrap();
        // 任务已注册运行旗标（worker 暂停在 pause 上）——取消先落 cancelling，
        // 由 worker 恢复执行时确认旗标并转终态
        assert_eq!(cancelling["status"], "cancelling");
        {
            let state = app.state::<BackendState>();
            crate::backend::materials::pause_queue_for_tests(&state.materials, false);
        }
        crate::backend::materials::wait_for_idle(&app.state::<BackendState>().materials).unwrap();
        let detail = ipc(&app, "get_material", json!({"id": id})).unwrap();
        assert_eq!(detail["status"], "cancelled");
        let error = ipc(&app, "cancel_material_parse", json!({"id": id})).unwrap_err();
        assert_eq!(error["code"], "no_active_job");
    }

    // 64#2：原件导出 IPC 链——回执与落盘一致、目的地遏制、原件被同长度
    // 篡改后哈希复核拒绝
    #[test]
    fn export_material_original_ipc_checks_destination_and_hash() {
        let app = test_app();
        let created = ipc(
            &app,
            "import_material_text",
            json!({"title": "原件导出.txt", "content": "原件证据"}),
        )
        .unwrap();
        let id = created["material"]["id"].as_i64().unwrap();
        let sha = created["material"]["sha256"].as_str().unwrap().to_string();
        let guard = tempfile::tempdir().unwrap();
        let destination = guard.path().join("original.txt");
        let receipt = ipc(
            &app,
            "export_material_original",
            json!({"id": id, "destination": destination.to_string_lossy()}),
        )
        .unwrap();
        let written = std::fs::read(&destination).unwrap();
        assert_eq!(written, "原件证据".as_bytes());
        assert_eq!(receipt["bytes"], json!(written.len()));
        assert_eq!(receipt["sha256"], json!(sha));
        // 二道遏制：数据根内拒绝（guard 尚未管理 StartupState 时首段已验证直通）
        let data_root = tempfile::tempdir().unwrap();
        let default_root = tempfile::tempdir().unwrap();
        app.manage(crate::startup::StartupState::for_tests(
            data_root.path(),
            default_root.path(),
        ));
        let error = ipc(
            &app,
            "export_material_original",
            json!({"id": id, "destination": data_root.path().join("copy.txt").to_string_lossy()}),
        )
        .unwrap_err();
        assert_eq!(error["code"], "unsafe_export_destination");
        // 原件篡改（同长度）→ SHA-256 复核拒绝导出
        let original = app
            .state::<BackendState>()
            .materials
            .test_database_path()
            .parent()
            .unwrap()
            .join("materials")
            .join("originals")
            .join(format!("{sha}.txt"));
        std::fs::write(&original, "原件篡改!").unwrap();
        let error = ipc(
            &app,
            "export_material_original",
            json!({"id": id, "destination": guard.path().join("copy2.txt").to_string_lossy()}),
        )
        .unwrap_err();
        assert_eq!(error["code"], "original_changed");
    }

    // 64#3：档案保存-读取 IPC 往返——原先 save 有测而 get 零断言，字段
    // 增删/序列化默认值破坏将在此暴露
    #[test]
    fn learning_profile_save_and_get_round_trip() {
        let app = test_app();
        let initial = ipc(&app, "get_learning_profile", json!({})).unwrap();
        assert!(initial["language"].is_string(), "默认档案必须完整可读");
        let input = json!({
            "name": "往返测试者", "role": "自学者", "goal": "往返目标",
            "language": "zh-CN", "weeklyHours": 8,
            "learningStyle": "案例与练习结合", "explanationStyle": "先追问，再针对讲解",
            "quietStart": "23:58", "quietEnd": "23:59", "quietEnabled": true,
            "diagnosticStartedAt": null
        });
        let saved = ipc(&app, "save_learning_profile", json!({"input": input})).unwrap();
        assert_eq!(saved["name"], "往返测试者");
        let reread = ipc(&app, "get_learning_profile", json!({})).unwrap();
        assert_eq!(reread, saved, "读取必须与保存回执逐字段一致");
    }

    #[test]
    fn blob_export_commands_write_to_chosen_destination() {
        // 37#5：原前端 Blob 静默下载的内容改由原生后端写盘——回执字节数与
        // SHA-256 必须和实际落盘内容一致，且目的地必须是文件
        use sha2::{Digest, Sha256};
        let app = test_app();
        let guard = tempfile::tempdir().unwrap();
        let csv_path = guard.path().join("usage.csv");
        let receipt = ipc(
            &app,
            "export_usage_csv_file",
            json!({"destination": csv_path.to_string_lossy()}),
        )
        .unwrap();
        let written = std::fs::read_to_string(&csv_path).unwrap();
        assert!(!written.is_empty());
        assert_eq!(receipt["bytes"], json!(written.len()));
        assert_eq!(
            receipt["sha256"],
            json!(format!("{:x}", Sha256::digest(written.as_bytes())))
        );
        let asset_path = guard.path().join("native-operations.md");
        let asset = ipc(
            &app,
            "save_plugin_asset",
            json!({"id": "native-operations", "destination": asset_path.to_string_lossy()}),
        )
        .unwrap();
        let asset_written = std::fs::read(&asset_path).unwrap();
        assert!(!asset_written.is_empty());
        assert_eq!(asset["bytes"], json!(asset_written.len()));
        assert_eq!(
            asset["sha256"],
            json!(format!("{:x}", Sha256::digest(&asset_written)))
        );
        // 目的地没有文件名（磁盘根）被类型化拒绝；目录目的地的 rename 语义
        // 属 atomic_export 既有行为，实际 UI 目的地恒来自原生保存对话框
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        let error = ipc(&app, "export_usage_csv_file", json!({"destination": root})).unwrap_err();
        assert_eq!(error["code"], "invalid_destination");
    }

    #[test]
    fn ipc_material_commands_share_state_and_emit_real_results() {
        let app = test_app();
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("study.md");
        std::fs::write(&source, "# 原生资料").unwrap();
        let imported = ipc(
            &app,
            "import_material_files",
            json!({"paths": [source.to_string_lossy()]}),
        )
        .unwrap();
        assert_eq!(imported[0]["error"], Value::Null);
        let id = imported[0]["material"]["id"].as_i64().unwrap();
        let materials = ipc(&app, "list_materials", json!({})).unwrap();
        assert_eq!(materials.as_array().unwrap().len(), 1);
        assert_eq!(materials[0]["status"], "staged");
        let state = ipc(&app, "get_app_state", json!({})).unwrap();
        assert_eq!(state["resources"][0]["title"], "study.md");
        ipc(&app, "enqueue_material_parse", json!({"id": id})).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let detail = loop {
            let detail = ipc(&app, "get_material", json!({"id": id})).unwrap();
            if detail["status"] == "parsed" {
                break detail;
            }
            assert_ne!(detail["status"], "failed", "{detail}");
            assert!(
                std::time::Instant::now() < deadline,
                "parse did not finish: {detail}"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert_eq!(detail["text"], "# 原生资料");
        let events = ipc(&app, "events_since", json!({"lastId": 0})).unwrap();
        assert!(events["events"].as_array().unwrap().iter().any(|event| {
            event["kind"] == "material.parsed" && event["payload"]["materialId"] == id
        }));
        let destination = directory.path().join("parsed.txt");
        ipc(
            &app,
            "export_material_text",
            json!({"id": id, "destination": destination.to_string_lossy()}),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(destination).unwrap(), "# 原生资料");
        let original = app
            .state::<BackendState>()
            .materials
            .test_database_path()
            .parent()
            .unwrap()
            .join("materials")
            .join("originals")
            .join(format!(
                "{}.md",
                imported[0]["material"]["sha256"].as_str().unwrap()
            ));
        assert!(original.is_file());
        let deleted = ipc(&app, "delete_material", json!({"id": id})).unwrap();
        assert_eq!(deleted["resources"], json!([]));
        assert!(!original.exists());
    }

    #[test]
    fn ipc_text_import_preserves_real_content_and_deduplicates() {
        let app = test_app();
        let created = ipc(
            &app,
            "import_material_text",
            json!({"title": "粘贴章节", "content": "先验、似然与后验"}),
        )
        .unwrap();
        assert_eq!(created["material"]["title"], json!("粘贴章节"));
        assert_eq!(created["material"]["originalAvailable"], json!(true));
        assert_eq!(created["deduplicated"], json!(false));
        let repeated = ipc(
            &app,
            "import_material_text",
            json!({"title": "另一标题", "content": "先验、似然与后验"}),
        )
        .unwrap();
        assert_eq!(repeated["deduplicated"], json!(true));
        assert_eq!(repeated["material"]["id"], created["material"]["id"]);
        assert_eq!(repeated["material"]["title"], json!("粘贴章节"));
        let materials = ipc(&app, "list_materials", json!({})).unwrap();
        assert_eq!(materials.as_array().unwrap().len(), 1);
        let events = ipc(&app, "events_since", json!({"lastId": 0})).unwrap();
        assert_eq!(events["events"].as_array().unwrap().len(), 1);
        assert_eq!(events["events"][0]["kind"], json!("material.staged"));
    }

    #[test]
    fn native_media_import_hash_and_chunk_reads_preserve_real_bytes() {
        let app = test_app();
        let directory = tempfile::tempdir().unwrap();
        let data = b"\0\0\0\x18ftypisom\0\0\0\0actual-video";
        let source = directory.path().join("lesson.mp4");
        std::fs::write(&source, data).unwrap();
        let imported = ipc(
            &app,
            "import_material_files",
            json!({"paths":[source.to_string_lossy()]}),
        )
        .unwrap();
        let id = imported[0]["material"]["id"].as_i64().unwrap();
        assert_eq!(
            ipc(&app, "get_app_state", json!({})).unwrap()["resources"][0]["type"],
            "视频"
        );
        let info = ipc(&app, "get_material_media_info", json!({"id":id})).unwrap();
        assert_eq!(info["total"], data.len());
        assert_eq!(info["mime"], "video/mp4");
        assert_eq!(info["sha256"], imported[0]["material"]["sha256"]);
        // 46#2：chunk 走二进制应答，字节原样到达；total/mime 由 info() 推导
        let chunk = ipc_raw(
            &app,
            "read_material_media_chunk",
            json!({"id":id,"offset":4,"length":8}),
        )
        .unwrap();
        assert_eq!(chunk, data[4..12].to_vec());
        assert_eq!(
            ipc(
                &app,
                "read_material_media_chunk",
                json!({"id":id,"offset":data.len() as u64 + 1,"length":8})
            )
            .unwrap_err()["code"],
            "invalid_media_range"
        );
        // 46#2：传输完成后 Rust 侧整文件复核通过
        ipc(&app, "verify_material_media", json!({"id":id})).unwrap();
        assert_eq!(
            ipc(&app, "enqueue_material_parse", json!({"id":id})).unwrap_err()["code"],
            "media_analysis_unsupported"
        );
        let fake = directory.path().join("fake.mp4");
        std::fs::write(&fake, b"not a video").unwrap();
        let rejected = ipc(
            &app,
            "import_material_files",
            json!({"paths":[fake.to_string_lossy()]}),
        )
        .unwrap();
        assert_eq!(rejected[0]["error"]["code"], "invalid_media_format");
        assert_eq!(
            ipc(&app, "list_materials", json!({}))
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        // 64#7：拒绝路径——同长度字节替换绕过文件名，verify 必须按哈希
        // 拒绝（media_integrity_failed），篡改内容不得以旧身份进预览
        let original = app
            .state::<BackendState>()
            .materials
            .test_database_path()
            .parent()
            .unwrap()
            .join("materials")
            .join("originals")
            .join(format!(
                "{}.mp4",
                imported[0]["material"]["sha256"].as_str().unwrap()
            ));
        let tampered: Vec<u8> = data.iter().map(|byte| byte.wrapping_add(1)).collect();
        std::fs::write(&original, &tampered).unwrap();
        assert_eq!(
            ipc(&app, "verify_material_media", json!({"id":id})).unwrap_err()["code"],
            "media_integrity_failed"
        );
        // info 在传输前流式校验——同样拒绝（chunk 本体只做范围检查，
        // 完整性由 info/verify 两端把守）
        assert_eq!(
            ipc(&app, "get_material_media_info", json!({"id":id})).unwrap_err()["code"],
            "media_integrity_failed"
        );
    }

    #[test]
    fn native_archive_import_validates_before_staging_real_entries() {
        let app = test_app();
        let directory = tempfile::tempdir().unwrap();
        let write_zip = |path: &std::path::Path, entries: Vec<(&str, &[u8])>, deflate: bool| {
            let mut writer = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
            let options = zip::write::SimpleFileOptions::default().compression_method(if deflate {
                zip::CompressionMethod::Deflated
            } else {
                zip::CompressionMethod::Stored
            });
            for (name, content) in entries {
                writer.start_file(name, options).unwrap();
                std::io::Write::write_all(&mut writer, content).unwrap();
            }
            writer.finish().unwrap();
        };
        let path = directory.path().join("materials.zip");
        write_zip(
            &path,
            vec![
                ("chapter.txt", "真实资料正文".as_bytes()),
                ("lesson.mp3", b"ID3actual-audio"),
                ("ignored.bin", b"ignored"),
            ],
            false,
        );
        let result = ipc(
            &app,
            "import_material_archive",
            json!({"path":path.to_string_lossy()}),
        )
        .unwrap();
        assert_eq!(result["outcomes"].as_array().unwrap().len(), 2);
        assert_eq!(result["skipped"], json!(["ignored.bin"]));
        let resources = ipc(&app, "get_app_state", json!({})).unwrap()["resources"].clone();
        assert_eq!(resources.as_array().unwrap().len(), 2);
        assert_eq!(resources[1]["type"], "音频");
        let media = ipc(&app, "get_material_media_info", json!({"id":2})).unwrap();
        assert_eq!(media["mime"], "audio/mpeg");
        assert_eq!(media["total"], b"ID3actual-audio".len());
        ipc(&app, "enqueue_material_parse", json!({"id":1})).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let detail = ipc(&app, "get_material", json!({"id":1})).unwrap();
            if detail["status"] == "parsed" {
                assert_eq!(detail["text"], "真实资料正文");
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let repeated = ipc(
            &app,
            "import_material_archive",
            json!({"path":path.to_string_lossy()}),
        )
        .unwrap();
        assert!(repeated["outcomes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|outcome| outcome["deduplicated"] == true));
        let before = ipc(&app, "get_app_state", json!({})).unwrap();
        let unsafe_path = directory.path().join("unsafe.zip");
        write_zip(
            &unsafe_path,
            vec![
                ("../escape.txt", b"not allowed"),
                ("valid.txt", b"also not staged"),
            ],
            false,
        );
        assert_eq!(
            ipc(
                &app,
                "import_material_archive",
                json!({"path":unsafe_path.to_string_lossy()})
            )
            .unwrap_err()["code"],
            "unsafe_archive_path"
        );
        let nested = directory.path().join("nested.zip");
        write_zip(&nested, vec![("nested.zip", b"nested")], false);
        assert_eq!(
            ipc(
                &app,
                "import_material_archive",
                json!({"path":nested.to_string_lossy()})
            )
            .unwrap_err()["code"],
            "nested_archive_blocked"
        );
        let bomb = directory.path().join("bomb.zip");
        let large = vec![b'a'; 1024 * 1024];
        write_zip(&bomb, vec![("large.txt", large.as_slice())], true);
        assert_eq!(
            ipc(
                &app,
                "import_material_archive",
                json!({"path":bomb.to_string_lossy()})
            )
            .unwrap_err()["code"],
            "archive_entry_too_large"
        );
        let invalid = directory.path().join("invalid.zip");
        std::fs::write(&invalid, b"not a zip").unwrap();
        assert_eq!(
            ipc(
                &app,
                "import_material_archive",
                json!({"path":invalid.to_string_lossy()})
            )
            .unwrap_err()["code"],
            "invalid_archive"
        );
        let after = ipc(&app, "get_app_state", json!({})).unwrap();
        assert_eq!(after["resources"], before["resources"]);
        assert_eq!(after["lastEventId"], before["lastEventId"]);
        // 130#4：合法条目在前、非法条目在后——整包 Err 且先前的合法条目零落盘
        //（两阶段流式：阶段一只校验不暂存，任一条目非法时未发生任何写入）
        let trailing_invalid = directory.path().join("trailing-invalid.zip");
        write_zip(
            &trailing_invalid,
            vec![
                ("valid-first.txt", "合法正文".as_bytes()),
                ("../escape.txt", b"invalid after valid"),
            ],
            false,
        );
        assert_eq!(
            ipc(
                &app,
                "import_material_archive",
                json!({"path":trailing_invalid.to_string_lossy()})
            )
            .unwrap_err()["code"],
            "unsafe_archive_path"
        );
        let after_trailing = ipc(&app, "get_app_state", json!({})).unwrap();
        assert_eq!(after_trailing["resources"], after["resources"]);
        // 130#4：65 个合法文件——超限整包 Err 且前 64 个不被暂存（重试语义：
        // 修掉多余文件后再导入从零开始，不再永远卡在第 65 条）
        let sixty_five_owned: Vec<(String, Vec<u8>)> = (0..65)
            .map(|index| {
                (
                    format!("file-{index}.txt"),
                    format!("内容 {index}").into_bytes(),
                )
            })
            .collect();
        let sixty_five: Vec<(&str, &[u8])> = sixty_five_owned
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        let oversized = directory.path().join("sixty-five.zip");
        write_zip(&oversized, sixty_five, false);
        assert_eq!(
            ipc(
                &app,
                "import_material_archive",
                json!({"path":oversized.to_string_lossy()})
            )
            .unwrap_err()["code"],
            "archive_too_many_entries"
        );
        let after_65 = ipc(&app, "get_app_state", json!({})).unwrap();
        assert_eq!(after_65["resources"], after["resources"]);
    }

    #[test]
    fn real_shell_allows_native_event_listeners() {
        let capability: Value =
            serde_json::from_str(include_str!("../../capabilities/default.json")).unwrap();
        assert!(capability["windows"]
            .as_array()
            .unwrap()
            .contains(&json!("main")));
        let permissions = capability["permissions"].as_array().unwrap();
        for permission in [
            "core:event:allow-listen",
            "core:event:allow-unlisten",
            "dialog:allow-open",
            "dialog:allow-save",
        ] {
            assert!(
                permissions.contains(&json!(permission)),
                "missing {permission}"
            );
        }
        // 72#2：reveal 权限不再授予前端——资源管理器定位经后端 reveal_path
        // 命令白名单（数据根 + 本进程导出回执）校验，被注入脚本无法定位
        // 本机任意路径
        assert!(
            !permissions.contains(&json!("opener:allow-reveal-item-in-dir")),
            "reveal permission must not be granted to the webview"
        );
        // open-url 以带 scope 的对象条目授权：仅放行 https://**，
        // 不授予任意协议/scheme 的打开能力
        let open_url = permissions
            .iter()
            .find(|entry| {
                entry.get("identifier").and_then(Value::as_str) == Some("opener:allow-open-url")
            })
            .expect("missing opener:allow-open-url entry");
        assert_eq!(
            open_url["allow"][0]["url"],
            json!("https://**"),
            "open-url scope must be limited to https"
        );
    }
}
