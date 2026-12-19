#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod agent;
mod commands;
mod hardware;
mod install_jobs;
mod log;
mod platform;
mod service;
mod system_actions;

use service::Service;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use tauri::window::{Color, ProgressBarState, ProgressBarStatus};
use tauri::{Emitter, Manager};

fn canvas_color(dark: bool) -> Color {
    let (r, g, b) = platform::canvas_rgb(dark);
    Color(r, g, b, 255)
}

fn main() {
    if let Err(error) = run() {
        eprintln!("GitHubSP 启动失败：{error}");
        rfd::MessageDialog::new()
            .set_title("GitHubSP 启动失败")
            .set_description(format!(
                "{error}\n\n请保留原有任务数据。免安装版需要可用的 WebView2 Runtime。"
            ))
            .set_level(rfd::MessageLevel::Error)
            .show();
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    // 离线便携包可把固定版本 WebView2 放在程序旁；普通包使用系统运行时。
    let executable = std::env::current_exe()?;
    let parent = executable.parent().ok_or("程序路径无父目录")?;
    let runtime = parent.join("webview2");
    if runtime.join("msedgewebview2.exe").is_file() {
        std::env::set_var("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER", runtime);
    }
    let startup = platform::startup(parent)?;
    let locations = startup.locations.clone();
    let result = run_with_startup(startup);
    if let (Err(error), Some(locations)) = (&result, locations) {
        let rollback = (|| -> Result<bool, Box<dyn std::error::Error>> {
            if let Some(pending) = locations
                .load()?
                .pending
                .filter(|p| p.phase == githubsp_lib::relocation::Phase::Switched)
            {
                let _target = if pending.target.exists() {
                    Some(platform::DirectoryLock::acquire(&pending.target)?)
                } else {
                    None
                };
                let _source = platform::DirectoryLock::acquire(&pending.source)?;
                if !locations.load()?.pending.as_ref().is_some_and(|current| {
                    current.phase == pending.phase
                        && current.source == pending.source
                        && current.target == pending.target
                }) {
                    return Err("迁移记录在取得目录锁前发生变化，未回退数据位置。".into());
                }
                locations.rollback(&format!("新界面启动失败：{error}"))?;
                return Ok(true);
            }
            Ok(false)
        })();
        match rollback {
            Ok(true) => {
                return Err(
                    format!("{error}\n已恢复原数据位置，请重新启动。目标副本仍保留。").into(),
                )
            }
            Err(cause) => return Err(format!("{error}\n回退数据位置失败：{cause}").into()),
            Ok(false) => {}
        }
    }
    result
}

fn run_with_startup(startup: platform::Startup) -> Result<(), Box<dyn std::error::Error>> {
    let locations = startup.locations.clone();
    if let Some(locations) = &locations {
        if startup
            .state
            .pending
            .as_ref()
            .is_some_and(|p| p.phase == githubsp_lib::relocation::Phase::Switched)
        {
            let _target = if startup.directory.exists() {
                Some(platform::DirectoryLock::acquire(&startup.directory)?)
            } else {
                None
            };
            locations.verify_before_start()?;
        }
    }
    let directory = if startup.state.active.is_some() {
        githubsp_lib::relocation::existing_database(&startup.directory)?
    } else {
        std::fs::create_dir_all(&startup.directory)?;
        startup.directory
    };
    let activation = Arc::new(Mutex::new(None::<tauri::AppHandle>));
    let target = activation.clone();
    let Some(_instance) =
        platform::Instance::acquire(&platform::instance_id(&directory)?, move || {
            if let Ok(app) = target.lock() {
                if let Some(app) = app.as_ref() {
                    show_main(app);
                }
            }
        })?
    else {
        return Ok(());
    };
    let _data_guard = githubsp_lib::relocation::DirectoryGuard::acquire(&directory)?;
    if let Some(locations) = &locations {
        let state = locations.load()?;
        if std::fs::canonicalize(locations.selected(&state))? != std::fs::canonicalize(&directory)?
        {
            return Err("数据位置在启动期间变化，请重新启动。".into());
        }
        if state.pending.as_ref().is_some_and(|p| {
            matches!(
                p.phase,
                githubsp_lib::relocation::Phase::Prepared
                    | githubsp_lib::relocation::Phase::Verified
            )
        }) {
            locations.rollback("上次迁移在切换前中断")?;
        }
    }
    let service = tauri::async_runtime::block_on(Service::start(directory, locations.clone()))?;
    let api = service.clone();
    let main_loaded = AtomicBool::new(false);
    let last_maximized = AtomicBool::new(false);
    let app = tauri::Builder::default()
        .manage(service.clone())
        .invoke_handler(tauri::generate_handler![
            commands::dispatch,
            commands::window_control
        ])
        .on_page_load(move |webview, payload| {
            // 首屏应用外观后再显示，后续重载不能唤起隐藏到托盘的窗口。
            if webview.label() == "main"
                && matches!(payload.event(), tauri::webview::PageLoadEvent::Finished)
                && !main_loaded.swap(true, Ordering::Relaxed)
            {
                show_main(webview.app_handle());
            }
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            *activation.lock().map_err(|_| "窗口激活状态异常")? = Some(handle.clone());
            install_tray(app.handle())?;
            if let Some(window) = app.get_webview_window("main") {
                #[cfg(windows)]
                if let Ok(hwnd) = window.hwnd() {
                    platform::enable_rounded_frame(hwnd.0);
                    platform::configure_window_surface(hwnd.0, false);
                }
                let _ = window.set_background_color(Some(canvas_color(false)));
            }
            // 窗口和服务就绪后才把迁移标记为已投入使用。
            if let Some(locations) = &locations {
                locations.mark_started()?;
                let locations = locations.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let pending = match locations.load() {
                        Ok(state) => state.pending,
                        Err(error) => {
                            log::write("warn", &format!("迁移记录读取失败，下次启动重试：{error}"));
                            return;
                        }
                    };
                    if let Some(pending) = pending {
                        let _source = if pending.source.exists() {
                            match platform::DirectoryLock::acquire(&pending.source) {
                                Ok(lock) => Some(lock),
                                Err(error) => {
                                    log::write(
                                        "warn",
                                        &format!("原目录暂不可用，下次启动重试清理：{error}"),
                                    );
                                    return;
                                }
                            }
                        } else {
                            None
                        };
                        if let Err(error) = locations.finish() {
                            log::write("error", &format!("数据迁移收尾失败：{error}"));
                        }
                    }
                });
            }
            let start = api.clone();
            tauri::async_runtime::spawn(async move {
                start.library.start();
            });
            stream_state(handle, api.clone());
            Ok(())
        })
        .on_window_event(move |window, event| {
            if matches!(event, tauri::WindowEvent::Resized(_)) && window.label() == "main" {
                let current = window.is_maximized().unwrap_or(false);
                if let Some(maximized) = maximized_change(&last_maximized, current) {
                    let _ = window.emit_to("main", "window-maximized", maximized);
                }
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let state = window.state::<Arc<Service>>();
                if commands::exit_if_failed(window.app_handle(), &state) {
                    return;
                }
                if window.label() == "notice" {
                    let _ = window.hide();
                    return;
                }
                if state
                    .state
                    .borrow()
                    .as_ref()
                    .is_some_and(|s| s.settings.close_to_tray)
                {
                    let _ = window.hide();
                } else {
                    tauri::async_runtime::spawn(commands::quit(
                        window.app_handle().clone(),
                        state.inner().clone(),
                    ));
                }
            }
        })
        .build(tauri::generate_context!());
    let mut app = match app {
        Ok(app) => app,
        Err(error) => {
            let _ = tauri::async_runtime::block_on(service.shutdown());
            return Err(error.into());
        }
    };
    // 程序不使用原始鼠标/键盘设备事件。默认情况下窗口获得焦点时会注册原始输入，
    // 每次鼠标移动、滚轮都要在界面线程上处理一遍；高回报率鼠标下会占满界面线程，
    // 使 WebView2 的滚轮输入被扣住、成批放出，表现为滚动时一顿一顿。
    app.set_device_event_filter(tauri::DeviceEventFilter::Always);
    app.run(move |app, event| {
        if let tauri::RunEvent::ExitRequested { api, .. } = event {
            if !service.exit_ready.load(Ordering::Acquire) {
                api.prevent_exit();
                tauri::async_runtime::spawn(commands::quit(app.clone(), service.clone()));
            }
        }
    });
    Ok(())
}

fn maximized_change(last: &AtomicBool, current: bool) -> Option<bool> {
    (last.swap(current, Ordering::Relaxed) != current).then_some(current)
}

#[test]
fn resizing_only_reports_maximize_and_restore_transitions() {
    let last = AtomicBool::new(false);
    let events: Vec<_> = [false, false, true, true, false, false]
        .into_iter()
        .filter_map(|current| maximized_change(&last, current))
        .collect();
    assert_eq!(events, [true, false]);
}

fn show_main(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        // 系统可能拒绝抢占焦点，网页收不到 focus 事件；单独通知界面窗口已被唤起。
        let _ = window.emit("window-activated", ());
    }
}

fn install_tray(app: &tauri::AppHandle) -> tauri::Result<()> {
    use tauri::{
        menu::{Menu, MenuItem},
        tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    };
    let show = MenuItem::with_id(app, "show", "打开 GitHubSP", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "保存并退出", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;
    TrayIconBuilder::with_id("main")
        .icon(tauri::image::Image::from_bytes(include_bytes!(
            "../icons/tray.png"
        ))?)
        .tooltip("GitHubSP · 下载工作台")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => show_main(app),
            "quit" => {
                let service = app.state::<Arc<Service>>().inner().clone();
                tauri::async_runtime::spawn(commands::quit(app.clone(), service));
            }
            _ => (),
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                show_main(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

fn compute_taskbar_progress(tasks: &[githubsp_lib::model::Task]) -> ProgressBarState {
    use githubsp_lib::model::TaskStatus::{Failed, Paused, Queued, WaitingNetwork};
    use ProgressBarStatus as Bar;

    let running = tasks.iter().any(|task| task.status.running());
    let paused = tasks
        .iter()
        .any(|task| matches!(task.status, Paused | WaitingNetwork));
    let (status, progress) = if running || paused {
        let (mut downloaded, mut total) = (0u128, 0u128);
        for task in tasks {
            let included = task.status == Queued
                || if running {
                    task.status.running()
                } else {
                    matches!(task.status, Paused | WaitingNetwork)
                };
            if included {
                if let Some(size) = task.total.filter(|&size| size > 0) {
                    downloaded += u128::from(task.downloaded.min(size));
                    total += u128::from(size);
                }
            }
        }
        let percent = (downloaded * 100).checked_div(total).map(|n| n as u64);
        if !running {
            (Bar::Paused, percent.or(Some(100)))
        } else if percent.is_some() {
            (Bar::Normal, percent)
        } else {
            (Bar::Indeterminate, None)
        }
    } else if tasks.iter().any(|task| task.status == Failed) {
        (Bar::Error, Some(100))
    } else {
        (Bar::None, None)
    };
    ProgressBarState {
        status: Some(status),
        progress,
    }
}

fn stream_state(app: tauri::AppHandle, service: Arc<Service>) {
    let mut installs = service.install_jobs.subscribe();
    let install_app = app.clone();
    let mut stop = service.agent_stop.subscribe();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::select! {
                _ = stop.changed() => break,
                result = installs.changed() => {
                    if result.is_err() { break; }
                    let _ = install_app.emit_to("main", "store-install-state", installs.borrow_and_update().clone());
                }
            }
        }
    });
    tauri::async_runtime::spawn(async move {
        let (notice_tx, mut notice_rx) = tokio::sync::mpsc::channel::<()>(1);
        let notice_app = app.clone();
        let notice_state = service.state.clone();
        tauri::async_runtime::spawn(async move {
            while notice_rx.recv().await.is_some() {
                if notice_state
                    .borrow()
                    .as_ref()
                    .is_none_or(|state| state.notices.is_empty())
                {
                    continue;
                }
                let handle = notice_app.clone();
                if let Err(error) =
                    tauri::async_runtime::spawn_blocking(move || show_notice(&handle)).await
                {
                    log::write("error", &format!("提醒窗口显示失败：{error}"));
                }
            }
        });
        let mut receiver = service.state.clone();
        let mut previous: Option<Arc<githubsp_lib::model::Snapshot>> = None;
        let mut last_tray: Option<(usize, usize)> = None;
        let mut last_progress = None;
        let mut timer = tokio::time::interval(std::time::Duration::from_millis(250));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        while !service.closing.load(Ordering::Acquire) {
            if receiver.changed().await.is_err() {
                break;
            }
            timer.tick().await;
            let Some(snapshot) = receiver.borrow_and_update().clone() else {
                continue;
            };
            log::set_enabled(snapshot.settings.log_enabled);
            if service.closing.load(Ordering::Acquire) {
                break;
            }
            let progress = compute_taskbar_progress(&snapshot.tasks);
            let key = (
                progress.status.as_ref().map(std::mem::discriminant),
                progress.progress,
            );
            if last_progress != Some(key) {
                if let Some(window) = app.get_webview_window("main") {
                    if window.set_progress_bar(progress).is_ok() {
                        last_progress = Some(key);
                    }
                }
            }
            if let Some(previous) = &previous {
                log::transitions(previous, &snapshot);
                let background = app.get_webview_window("main").is_some_and(|w| {
                    !w.is_visible().unwrap_or(false) || !w.is_focused().unwrap_or(false)
                });
                let new_notice = snapshot.notices.iter().any(|notice| {
                    !previous.notices.iter().any(|old| old.id == notice.id)
                        && match notice.kind {
                            githubsp_lib::model::NoticeKind::DownloadCompleted => {
                                background && snapshot.settings.background_completion_notice
                            }
                            githubsp_lib::model::NoticeKind::FavoriteUpdated => {
                                snapshot.settings.watch_notifications
                            }
                            githubsp_lib::model::NoticeKind::DownloadFailed => false,
                        }
                });
                if new_notice {
                    let _ = notice_tx.try_send(());
                }
            }
            let unread = snapshot
                .favorites
                .iter()
                .filter(|f| snapshot.watch_state.is_unread(f))
                .count();
            let tray_state = (snapshot.total_tasks, unread);
            if last_tray != Some(tray_state) {
                last_tray = Some(tray_state);
                if let Some(tray) = app.tray_by_id("main") {
                    let _ = tray.set_tooltip(Some(format!(
                        "GitHubSP · {} 个任务 · {unread} 项更新",
                        snapshot.total_tasks
                    )));
                }
            }
            if let Err(error) = app.emit("workspace-state", snapshot.as_ref()) {
                log::write("error", &format!("界面状态发送失败：{error}"));
            }
            previous = Some(snapshot);
        }
    });
}

fn show_notice(app: &tauri::AppHandle) {
    let theme = app
        .get_webview_window("main")
        .and_then(|window| window.theme().ok());
    let background = canvas_color(theme == Some(tauri::Theme::Dark));
    if let Some(window) = app.get_webview_window("notice") {
        let _ = window.set_theme(theme);
        let _ = window.set_background_color(Some(background));
        #[cfg(windows)]
        let shown = window.hwnd().map(|hwnd| {
            platform::enable_rounded_frame(hwnd.0);
            use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
            // HWND 来自仍由 Tauri 持有的提醒窗口，返回值仅表示此前是否可见。
            unsafe {
                ShowWindow(hwnd.0, SW_SHOWNOACTIVATE);
            }
        });
        #[cfg(not(windows))]
        let shown = window.show();
        if let Err(error) = shown {
            log::write("error", &format!("提醒窗口显示失败：{error}"));
        } else {
            let _ = window.emit("notice-shown", ());
        }
        return;
    }
    let result = tauri::WebviewWindowBuilder::new(
        app,
        "notice",
        tauri::WebviewUrl::App("index.html?notice".into()),
    )
    .title("GitHubSP 更新与下载提醒")
    .inner_size(380.0, 290.0)
    .resizable(false)
    .decorations(false)
    .theme(theme)
    .background_color(background)
    .shadow(true)
    .always_on_top(true)
    .skip_taskbar(true)
    .focused(false)
    .build();
    match result {
        Ok(window) => {
            let _ = window.set_background_color(Some(background));
            #[cfg(windows)]
            if let Ok(hwnd) = window.hwnd() {
                platform::enable_rounded_frame(hwnd.0);
            }
            if let Ok(Some(monitor)) = window.primary_monitor() {
                let scale = monitor.scale_factor();
                let position = monitor.position();
                let size = monitor.size();
                let x = position.x + size.width as i32 - (400.0 * scale) as i32;
                let y = position.y + size.height as i32 - (365.0 * scale) as i32;
                let _ = window.set_position(tauri::PhysicalPosition::new(
                    x.max(position.x),
                    y.max(position.y),
                ));
            }
        }
        Err(error) => log::write("error", &format!("提醒窗口初始化失败：{error}")),
    }
}

#[cfg(test)]
mod taskbar_tests {
    use super::*;
    use githubsp_lib::model::{
        Task,
        TaskStatus::{self, *},
    };
    use ProgressBarStatus as Bar;

    fn task(status: TaskStatus, downloaded: u64, total: Option<u64>) -> Task {
        serde_json::from_value(serde_json::json!({
            "id":"1", "url":"", "filename":"test", "directory":"", "status":status,
            "downloaded":downloaded, "total":total, "speed":0, "verification":"pending",
            "createdAt":0, "revision":0
        }))
        .unwrap()
    }

    fn check(tasks: &[Task], status: Bar, progress: Option<u64>) {
        let state = compute_taskbar_progress(tasks);
        assert_eq!(
            std::mem::discriminant(&state.status.unwrap()),
            std::mem::discriminant(&status)
        );
        assert_eq!(state.progress, progress);
    }

    #[test]
    fn idle_and_failure() {
        check(&[], Bar::None, None);
        check(
            &[
                task(Completed, 4, Some(4)),
                task(Cancelled, 1, None),
                task(Queued, 0, Some(4)),
            ],
            Bar::None,
            None,
        );
        check(
            &[task(Failed, 0, None), task(Completed, 9, Some(9))],
            Bar::Error,
            Some(100),
        );
    }

    #[test]
    fn paused_overrides_failure() {
        for status in [Paused, WaitingNetwork] {
            check(
                &[task(status, 0, None), task(Failed, 5, Some(8))],
                Bar::Paused,
                Some(100),
            );
        }
        check(
            &[task(Paused, 3, Some(4)), task(WaitingNetwork, 1, Some(6))],
            Bar::Paused,
            Some(40),
        );
    }

    #[test]
    fn running_weights_only_known_active_and_queued_bytes() {
        for status in [
            Downloading,
            Probing,
            Retrying,
            Verifying,
            Pausing,
            Cancelling,
        ] {
            check(
                &[
                    task(status, 9, None),
                    task(Queued, 0, Some(0)),
                    task(Paused, 1, Some(2)),
                ],
                Bar::Indeterminate,
                None,
            );
        }
        check(
            &[task(Probing, 0, None), task(Queued, 0, Some(1))],
            Bar::Normal,
            Some(0),
        );
        check(
            &[
                task(Downloading, 5, Some(8)),
                task(Queued, 1, Some(10)),
                task(Verifying, 1, Some(0)),
                task(Failed, 3, Some(3)),
                task(Paused, 5, Some(8)),
                task(Completed, 4, Some(4)),
            ],
            Bar::Normal,
            Some(33),
        );
    }

    #[test]
    fn clamps_each_task_and_uses_wide_sums() {
        check(
            &[task(Downloading, u64::MAX, Some(1))],
            Bar::Normal,
            Some(100),
        );
        check(
            &[
                task(Downloading, u64::MAX, Some(u64::MAX)),
                task(Verifying, u64::MAX, Some(u64::MAX)),
                task(Queued, 0, Some(u64::MAX)),
            ],
            Bar::Normal,
            Some(66),
        );
    }
}
