use githubsp_lib::model::Snapshot;
use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{sync_channel, SyncSender},
        OnceLock,
    },
};

static LOG: OnceLock<SyncSender<String>> = OnceLock::new();
static DIRECTORY: OnceLock<PathBuf> = OnceLock::new();
static ENABLED: AtomicBool = AtomicBool::new(true);

const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

pub fn init(data_directory: &Path, enabled: bool) {
    set_enabled(enabled);
    let directory = data_directory.join("logs");
    if DIRECTORY.set(directory.clone()).is_err() {
        return;
    }
    let (tx, rx) = sync_channel::<String>(256);
    let path = directory.join("githubsp.log");
    if std::thread::Builder::new()
        .name("githubsp-log".into())
        .spawn(move || {
            let mut file = None;
            let mut size = 0;
            for line in rx {
                if !ENABLED.load(Ordering::Acquire) {
                    continue;
                }
                if file.is_none() || size >= MAX_LOG_BYTES {
                    drop(file.take());
                    if std::fs::create_dir_all(&directory).is_err() {
                        continue;
                    }
                    size = path.metadata().map_or(0, |meta| meta.len());
                    if size >= MAX_LOG_BYTES {
                        if std::fs::rename(&path, directory.join("githubsp.previous.log")).is_err()
                        {
                            continue;
                        }
                        size = 0;
                    }
                    file = OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&path)
                        .ok();
                }
                if let Some(out) = file.as_mut() {
                    if out.write_all(line.as_bytes()).is_ok() {
                        size += line.len() as u64;
                    } else {
                        file = None;
                    }
                }
            }
        })
        .is_err()
    {
        return;
    }
    let _ = LOG.set(tx);
    githubsp_lib::logging::set_logger(|level, message| write(level.as_str(), message));
    write("info", "应用启动");
}

pub fn path() -> Option<PathBuf> {
    DIRECTORY
        .get()
        .map(|directory| directory.join("githubsp.log"))
}

pub fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Release);
}

fn format_utc_iso8601(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let rem = seconds % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;
    // Howard Hinnant civil_from_days
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn sanitize_line(message: &str) -> String {
    message.replace(['\r', '\n'], " ")
}

fn redact_user_path(path: &Path) -> String {
    redact(
        &path.display().to_string(),
        &std::env::var("USERPROFILE").unwrap_or_default(),
    )
}

fn redact(text: &str, profile: &str) -> String {
    let text = text.replace('/', "\\");
    let text = crate::platform::normalize_path(&text);
    let profile = profile.trim_end_matches(['\\', '/']);
    if !profile.is_empty()
        && text
            .get(..profile.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(profile))
    {
        let rest = &text[profile.len()..];
        if rest.is_empty() || rest.starts_with('\\') {
            return format!("%USERPROFILE%{rest}");
        }
    }
    text.into_owned()
}

#[test]
fn redacts_only_whole_profile_paths() {
    assert_eq!(
        redact(r"\\?\C:\Users\Ann/a", r"C:\Users\Ann"),
        r"%USERPROFILE%\a"
    );
    assert_eq!(redact(r"C:\Users\Anna", r"C:\Users\Ann"), r"C:\Users\Anna");
}

pub fn write(level: &str, message: &str) {
    if !ENABLED.load(Ordering::Acquire) {
        return;
    }
    let Some(log) = LOG.get() else {
        return;
    };
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let line = format!(
        "[{}] {} {}\n",
        format_utc_iso8601(seconds),
        level,
        sanitize_line(message)
    );
    let _ = log.try_send(line);
}

pub fn transitions(previous: &Snapshot, next: &Snapshot) {
    use githubsp_lib::model::TaskStatus;

    if !previous.checking.active && next.checking.active {
        write(
            "info",
            &format!(
                "开始检查收藏：{} 项，间隔 {}ms",
                next.checking.total, next.settings.watch_interval_ms
            ),
        );
    } else if previous.checking.active && !next.checking.active {
        write(
            "info",
            &format!(
                "收藏检查结束：{}/{}，取消={}",
                next.checking.done, next.checking.total, next.checking.cancelled
            ),
        );
    }
    for task in &next.tasks {
        let before = previous.tasks.iter().find(|old| old.id == task.id);
        if before.is_some_and(|old| old.status != task.status)
            && matches!(
                task.status,
                TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled
            )
        {
            write(
                if task.status == TaskStatus::Failed {
                    "warn"
                } else {
                    "info"
                },
                &format!(
                    "任务 {} → {:?}{}",
                    task.filename,
                    task.status,
                    task.error
                        .as_ref()
                        .map(|error| format!("：{error}"))
                        .unwrap_or_default()
                ),
            );
        }
    }
    if previous.api_status.error != next.api_status.error {
        write(
            "warn",
            &format!(
                "GitHub API 状态变化：来源={:?} 剩余={:?} 错误={:?}",
                next.api_status.source, next.api_status.remaining, next.api_status.error
            ),
        );
    }
    let unread = |snapshot: &Snapshot| {
        snapshot
            .favorites
            .iter()
            .filter(|favorite| snapshot.watch_state.is_unread(favorite))
            .count()
    };
    let (before, after) = (unread(previous), unread(next));
    if before != after {
        write("info", &format!("收藏未读更新：{before} → {after}"));
    }
}

pub fn diagnostics(snapshot: &Snapshot, data_directory: &Path) -> String {
    let mut text = String::new();
    text.push_str(&format!("GitHubSP v{}\n", env!("CARGO_PKG_VERSION")));
    text.push_str(&format!(
        "系统：{} {}\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    text.push_str(&format!("数据目录：{}\n", redact_user_path(data_directory)));
    if let Some(path) = path() {
        text.push_str(&format!("日志文件：{}\n", redact_user_path(&path)));
    }
    text.push_str(&format!(
        "收藏检查：{} 项，自动下载={}，提醒={}\n",
        snapshot.favorites.len(),
        snapshot.settings.watch_auto_download,
        snapshot.settings.watch_notifications
    ));
    text.push_str(&format!(
        "检查间隔：{} 毫秒，上次检查：{}\n",
        snapshot.settings.watch_interval_ms,
        snapshot
            .checking
            .finished_at
            .map(|at| format_utc_iso8601(at / 1000))
            .unwrap_or_else(|| "尚未检查".into())
    ));
    text.push_str(&format!(
        "GitHub API：剩余 {:?}/{:?}，来源={:?}，错误={:?}\n",
        snapshot.api_status.remaining,
        snapshot.api_status.limit,
        snapshot.api_status.source,
        snapshot.api_status.error
    ));
    if let Some(error) = &snapshot.error {
        text.push_str(&format!("当前错误：{error}\n"));
    }
    let failed: Vec<_> = snapshot
        .favorites
        .iter()
        .filter_map(|favorite| {
            favorite
                .error
                .as_ref()
                .map(|error| format!("  {}：{error}", favorite.repository))
        })
        .collect();
    if !failed.is_empty() {
        text.push_str("检查失败项：\n");
        text.push_str(&failed.join("\n"));
        text.push('\n');
    }
    text
}
