use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }
}

type Sink = Box<dyn Fn(LogLevel, &str) + Send + Sync>;

static LOGGER: OnceLock<Sink> = OnceLock::new();

/// 注册核心库日志回调；桌面宿主在启动初始化日志后调用一次。
pub fn set_logger(sink: impl Fn(LogLevel, &str) + Send + Sync + 'static) {
    let _ = LOGGER.set(Box::new(sink));
}

pub fn log(level: LogLevel, message: &str) {
    if let Some(sink) = LOGGER.get() {
        sink(level, message);
    } else if cfg!(debug_assertions) {
        eprintln!("[{}] {message}", level.as_str());
    }
}

pub fn warn(message: &str) {
    log(LogLevel::Warn, message);
}

pub fn error(message: &str) {
    log(LogLevel::Error, message);
}
