use githubsp_lib::model::Snapshot;
use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex, OnceLock,
    },
};

static LOG: OnceLock<Mutex<Option<File>>> = OnceLock::new();
static DIRECTORY: OnceLock<PathBuf> = OnceLock::new();
static ENABLED: AtomicBool = AtomicBool::new(true);
static WRITTEN_BYTES: AtomicU64 = AtomicU64::new(0);

const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

pub fn init(data_directory: &Path) -> PathBuf {
    let directory = data_directory.join("logs");
    let path = directory.join("githubsp.log");
    let mut initial_size = 0_u64;
    let file = std::fs::create_dir_all(&directory).ok().and_then(|()| {
        let len = path.metadata().map(|meta| meta.len()).unwrap_or(0);
        if len > MAX_LOG_BYTES {
            let rotated = directory.join("githubsp.previous.log");
            let _ = std::fs::rename(&path, rotated);
        } else {
            initial_size = len;
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .ok()
    });
    WRITTEN_BYTES.store(initial_size, Ordering::Release);
    let _ = DIRECTORY.set(directory);
    let _ = LOG.set(Mutex::new(file));
    githubsp_lib::logging::set_logger(|level, message| write(level.as_str(), message));
    write("info", "应用启动");
    path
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
    let text = path.display().to_string();
    if let Ok(profile) = std::env::var("USERPROFILE") {
        if !profile.is_empty() {
            if let Some(rest) = text
                .get(..profile.len())
                .filter(|prefix| prefix.eq_ignore_ascii_case(&profile))
                .map(|_| &text[profile.len()..])
            {
                return format!("%USERPROFILE%{rest}");
            }
        }
    }
    text
}

pub fn write(level: &str, message: &str) {
    if !ENABLED.load(Ordering::Acquire) {
        return;
    }
    let Some(log) = LOG.get() else {
        return;
    };
    let Ok(mut log) = log.lock() else {
        return;
    };
    if log.is_none() {
        return;
    }
    if WRITTEN_BYTES.load(Ordering::Acquire) >= MAX_LOG_BYTES {
        log.take();
        if let Some(directory) = DIRECTORY.get() {
            let path = directory.join("githubsp.log");
            let _ = std::fs::rename(&path, directory.join("githubsp.previous.log"));
            *log = OpenOptions::new().create(true).append(true).open(path).ok();
            WRITTEN_BYTES.store(0, Ordering::Release);
        }
    }
    let Some(file) = log.as_mut() else {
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
    if file.write_all(line.as_bytes()).is_ok() {
        WRITTEN_BYTES.fetch_add(line.len() as u64, Ordering::Relaxed);
        let _ = file.flush();
    }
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
            .map(|at| at.to_string())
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
