use crate::{
    error::{DownloadError, ErrorKind, Result},
    store::Store,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tokio::sync::Semaphore;

pub(super) struct Readers {
    path: PathBuf,
    gate: Arc<Semaphore>,
    backups: Arc<Semaphore>,
    connection: Arc<Mutex<Option<Store>>>,
    closing: AtomicBool,
}

impl Readers {
    pub fn new(path: &Path) -> Arc<Self> {
        Arc::new(Self {
            path: path.to_owned(),
            backups: Arc::new(Semaphore::new(1)),
            gate: Arc::new(Semaphore::new(1)),
            connection: Arc::new(Mutex::new(None)),
            closing: AtomicBool::new(false),
        })
    }

    pub async fn run<T: Send + 'static>(
        self: &Arc<Self>,
        read: impl FnOnce(&mut Store, &AtomicBool) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        if self.closing.load(Ordering::Acquire) {
            return Err(DownloadError::cancelled());
        }
        let permit = self
            .gate
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| DownloadError::cancelled())?;
        if self.closing.load(Ordering::Acquire) {
            return Err(DownloadError::cancelled());
        }
        let readers = self.clone();
        tokio::task::spawn_blocking(move || {
            // 许可随阻塞任务持有；复用单条常驻只读连接避免每次重开与 15+ 条 schema 校验。
            let _permit = permit;
            let cached = readers
                .connection
                .lock()
                .ok()
                .and_then(|mut slot| slot.take());
            let mut store = match cached {
                Some(store) => store,
                None => Store::open_readonly(&readers.path)?,
            };
            let result = read(&mut store, &readers.closing);
            let keep = result
                .as_ref()
                .err()
                .is_none_or(|e| e.kind != ErrorKind::Storage)
                && !readers.closing.load(Ordering::Acquire);
            if keep {
                if let Ok(mut slot) = readers.connection.lock() {
                    *slot = Some(store);
                } else {
                    let _ = store.close();
                }
            } else {
                let _ = store.close();
            }
            let result = result?;
            if readers.closing.load(Ordering::Acquire) {
                return Err(DownloadError::cancelled());
            }
            Ok(result)
        })
        .await
        .map_err(|error| DownloadError::new(ErrorKind::Storage, format!("读取任务异常：{error}")))?
    }

    pub async fn backup(
        self: &Arc<Self>,
        read: impl FnOnce(&mut Store, &AtomicBool) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let permit = self
            .backups
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| DownloadError::cancelled())?;
        let readers = self.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            if readers.closing.load(Ordering::Acquire) {
                return Err(DownloadError::cancelled());
            }
            let mut store = Store::open_readonly(&readers.path)?;
            read(&mut store, &readers.closing)?;
            store.close()
        })
        .await
        .map_err(|error| DownloadError::new(ErrorKind::Storage, format!("备份任务异常：{error}")))?
    }

    pub fn stop(&self) {
        self.closing.store(true, Ordering::Release);
    }

    pub async fn shutdown(&self) -> Result<()> {
        self.stop();
        let _backup = self
            .backups
            .acquire()
            .await
            .map_err(|_| DownloadError::cancelled())?;
        let _permit = self
            .gate
            .acquire()
            .await
            .map_err(|_| DownloadError::cancelled())?;
        let connection = self.connection.clone();
        let closed = tokio::task::spawn_blocking(move || {
            if let Some(store) = connection.lock().ok().and_then(|mut slot| slot.take()) {
                store.close()?;
            }
            Ok::<_, DownloadError>(())
        })
        .await
        .map_err(|error| {
            DownloadError::new(ErrorKind::Storage, format!("关闭读取连接异常：{error}"))
        })?;
        closed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn logical_errors_keep_the_reader_and_backups_do_not_wait_for_it() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("tasks.sqlite3");
        Store::open(&path).unwrap().close().unwrap();
        let readers = Readers::new(&path);
        let result: Result<()> = readers
            .run(|_, _| Err(DownloadError::new(ErrorKind::NotFound, "未找到")))
            .await;
        assert!(result.is_err() && readers.connection.lock().unwrap().is_some());
        let _busy = readers.gate.acquire().await.unwrap();
        tokio::time::timeout(
            Duration::from_secs(3),
            readers.backup(|store, _| store.counts().map(|_| ())),
        )
        .await
        .unwrap()
        .unwrap();
    }

    #[tokio::test]
    async fn cancellation_keeps_permit_until_worker_closes_and_shutdown_drains_it() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("tasks.sqlite3");
        Store::open(&path).unwrap().close().unwrap();
        let readers = Readers::new(&path);
        let entered = Arc::new(AtomicBool::new(false));
        let release = Arc::new(AtomicBool::new(false));
        let worker = {
            let (readers, entered, release) = (readers.clone(), entered.clone(), release.clone());
            tokio::spawn(async move {
                readers
                    .run(move |store, _| {
                        entered.store(true, Ordering::Release);
                        while !release.load(Ordering::Acquire) {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        store.counts()
                    })
                    .await
            })
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            while !entered.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        worker.abort();
        assert_eq!(readers.gate.available_permits(), 0);
        let stopping = {
            let readers = readers.clone();
            tokio::spawn(async move { readers.shutdown().await })
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            while !readers.closing.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(!stopping.is_finished());
        assert!(readers.run(|store, _| store.counts()).await.is_err());
        release.store(true, Ordering::Release);
        tokio::time::timeout(Duration::from_secs(5), stopping)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(readers.gate.available_permits(), 1);
        std::fs::rename(path, root.path().join("closed.sqlite3")).unwrap();
    }
}
