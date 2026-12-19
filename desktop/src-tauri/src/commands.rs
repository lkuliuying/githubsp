use crate::{
    install_jobs::{self, InstallJobState, PendingInstall},
    log, platform,
    service::Service,
    system_actions,
};
use githubsp_lib::{
    history::HistoryPage,
    installer::{self, InstallMode, InstallPolicy, InstallResolution},
    intake,
    manager::Action,
    model::{Settings, Snapshot, TaskStatus, WatchRule},
    paste, preflight, relocation,
    store_catalog::{self, StoreApp},
    updates,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    sync::{atomic::Ordering, Arc},
};
use tauri::{AppHandle, Manager, State};

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Request {
    StoreIndex {
        #[serde(default)]
        force_refresh: bool,
    },
    StoreAlternatives {
        query: String,
    },
    StorePreviewInstall {
        repository: String,
        app_id: Option<String>,
        mode: Option<InstallMode>,
    },
    StoreInstall {
        repository: String,
        app_id: Option<String>,
        display_name: Option<String>,
        mode: Option<InstallMode>,
        create_desktop_shortcut: Option<bool>,
        create_start_menu_shortcut: Option<bool>,
        watch_repo: Option<bool>,
        auto_launch_installer: Option<bool>,
        route: Option<String>,
    },
    InstallCompletedTask {
        task_id: String,
        mode: Option<InstallMode>,
        create_desktop_shortcut: Option<bool>,
        create_start_menu_shortcut: Option<bool>,
        auto_launch_installer: Option<bool>,
    },
    InstallJobs,
    DismissInstallJob {
        task_id: String,
    },
    InstalledApps,
    LaunchInstalledApp {
        app_id: String,
    },
    LaunchInstaller {
        task_id: String,
    },
    OpenInstalledDir {
        app_id: String,
    },
    UninstallInstalledApp {
        app_id: String,
    },
    PickInstallDirectory,
    Bootstrap,
    SetWindowTheme {
        dark: bool,
    },
    Snapshot,
    Software {
        query: String,
        page: u32,
    },
    OwnerAvatar {
        owner: String,
    },
    SoftwareProjects,
    WatchlistExport,
    WatchlistExportFile,
    WatchlistPreview {
        manifest: String,
        directory: PathBuf,
        policy: String,
    },
    WatchlistImport {
        manifest: String,
        directory: PathBuf,
        policy: String,
        fingerprint: String,
    },
    Updates {
        cursor: Option<String>,
        limit: u32,
        repository: Option<String>,
        #[serde(default)]
        recent: bool,
    },
    UpdateDetail {
        id: u64,
    },
    SkipRelease {
        repository: String,
        release_id: u64,
        skip: bool,
    },
    AssetPreference {
        repository: String,
        preference: githubsp_lib::selection::AssetPreference,
    },
    UpdateAction {
        id: u64,
        action: String,
    },
    ProjectLabels {
        repository: String,
        group: String,
        tags: Vec<String>,
    },
    Browse {
        input: String,
        page: u32,
        include_prerelease: bool,
    },
    SelectAssets {
        release: githubsp_lib::catalog::Release,
        preference: Option<githubsp_lib::selection::AssetPreference>,
        pattern: Option<String>,
    },
    Preview {
        urls: Vec<String>,
        #[serde(default)]
        sizes: std::collections::HashMap<String, u64>,
        directory: PathBuf,
    },
    Create {
        urls: Vec<String>,
        directory: PathBuf,
        route: Option<String>,
    },
    Action {
        id: String,
        action: String,
    },
    BatchAction {
        action: String,
    },
    Reorder {
        id: String,
        direction: String,
        /// direction 为 "to" 时，目标是等待队列中的第几位（从 0 开始，超出范围放到末尾）。
        #[serde(default)]
        index: Option<usize>,
    },
    Route {
        id: String,
        route: Option<String>,
        restart: bool,
    },
    Suggestion {
        id: String,
        suggestion_id: String,
        apply: bool,
    },
    History {
        query: String,
        status: Option<TaskStatus>,
        page: u32,
        #[serde(default)]
        page_size: Option<u32>,
        check_files: Option<bool>,
        by_completion: Option<bool>,
    },
    TodayStats {
        since_ms: u64,
    },
    GithubTokenStatus,
    SetGithubToken {
        token: Option<String>,
    },
    FavoriteAdd {
        input: String,
    },
    FavoriteRemove {
        repository: String,
    },
    FavoriteCheck {
        repository: Option<String>,
    },
    FavoriteCancel,
    FavoriteDismiss {
        repository: Option<String>,
    },
    FavoriteDownload {
        repository: String,
    },
    WatchRule {
        repository: String,
        rule: WatchRule,
    },
    SaveSettings {
        settings: Settings,
    },
    Diagnose {
        url: String,
    },
    Acknowledge,
    CheckUpdate,
    UpdateVersions {
        page: u32,
    },
    ChooseDirectory {
        initial: Option<PathBuf>,
    },
    InspectDirectory {
        directory: PathBuf,
    },
    CreateDirectory {
        directory: PathBuf,
    },
    OpenDirectory {
        task_id: Option<String>,
    },
    OpenLink {
        url: String,
    },
    Copy {
        text: String,
    },
    /// 识别剪贴板里的 GitHub 链接。`known` 是界面已处理过的剪贴板序号；
    /// `manual` 表示用户主动按下 Ctrl+V，此时不受设置开关和去重限制。
    Clipboard {
        known: Option<u32>,
        #[serde(default)]
        manual: bool,
    },
    /// 识别用户粘贴进输入框的文字，返回规范后的 GitHub 来源。
    Recognize {
        text: String,
    },
    Diagnostics,
    ExportBackup,
    InspectMigration {
        directory: PathBuf,
    },
    Migrate {
        directory: PathBuf,
        keep_backup: bool,
    },
    Close,
    HideNotice,
    ShowMain {
        view: String,
    },
    Exit,
    Restart,
}

fn value(data: impl serde::Serialize) -> Result<Value, String> {
    serde_json::to_value(data).map_err(|e| format!("无法编码界面数据：{e}"))
}
fn action(input: &str) -> Result<Action, String> {
    match input {
        "pause" => Ok(Action::Pause),
        "resume" => Ok(Action::Resume),
        "cancel" => Ok(Action::Cancel),
        "remove" => Ok(Action::Remove),
        _ => Err("无效的任务操作".into()),
    }
}

pub fn reordered(
    snapshot: &Snapshot,
    id: &str,
    direction: &str,
    index: Option<usize>,
) -> Result<Vec<String>, String> {
    let mut queued: Vec<_> = snapshot
        .tasks
        .iter()
        .filter(|t| t.status == TaskStatus::Queued)
        .collect();
    // 与核心调度一致：按排队序号、创建时间、id 排序。
    queued.sort_by(|a, b| {
        (a.details.queue_position, a.created_at, &a.id).cmp(&(
            b.details.queue_position,
            b.created_at,
            &b.id,
        ))
    });
    moved(
        queued.into_iter().map(|t| t.id.clone()).collect(),
        id,
        direction,
        index,
    )
}

/// 在等待队列的 id 序列里移动一项：上移、下移、置顶，或拖动到指定位置。
fn moved(
    mut ids: Vec<String>,
    id: &str,
    direction: &str,
    index: Option<usize>,
) -> Result<Vec<String>, String> {
    let from = ids
        .iter()
        .position(|v| v == id)
        .ok_or("任务已经不在等待队列")?;
    let last = ids.len() - 1;
    let target = match (direction, index) {
        ("up", _) => from.saturating_sub(1),
        ("down", _) => (from + 1).min(last),
        ("top", _) => 0,
        ("to", Some(index)) => index.min(last),
        _ => return Err("无效排序操作".into()),
    };
    let id = ids.remove(from);
    ids.insert(target, id);
    Ok(ids)
}

pub fn exit_if_failed(app: &AppHandle, service: &Service) -> bool {
    if !service.shutdown_failed.load(Ordering::Acquire) {
        return false;
    }
    service.exit_ready.store(true, Ordering::Release);
    app.exit(1);
    true
}

pub async fn quit(app: AppHandle, service: Arc<Service>) {
    if exit_if_failed(&app, &service) || service.closing.swap(true, Ordering::AcqRel) {
        return;
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_progress_bar(crate::compute_taskbar_progress(&[]));
    }
    // 先通知本机 Agent 停止并取消目录查询与收藏请求，再等待命令排空，避免退出被长轮询或网络阻塞。
    service.agent_stop.send_replace(true);
    service.catalog.stop();
    service.library.stop();
    let _gate = service.gate.write().await;
    match service.shutdown().await {
        Ok(()) => {
            service.exit_ready.store(true, Ordering::Release);
            app.exit(0);
        }
        Err(error) => {
            use tauri::Emitter;
            log::write("error", &format!("退出保存失败：{error}"));
            let _ = app.emit(
                "workspace-error",
                format!("保存进度失败，请保留数据后重新启动：{error}"),
            );
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
            }
        }
    }
}

async fn migrate(
    app: AppHandle,
    service: Arc<Service>,
    directory: PathBuf,
    keep: bool,
) -> Result<Value, String> {
    if service.closing.load(Ordering::Acquire) {
        return Err("应用正在退出或迁移".into());
    }
    let locations = service
        .locations
        .clone()
        .ok_or("隔离运行或随身数据模式不能修改正式数据位置")?;
    let source = service.directory.clone();
    let inspect_source = source.clone();
    let target = tauri::async_runtime::spawn_blocking(move || {
        relocation::validate_target(&inspect_source, &directory)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    let _gate = service
        .gate
        .try_write()
        .map_err(|_| "当前有正在进行的检查或操作，请先等待完成或取消后再迁移数据目录")?;
    let lock = platform::DirectoryLock::acquire(&target)?;
    if service.closing.swap(true, Ordering::AcqRel) {
        return Err("应用正在退出或迁移".into());
    }
    // 成功启动新进程后才交给 Service 保管，之前任一步失败都会释放目录锁。
    let result = async {
        service.shutdown().await?;
        tauri::async_runtime::spawn_blocking(move || locations.migrate(&source, &target, keep))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|error| format!("迁移未完成，服务已停止，请重新启动以恢复：{error}"))?;
        service.restart()
    }
    .await;
    if let Err(error) = result {
        service.shutdown_failed.store(true, Ordering::Release);
        return Err(error);
    }
    *service
        .migration_lock
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(lock);
    service.exit_ready.store(true, Ordering::Release);
    app.exit(0);
    Ok(Value::Null)
}

#[tauri::command]
pub fn window_control(window: tauri::WebviewWindow, action: &str) -> Result<(), String> {
    if window.label() != "main" {
        return Err("只有主窗口可以执行窗口控制操作".into());
    }
    let parsed = platform::WindowControlAction::parse(action).ok_or("不支持的窗口控制操作")?;
    #[cfg(windows)]
    {
        let hwnd = window
            .hwnd()
            .map_err(|e| format!("无法获取主窗口句柄：{e}"))?;
        if !platform::window_control(hwnd.0, parsed) {
            return Err(format!(
                "无法投递窗口控制消息：{}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        use platform::WindowControlAction::*;
        match parsed {
            Minimize => window.minimize(),
            ToggleMaximize => window.is_maximized().and_then(|maximized| {
                if maximized {
                    window.unmaximize()
                } else {
                    window.maximize()
                }
            }),
        }
        .map_err(|e| format!("窗口控制失败：{e}"))
    }
}

#[tauri::command]
pub async fn dispatch(
    app: AppHandle,
    state: State<'_, Arc<Service>>,
    request: Request,
) -> Result<Value, String> {
    let service = state.inner().clone();
    let request = match request {
        Request::PickInstallDirectory => Request::ChooseDirectory {
            initial: Some(service.install_root()),
        },
        other => other,
    };
    match request {
        Request::SetWindowTheme { dark } => {
            let theme = if dark {
                tauri::Theme::Dark
            } else {
                tauri::Theme::Light
            };
            for label in ["main", "notice"] {
                if let Some(window) = app.get_webview_window(label) {
                    let _ = window.set_theme(Some(theme));
                    let _ = window.set_background_color(Some(crate::canvas_color(dark)));
                    #[cfg(windows)]
                    if label == "main" {
                        if let Ok(hwnd) = window.hwnd() {
                            platform::sync_window_background(hwnd.0, dark);
                        }
                    }
                }
            }
            return Ok(Value::Null);
        }
        Request::Close if exit_if_failed(&app, &service) => return Ok(Value::Null),
        Request::Exit => {
            tauri::async_runtime::spawn(quit(app, service));
            return Ok(Value::Null);
        }
        Request::Restart => {
            if !service.closing.load(Ordering::Acquire) {
                return Err("请先保存并停止当前服务".into());
            }
            let _gate = service.gate.write().await;
            service.restart()?;
            service.exit_ready.store(true, Ordering::Release);
            app.exit(0);
            return Ok(Value::Null);
        }
        Request::Migrate {
            directory,
            keep_backup,
        } => return migrate(app, service, directory, keep_backup).await,
        // 文件选择弹窗会无限期等待用户交互，不能持有 service.gate 读锁，否则退出或迁移会被长期阻塞。
        Request::ChooseDirectory { initial } => {
            if service.closing.load(Ordering::Acquire) {
                return Err("服务已停止，请重新启动 GitHubSP".into());
            }
            let mut dialog = rfd::AsyncFileDialog::new().set_title("选择文件夹");
            if let Some(initial) = initial {
                if initial.is_dir() {
                    dialog = dialog.set_directory(initial);
                }
            }
            return value(
                dialog
                    .pick_folder()
                    .await
                    .map(|file| file.path().to_owned()),
            );
        }
        Request::WatchlistExportFile => {
            if service.closing.load(Ordering::Acquire) {
                return Err("服务已停止，请重新启动 GitHubSP".into());
            }
            let Some(file) = rfd::AsyncFileDialog::new()
                .set_title("导出可迁移关注清单")
                .set_file_name("GitHubSP-watchlist.json")
                .add_filter("JSON", &["json"])
                .save_file()
                .await
            else {
                return Ok(Value::Null);
            };
            let _gate = service.gate.read().await;
            if service.closing.load(Ordering::Acquire) {
                return Err("服务已停止，请重新启动 GitHubSP".into());
            }
            let manifest = service
                .manager
                .watchlist_export()
                .await
                .map_err(|e| e.to_string())?;
            let path = file.path().to_owned();
            let target = path.clone();
            tauri::async_runtime::spawn_blocking(move || {
                githubsp_lib::watchlist::write_file_overwrite(&manifest, &target)
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
            return value(path);
        }
        Request::ExportBackup => {
            if service.closing.load(Ordering::Acquire) {
                return Err("服务已停止，请重新启动 GitHubSP".into());
            }
            let file = rfd::AsyncFileDialog::new()
                .set_title("导出数据备份")
                .set_file_name(format!(
                    "GitHubSP-{}.sqlite3",
                    githubsp_lib::model::now_ms()
                ))
                .add_filter("SQLite", &["sqlite3"])
                .save_file()
                .await;
            let Some(file) = file else {
                return Ok(Value::Null);
            };
            let _gate = service.gate.read().await;
            if service.closing.load(Ordering::Acquire) {
                return Err("服务已停止，请重新启动 GitHubSP".into());
            }
            service
                .manager
                .export_backup(file.path().to_owned())
                .await
                .map_err(|e| e.to_string())?;
            return value(file.path());
        }
        _ => (),
    }
    let _gate = service.gate.read().await;
    if service.closing.load(Ordering::Acquire) {
        return Err("服务已停止，请重新启动 GitHubSP".into());
    }
    let manager = &service.manager;
    let catalog = &service.catalog;
    let result: githubsp_lib::error::Result<Snapshot> = match request {
        Request::StoreIndex { .. }
        | Request::StoreAlternatives { .. }
        | Request::StorePreviewInstall { .. }
        | Request::StoreInstall { .. }
        | Request::InstallCompletedTask { .. }
        | Request::InstallJobs
        | Request::DismissInstallJob { .. }
        | Request::InstalledApps
        | Request::LaunchInstalledApp { .. }
        | Request::LaunchInstaller { .. }
        | Request::OpenInstalledDir { .. }
        | Request::UninstallInstalledApp { .. } => return store_command(&service, request).await,
        Request::OwnerAvatar { owner } => {
            let network = service
                .state
                .borrow()
                .as_ref()
                .map(|s| s.settings.network.clone());
            drop(_gate);
            let data_url = match network {
                Some(settings) => service.avatars.get(&owner, &settings).await,
                None => None,
            };
            return Ok(json!({"dataUrl": data_url}));
        }
        Request::Bootstrap => {
            if let Some(error) = service.agent_error.get() {
                use tauri::Emitter;
                let _ = app.emit("workspace-error", error);
            }
            let snapshot = manager.snapshot().await.map_err(|e| e.to_string())?;
            let location_state = service
                .locations
                .as_ref()
                .map(|l| l.load())
                .transpose()
                .map_err(|e| e.to_string())?;
            let migration_allowed = location_state.as_ref().is_some_and(|s| s.pending.is_none());
            return Ok(json!({
                "snapshot": snapshot,
                "hardware": service.hardware,
                "defaultInstallRoot": service.default_install_root,
                "hasExistingUsage": snapshot.total_tasks > 0 || !snapshot.favorites.is_empty(),
                "directory": service.directory,
                "version": env!("CARGO_PKG_VERSION"),
                "migrationAllowed": migration_allowed,
                "locationState": location_state,
                "systemReduceMotion": platform::system_reduce_motion(),
            }));
        }
        Request::Snapshot => manager.snapshot().await,
        Request::SelectAssets {
            release,
            preference,
            pattern,
        } => {
            return value(
                githubsp_lib::selection::recommend(
                    &release,
                    preference.as_ref(),
                    pattern.as_deref(),
                )
                .map_err(|e| e.to_string())?,
            );
        }
        Request::Browse {
            input,
            page,
            include_prerelease,
        } => {
            let result = catalog.browse(&input, page, include_prerelease).await;
            let _ = manager.refresh_api_status(catalog).await;
            return value(result.map_err(|e| e.to_string())?);
        }
        Request::Preview {
            urls,
            sizes,
            directory,
        } => {
            return value(
                intake::preview(manager, catalog, urls, &sizes, &directory)
                    .await
                    .map_err(|e| e.to_string())?,
            )
        }
        Request::Create {
            urls,
            directory,
            route,
        } => {
            return value(
                intake::create_batch(manager, catalog, urls, &directory, route)
                    .await
                    .map_err(|e| e.to_string())?,
            )
        }
        Request::Action {
            id,
            action: operation,
        } => manager.action(id, action(&operation)?).await,
        Request::BatchAction { action: operation } => {
            if !matches!(operation.as_str(), "pause" | "resume" | "clear") {
                return Err("不支持的批量操作".into());
            }
            let snapshot = manager.snapshot().await.map_err(|e| e.to_string())?;
            if operation == "clear" {
                manager.remove_completed(snapshot.history_revision).await
            } else {
                let selected = snapshot.tasks.iter().filter(|t| match operation.as_str() {
                    "resume" => t.status.resumable() || t.status == TaskStatus::WaitingNetwork,
                    "pause" => {
                        t.status.running()
                            || matches!(t.status, TaskStatus::Queued | TaskStatus::WaitingNetwork)
                    }
                    _ => false,
                });
                let action = action(&operation)?;
                for task in selected {
                    if let Err(error) = manager.action(task.id.clone(), action).await {
                        if error.kind != githubsp_lib::error::ErrorKind::InvalidInput
                            || error.message != "当前状态不支持此操作"
                        {
                            return Err(error.to_string());
                        }
                    }
                }
                manager.snapshot().await
            }
        }
        Request::Reorder {
            id,
            direction,
            index,
        } => {
            let snapshot = manager.snapshot().await.map_err(|e| e.to_string())?;
            manager
                .reorder(
                    reordered(&snapshot, &id, &direction, index)?,
                    snapshot.queue_revision,
                )
                .await
        }
        Request::Route { id, route, restart } => manager.route(id, route, restart).await,
        Request::Suggestion {
            id,
            suggestion_id,
            apply,
        } => {
            if apply {
                manager.apply_route_suggestion(id, suggestion_id).await
            } else {
                manager.dismiss_route_suggestion(id, suggestion_id).await
            }
        }
        Request::History {
            query,
            status,
            page,
            page_size,
            check_files,
            by_completion,
        } => {
            let result: HistoryPage = manager
                .history_with_options(
                    query,
                    status,
                    page,
                    page_size.map_or(githubsp_lib::history::PAGE_SIZE, |size| size as usize),
                    githubsp_lib::history::HistoryOptions {
                        skip_file_checks: check_files == Some(false),
                        by_completion: by_completion.unwrap_or(false),
                    },
                )
                .await
                .map_err(|e| e.to_string())?;
            return value(result);
        }
        Request::TodayStats { since_ms } => {
            let stats = manager
                .today_stats(since_ms)
                .await
                .map_err(|e| e.to_string())?;
            return value(stats);
        }
        Request::GithubTokenStatus => {
            let dir = service.directory.clone();
            let status = tauri::async_runtime::spawn_blocking(move || {
                githubsp_lib::credentials::token_status(&dir)
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
            return value(status);
        }
        Request::SetGithubToken { token } => {
            let cleaned = match token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(raw) => Some(
                    githubsp_lib::credentials::validate_token(raw).map_err(|e| e.to_string())?,
                ),
                None => None,
            };
            let status = githubsp_lib::credentials::TokenStatus {
                configured: cleaned.is_some(),
                hint: cleaned
                    .as_deref()
                    .map(githubsp_lib::credentials::mask_token),
            };
            let snapshot = manager
                .set_github_token(service.directory.clone(), cleaned)
                .await
                .map_err(|e| e.to_string())?;
            return value(json!({ "status": status, "snapshot": snapshot }));
        }
        Request::FavoriteAdd { input } => service.library.add(input).await,
        Request::FavoriteRemove { repository } => manager.remove_favorite(repository).await,
        Request::FavoriteCheck { repository } => service.library.check(repository).await,
        Request::FavoriteCancel => service.library.cancel_checks().await,
        Request::FavoriteDismiss { repository } => service.library.dismiss(repository).await,
        Request::FavoriteDownload { repository } => {
            service.library.download_latest(repository).await
        }
        Request::WatchRule { repository, rule } => manager.watch_rule(repository, rule).await,
        Request::Updates {
            cursor,
            limit,
            repository,
            recent,
        } => {
            return value(
                manager
                    .update_page(cursor, limit, repository, recent)
                    .await
                    .map_err(|e| e.to_string())?,
            )
        }
        Request::UpdateDetail { id } => {
            return value(manager.update_event(id).await.map_err(|e| e.to_string())?)
        }
        Request::Software { query, page } => {
            return value(
                manager
                    .software(query, page)
                    .await
                    .map_err(|e| e.to_string())?,
            )
        }
        Request::SoftwareProjects => {
            return value(
                manager
                    .software_projects()
                    .await
                    .map_err(|e| e.to_string())?,
            )
        }
        Request::WatchlistExport => {
            return value(
                manager
                    .watchlist_export()
                    .await
                    .map_err(|e| e.to_string())?,
            )
        }
        Request::WatchlistPreview {
            manifest,
            directory,
            policy,
        } => {
            return value(
                manager
                    .watchlist_preview(manifest, directory, policy)
                    .await
                    .map_err(|e| e.to_string())?,
            )
        }
        Request::WatchlistImport {
            manifest,
            directory,
            policy,
            fingerprint,
        } => {
            manager
                .import_watchlist(manifest, directory, policy, fingerprint)
                .await
        }
        Request::AssetPreference {
            repository,
            preference,
        } => manager.asset_preference(repository, preference).await,
        Request::SkipRelease {
            repository,
            release_id,
            skip,
        } => manager.skip_release(repository, release_id, skip).await,
        Request::UpdateAction { id, action } => manager.update_action(id, action).await,
        Request::ProjectLabels {
            repository,
            group,
            tags,
        } => manager.project_labels(repository, group, tags).await,
        Request::SaveSettings { settings } => manager.settings(settings).await,
        Request::Diagnose { url } => manager.diagnose(&url).await,
        Request::Acknowledge => manager.acknowledge().await,
        Request::CheckUpdate => {
            return value(
                updates::check(
                    catalog,
                    updates::configured_repository(),
                    env!("CARGO_PKG_VERSION"),
                )
                .await,
            )
        }
        Request::UpdateVersions { page } => {
            return value(
                updates::list_releases(
                    catalog,
                    updates::configured_repository(),
                    env!("CARGO_PKG_VERSION"),
                    page,
                )
                .await
                .map_err(|e| e.to_string())?,
            )
        }
        Request::InspectDirectory { directory } => {
            return value(
                preflight::inspect_directory_async(directory)
                    .await
                    .map_err(|e| e.to_string())?,
            )
        }
        Request::CreateDirectory { directory } => {
            return value(
                preflight::create_directory_async(directory)
                    .await
                    .map_err(|e| e.to_string())?,
            )
        }
        Request::OpenDirectory { task_id } => {
            let path = if let Some(id) = task_id {
                manager.task(id).await.map_err(|e| e.to_string())?.directory
            } else {
                service.directory.clone()
            };
            return tauri::async_runtime::spawn_blocking(move || {
                system_actions::open_directory(&path)
            })
            .await
            .map_err(|e| e.to_string())?
            .map(|_| Value::Null);
        }
        Request::OpenLink { url } => {
            return tauri::async_runtime::spawn_blocking(move || system_actions::open_link(&url))
                .await
                .map_err(|e| e.to_string())?
                .map(|_| Value::Null);
        }
        Request::Copy { text } => {
            if text.len() > 1_048_576 {
                return Err("复制内容过长".into());
            }
            return tauri::async_runtime::spawn_blocking(move || {
                let owner = app
                    .get_webview_window("main")
                    .and_then(|window| window.hwnd().ok())
                    .map_or(std::ptr::null_mut(), |handle| handle.0);
                system_actions::copy(&text, owner)
            })
            .await
            .map_err(|e| e.to_string())?
            .map(|_| Value::Null);
        }
        Request::Clipboard { known, manual } => {
            let sequence = system_actions::clipboard_sequence();
            if !manual {
                let enabled = service
                    .state
                    .borrow()
                    .as_ref()
                    .is_none_or(|s| s.settings.clipboard_detect);
                if !enabled || known == Some(sequence) || system_actions::clipboard_is_own(sequence)
                {
                    return value(json!({ "sequence": sequence, "suggestion": null }));
                }
            }
            let limit = if manual { 1_048_576 } else { paste::AUTO_LIMIT };
            // 原始文字只在这里识别，界面只拿到识别结果。
            let (sequence, suggestion) = tauri::async_runtime::spawn_blocking(move || {
                use system_actions::ClipboardRead;
                match system_actions::read_text(limit) {
                    ClipboardRead::Busy => (known.unwrap_or_default(), None),
                    ClipboardRead::Empty => (sequence, None),
                    ClipboardRead::Text(text, actual) => {
                        let suggestion = if manual || !system_actions::clipboard_is_own(actual) {
                            paste::recognize(&text)
                        } else {
                            None
                        };
                        (actual, suggestion)
                    }
                }
            })
            .await
            .map_err(|e| e.to_string())?;
            return value(json!({ "sequence": sequence, "suggestion": suggestion }));
        }
        Request::Recognize { text } => {
            if text.len() > 1_048_576 {
                return value(Value::Null);
            }
            return value(paste::recognize_input(&text));
        }
        Request::Diagnostics => {
            let snapshot = manager.snapshot().await.map_err(|e| e.to_string())?;
            return value(log::diagnostics(&snapshot, &service.directory));
        }
        Request::InspectMigration { directory } => {
            let source = service.directory.clone();
            return value(
                tauri::async_runtime::spawn_blocking(move || {
                    relocation::inspect_target(&source, &directory)
                })
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?,
            );
        }
        Request::HideNotice => {
            if let Some(window) = app.get_webview_window("notice") {
                window.hide().map_err(|e| e.to_string())?;
            }
            return Ok(Value::Null);
        }
        Request::ShowMain { view } => {
            if !matches!(view.as_str(), "queue" | "software") {
                return Err("无效的目标页面".into());
            }
            crate::show_main(&app);
            use tauri::Emitter;
            app.emit_to("main", "workspace-navigate", view)
                .map_err(|e| e.to_string())?;
            return Ok(Value::Null);
        }
        Request::Close => {
            let snapshot = manager.snapshot().await.map_err(|e| e.to_string())?;
            if snapshot.settings.close_to_tray {
                app.get_webview_window("main")
                    .ok_or("主窗口已关闭")?
                    .hide()
                    .map_err(|e| e.to_string())?;
            } else {
                tauri::async_runtime::spawn(quit(app, service.clone()));
            }
            return Ok(Value::Null);
        }
        Request::SetWindowTheme { .. }
        | Request::PickInstallDirectory
        | Request::Exit
        | Request::Restart
        | Request::Migrate { .. }
        | Request::ChooseDirectory { .. }
        | Request::WatchlistExportFile
        | Request::ExportBackup => unreachable!(),
    };
    value(result.map_err(|e| e.to_string())?)
}

async fn installed_apps(service: &Service) -> Result<Vec<Value>, String> {
    let apps = service
        .manager
        .installed_apps()
        .await
        .map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || {
        apps.into_iter()
            .map(|app| {
                let mut row = value(&app)?;
                row["installDirExists"] = json!(app.install_dir.is_some_and(|p| p.is_dir()));
                row["executableExists"] = json!(app.executable_path.is_some_and(|p| p.is_file()));
                row["installerExists"] = json!(app.installer_path.is_some_and(|p| p.is_file()));
                Ok(row)
            })
            .collect()
    })
    .await
    .map_err(|e| e.to_string())?
}

struct Plan {
    repository: String,
    app: Option<StoreApp>,
    release: githubsp_lib::catalog::Release,
    resolution: InstallResolution,
}

async fn plan(
    service: &Service,
    input: &str,
    id: Option<String>,
    mode: Option<InstallMode>,
) -> Result<Plan, String> {
    let repo = githubsp_lib::source::parse_resource(&paste::normalize_input(input))
        .and_then(|r| r.repository())
        .map_err(|e| e.to_string())?;
    let index = service.store_catalog.load_cached_or_bundled().index;
    let app = store_catalog::find_by_repository(&index, &repo).cloned();
    if id.is_some_and(|id| id != install_jobs::app_id(app.as_ref(), &repo)) {
        return Err("商店软件与仓库不匹配，请刷新目录".into());
    }
    let page = service
        .catalog
        .browse(&format!("https://github.com/{repo}"), 0, false)
        .await;
    let _ = service.manager.refresh_api_status(&service.catalog).await;
    let page = page.map_err(|e| e.to_string())?;
    let release = page
        .releases
        .into_iter()
        .next()
        .ok_or("仓库没有正式发布版")?;
    let policy = app.as_ref().map(|a| a as &dyn InstallPolicy);
    let mut resolution =
        installer::resolve_install_asset(&release, policy, &service.hardware, mode)
            .map_err(|e| e.to_string())?;
    install_jobs::check_mode(
        std::path::Path::new(&resolution.asset.name),
        resolution.mode,
    )?;
    if app.is_none() && resolution.mode == InstallMode::Installer {
        resolution.smart_screen_tip = true;
    }
    Ok(Plan {
        repository: page.repository,
        app,
        release,
        resolution,
    })
}

async fn store_command(service: &Service, request: Request) -> Result<Value, String> {
    match request {
        Request::StoreIndex { force_refresh } => {
            let catalog = &service.store_catalog;
            let response = if force_refresh {
                let url = service.store_settings().catalog_url;
                let mut stop = service.agent_stop.subscribe();
                if *stop.borrow() {
                    return Err("服务正在退出".into());
                }
                tokio::select! {
                    index = catalog.refresh(&service.network, &url, true) => index,
                    _ = stop.changed() => return Err("服务正在退出".into()),
                }
            } else {
                catalog.load_cached_or_bundled()
            };
            let mut result = value(response)?;
            result["hardware"] = value(&service.hardware)?;
            result["installedApps"] = value(installed_apps(service).await?)?;
            result["installJobs"] = value(service.install_jobs.list())?;
            Ok(result)
        }
        Request::StoreAlternatives { query } => {
            let index = service.store_catalog.load_cached_or_bundled().index;
            value(store_catalog::recommend_alternatives(&index, &query, 6))
        }
        Request::StorePreviewInstall {
            repository,
            app_id,
            mode,
        } => {
            let Plan {
                repository,
                app,
                release,
                resolution,
            } = plan(service, &repository, app_id, mode).await?;
            let alternatives: Vec<_> = [
                InstallMode::Installer,
                InstallMode::PortableZip,
                InstallMode::PortableExe,
            ]
            .into_iter()
            .filter(|&m| m != resolution.mode)
            .filter_map(|m| {
                installer::resolve_install_asset(
                    &release,
                    app.as_ref().map(|a| a as &dyn InstallPolicy),
                    &service.hardware,
                    Some(m),
                )
                .ok()
            })
            .filter(|r| r.mode != resolution.mode && r.asset.url != resolution.asset.url)
            .collect();
            Ok(json!({
                "repository":repository, "appId":install_jobs::app_id(app.as_ref(), &repository),
                "versionTag":release.tag, "resolution":resolution, "alternatives":alternatives,
                "smartScreenMessage": resolution.smart_screen_tip.then_some("Windows SmartScreen 可能会提示未知发布者。请核对来源、签名和校验结果，无法确认时请取消运行。"),
            }))
        }
        Request::StoreInstall {
            repository,
            app_id,
            display_name,
            mode,
            create_desktop_shortcut,
            create_start_menu_shortcut,
            watch_repo,
            auto_launch_installer,
            route,
        } => {
            let Plan {
                repository,
                app,
                release,
                mut resolution,
            } = plan(service, &repository, app_id, mode).await?;
            let asset = &mut resolution.asset;
            if asset.sha256.is_none() {
                asset.sha256 = githubsp_lib::catalog::resolve_companion_sha256(
                    &service.network,
                    &release,
                    asset,
                )
                .await;
            }
            let last = service
                .state
                .borrow()
                .as_ref()
                .and_then(|s| s.last_directory.clone());
            let directory = match last.map(PathBuf::from).filter(|p| p.is_dir()) {
                Some(p) => p,
                None => preflight::create_directory_async(service.directory.join("Downloads"))
                    .await
                    .map_err(|e| e.to_string())?,
            };
            let snapshot = service
                .manager
                .create_with(
                    asset.url.clone(),
                    directory.clone(),
                    githubsp_lib::model::CreateOptions {
                        size: Some(asset.size),
                        asset_id: Some(asset.id),
                        official_sha256: asset.sha256.clone(),
                        preferred_route: route,
                        ..Default::default()
                    },
                )
                .await
                .map_err(|e| e.to_string())?;
            let task = snapshot
                .tasks
                .iter()
                .rev()
                .find(|t| {
                    t.details.asset_id == Some(asset.id)
                        && t.directory == directory
                        && t.url == asset.url
                        && !t.status.terminal()
                })
                .ok_or("未找到新建的下载任务")?;
            let mut job = InstallJobState::new(
                task,
                app.as_ref(),
                Some(resolution.mode),
                PendingInstall {
                    desktop: create_desktop_shortcut,
                    start_menu: create_start_menu_shortcut,
                    auto_launch: auto_launch_installer.unwrap_or(false),
                    expected: asset.sha256.clone(),
                    ..Default::default()
                },
            )?;
            if let Some(name) = display_name.filter(|s| {
                !s.trim().is_empty() && s.len() <= 400 && !s.chars().any(char::is_control)
            }) {
                job.display_name = name;
            }
            job.smart_screen_tip = resolution.smart_screen_tip;
            service.install_jobs.publish(&job);
            let warning = if watch_repo.unwrap_or(false) {
                service
                    .manager
                    .add_favorite(format!("https://github.com/{repository}"))
                    .await
                    .err()
                    .map(|e| e.to_string())
            } else {
                None
            };
            Ok(json!({"taskId":task.id,"job":job,"resolution":resolution,"watchError":warning}))
        }
        Request::InstallCompletedTask {
            task_id,
            mode,
            create_desktop_shortcut,
            create_start_menu_shortcut,
            auto_launch_installer,
        } => value(
            service
                .install_completed(
                    task_id,
                    mode,
                    PendingInstall {
                        desktop: create_desktop_shortcut,
                        start_menu: create_start_menu_shortcut,
                        auto_launch: auto_launch_installer.unwrap_or(false),
                        ..Default::default()
                    },
                )
                .await?,
        ),
        Request::InstallJobs => value(service.install_jobs.list()),
        Request::DismissInstallJob { task_id } => value(service.install_jobs.dismiss(&task_id)?),
        Request::InstalledApps => value(installed_apps(service).await?),
        Request::LaunchInstalledApp { app_id } => {
            value(service.open_installed(app_id, true).await?)
        }
        Request::LaunchInstaller { task_id } => value(service.launch_installer(task_id).await?),
        Request::OpenInstalledDir { app_id } => value(service.open_installed(app_id, false).await?),
        Request::UninstallInstalledApp { app_id } => {
            Ok(json!({"warnings": service.uninstall(app_id).await?}))
        }
        _ => Err("无效的商店请求".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use githubsp_lib::{model::StoredTask, store::Store};
    use sha2::{Digest, Sha256};
    use std::fs;

    async fn call(service: &Service, request: Value) -> Result<Value, String> {
        store_command(service, serde_json::from_value(request).unwrap()).await
    }

    #[tokio::test]
    async fn store_commands_use_local_catalog_and_isolated_root() {
        let tmp = tempfile::tempdir().unwrap();
        let service = Service::start(tmp.path().into(), None).await.unwrap();
        assert_eq!(service.install_root(), tmp.path().join("Apps"));
        let index = call(&service, json!({"type":"storeIndex"})).await.unwrap();
        assert_eq!(index["source"], "bundled");
        assert!(index["index"]["apps"].as_array().unwrap().len() > 1);
        assert_eq!(index["hardware"]["arch"], service.hardware.arch);
        assert_eq!(index["installedApps"], json!([]));
        assert_eq!(index["installJobs"], json!([]));
        let choices = call(
            &service,
            json!({"type":"storeAlternatives", "query":"source/chatbot"}),
        )
        .await
        .unwrap();
        assert!(!choices.as_array().unwrap().is_empty());
        for kind in ["storePreviewInstall", "storeInstall"] {
            assert!(call(&service, json!({"type":kind, "repository":"example/app","appId":"wrong","mode":"portable_zip"})).await.unwrap_err().contains("不匹配"));
        }
        assert!(call(
            &service,
            json!({"type":"launchInstaller","taskId":"unknown"})
        )
        .await
        .is_err());
        assert!(service.manager.snapshot().await.unwrap().tasks.is_empty());
        service.shutdown().await.unwrap();
    }

    const ID: &str = "77db2660-e337-4b26-b6a0-90b608d344ff";
    // 仅有 app.exe（内容为 test）的无压缩 ZIP。
    const ZIP: &[u8] = &[
        80, 75, 3, 4, 20, 0, 0, 0, 0, 0, 0, 0, 33, 0, 12, 126, 127, 216, 4, 0, 0, 0, 4, 0, 0, 0, 7,
        0, 0, 0, 97, 112, 112, 46, 101, 120, 101, 116, 101, 115, 116, 80, 75, 1, 2, 20, 0, 20, 0,
        0, 0, 0, 0, 0, 0, 33, 0, 12, 126, 127, 216, 4, 0, 0, 0, 4, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 128, 1, 0, 0, 0, 0, 97, 112, 112, 46, 101, 120, 101, 80, 75, 5, 6, 0, 0, 0, 0,
        1, 0, 1, 0, 53, 0, 0, 0, 41, 0, 0, 0, 0, 0,
    ];

    async fn fixture(
        root: &std::path::Path,
        filename: &str,
        status: &str,
        verification: &str,
    ) -> Arc<Service> {
        let path = root.join(filename);
        fs::write(&path, ZIP).unwrap();
        let task = serde_json::from_value(json!({
            "id":ID,"url":format!("https://github.com/example/app/releases/download/v1/{filename}"),
            "filename":filename,"directory":root,"status":status,"downloaded":ZIP.len(),
            "total":ZIP.len(),"speed":0.0,"verification":verification,"finalPath":path,
            "createdAt":1,"revision":1,"sha256":format!("{:x}",Sha256::digest(ZIP))
        }))
        .unwrap();
        let mut store = Store::open(&root.join("tasks.sqlite3")).unwrap();
        store
            .insert(&StoredTask {
                task,
                checkpoint: None,
            })
            .unwrap();
        store.close().unwrap();
        Service::start(root.into(), None).await.unwrap()
    }

    fn install_request() -> Value {
        json!({"type":"installCompletedTask","taskId":ID,"createDesktopShortcut":false,"createStartMenuShortcut":false})
    }

    #[tokio::test]
    async fn completed_zip_verifies_reinstalls_persists_and_uninstalls() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let service = fixture(root, "app.zip", "completed", "verified").await;
        let mut settings = service.manager.snapshot().await.unwrap().settings;
        settings.store.install_root = Some(root.join("自定义"));
        service.manager.settings(settings).await.unwrap();
        let first = call(&service, install_request()).await.unwrap();
        assert_eq!(first["stage"], "completed");
        let first_dir = PathBuf::from(first["installDir"].as_str().unwrap());
        assert!(first_dir.starts_with(dunce::canonicalize(root.join("自定义")).unwrap()));
        assert_eq!(fs::read(first_dir.join("app.exe")).unwrap(), b"test");
        let second = call(&service, install_request()).await.unwrap();
        assert_ne!(second["installDir"], first["installDir"]);
        assert_eq!(second["versionTag"], "v1");
        assert_eq!(second["shortcuts"], json!([]));
        let app_id = &first["appId"];
        let exe = PathBuf::from(second["executablePath"].as_str().unwrap());
        fs::write(root.join("app.zip"), vec![0; ZIP.len()]).unwrap();
        assert!(call(&service, install_request())
            .await
            .unwrap_err()
            .contains("SHA-256"));
        let jobs = call(&service, json!({"type":"installJobs"})).await.unwrap();
        assert_eq!(jobs[0]["stage"], "failed");
        call(&service, json!({"type":"dismissInstallJob","taskId":ID}))
            .await
            .unwrap();
        assert!(service.install_jobs.list().is_empty());
        service.shutdown().await.unwrap();
        drop(service);
        let service = Service::start(root.into(), None).await.unwrap();
        let apps = call(&service, json!({"type":"installedApps"}))
            .await
            .unwrap();
        assert_eq!(apps[0]["previousVersions"], json!([first_dir]));
        assert_eq!(apps[0]["verification"], "verified");
        assert_eq!(apps[0]["executableExists"], true);
        assert_eq!(apps[0]["installDirExists"], true);
        fs::remove_file(&exe).unwrap();
        assert_eq!(
            installed_apps(&service).await.unwrap()[0]["executableExists"],
            false
        );
        assert!(call(
            &service,
            json!({"type":"launchInstalledApp","appId":app_id})
        )
        .await
        .is_err());
        let result = call(
            &service,
            json!({"type":"uninstallInstalledApp","appId":app_id}),
        )
        .await
        .unwrap();
        assert_eq!(result["warnings"], json!([]));
        assert!(!first_dir.exists() && !exe.parent().unwrap().exists());
        assert!(root.join("app.zip").exists());
        assert!(service.manager.installed_apps().await.unwrap().is_empty());
        service.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn installer_waits_for_consent_and_rechecks_file_before_launch() {
        let tmp = tempfile::tempdir().unwrap();
        let service = fixture(tmp.path(), "setup.msi", "completed", "unverified").await;
        let job = call(&service, install_request()).await.unwrap();
        assert_eq!(job["stage"], "ready_to_launch");
        assert_eq!(job["verification"], "unverified");
        assert!(service.manager.installed_apps().await.unwrap().is_empty());
        fs::write(tmp.path().join("setup.msi"), b"changed").unwrap();
        assert!(
            call(&service, json!({"type":"launchInstaller","taskId":ID}))
                .await
                .unwrap_err()
                .contains("SHA-256")
        );
        service.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn listener_handles_terminal_downloads_and_checks_companion_hash() {
        for (status, verification, expected, stage) in [
            ("failed", "pending", None, "failed"),
            ("cancelled", "pending", None, "cancelled"),
            ("completed", "failed", None, "failed"),
            ("completed", "unverified", Some("0".repeat(64)), "failed"),
            (
                "completed",
                "unverified",
                Some(format!("{:x}", Sha256::digest(ZIP))),
                "completed",
            ),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let service = fixture(tmp.path(), "app.zip", status, verification).await;
            let task = service.manager.task(ID.into()).await.unwrap();
            let mut rx = service.install_jobs.subscribe();
            let options = PendingInstall {
                desktop: Some(false),
                start_menu: Some(false),
                expected,
                ..Default::default()
            };
            service
                .install_jobs
                .publish(&InstallJobState::new(&task, None, None, options).unwrap());
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                rx.wait_for(|jobs| jobs.first().is_some_and(|j| j.stage == stage)),
            )
            .await
            .unwrap()
            .unwrap();
            let apps = service.manager.installed_apps().await.unwrap();
            if stage == "completed" {
                assert_eq!(
                    apps[0].verification,
                    githubsp_lib::model::Verification::Verified
                );
                assert!(apps[0].executable_path.as_ref().unwrap().is_file());
            } else {
                assert!(!service.install_root().exists() && apps.is_empty());
            }
            service.shutdown().await.unwrap();
        }
    }

    #[test]
    fn request_contract_rejects_unknown_actions_and_preserves_camel_case() {
        assert!(action("execute").is_err());
        assert!(matches!(
            serde_json::from_value::<Request>(json!({"type":"setWindowTheme","dark":true})),
            Ok(Request::SetWindowTheme { dark: true })
        ));
        let request: Request = serde_json::from_value(json!({"type":"browse","input":"https://github.com/a/b","page":1,"includePrerelease":false})).unwrap();
        assert!(matches!(
            request,
            Request::Browse {
                page: 1,
                include_prerelease: false,
                ..
            }
        ));
        assert!(serde_json::from_value::<Request>(
            json!({"type":"history","query":"","page":1,"status":"invalid"})
        )
        .is_err());
    }

    #[test]
    fn desktop_history_keeps_legacy_defaults_and_accepts_rail_options() {
        let history = |data| serde_json::from_value::<Request>(data).unwrap();
        assert!(matches!(
            history(json!({"type":"history","query":"","page":1})),
            Request::History {
                check_files: None,
                by_completion: None,
                ..
            }
        ));
        assert!(matches!(
            history(
                json!({"type":"history","query":"","page":1,"checkFiles":false,"byCompletion":true})
            ),
            Request::History {
                check_files: Some(false),
                by_completion: Some(true),
                ..
            }
        ));
    }

    #[test]
    fn queue_moves_support_drag_to_index_and_keep_old_directions() {
        let ids = || ["a", "b", "c", "d"].map(String::from).to_vec();
        assert_eq!(
            moved(ids(), "a", "to", Some(2)).unwrap(),
            ["b", "c", "a", "d"]
        );
        assert_eq!(
            moved(ids(), "d", "to", Some(0)).unwrap(),
            ["d", "a", "b", "c"]
        );
        assert_eq!(
            moved(ids(), "b", "to", Some(99)).unwrap(),
            ["a", "c", "d", "b"]
        );
        assert_eq!(moved(ids(), "c", "up", None).unwrap(), ["a", "c", "b", "d"]);
        assert_eq!(moved(ids(), "d", "down", None).unwrap(), ids());
        assert_eq!(
            moved(ids(), "c", "top", None).unwrap(),
            ["c", "a", "b", "d"]
        );
        assert!(moved(ids(), "c", "to", None).is_err());
        assert!(moved(ids(), "x", "up", None).is_err());
        let request: Request =
            serde_json::from_value(json!({"type":"reorder","id":"a","direction":"to","index":3}))
                .unwrap();
        assert!(matches!(request, Request::Reorder { index: Some(3), .. }));
        let request: Request =
            serde_json::from_value(json!({"type":"reorder","id":"a","direction":"up"})).unwrap();
        assert!(matches!(request, Request::Reorder { index: None, .. }));
    }
}
