use githubsp_lib::{
    catalog::Catalog, engine::Engine, library::Library, manager::Manager, model::Snapshot,
};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tokio::sync::{watch, RwLock};

pub struct Service {
    pub network: githubsp_lib::network::SharedNetwork,
    pub store_catalog: githubsp_lib::store_catalog::StoreCatalog,
    pub hardware: githubsp_lib::installer::HostHardware,
    pub install_jobs: Arc<crate::install_jobs::InstallJobs>,
    pub default_install_root: PathBuf,
    install_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    pub avatars: githubsp_lib::avatar::Avatars,
    pub directory: PathBuf,
    pub locations: Option<githubsp_lib::relocation::Locations>,
    pub manager: Manager,
    pub catalog: Catalog,
    pub library: Library,
    pub state: watch::Receiver<Option<Arc<Snapshot>>>,
    pub gate: RwLock<()>,
    pub migration_lock: Mutex<Option<crate::platform::DirectoryLock>>,
    pub closing: AtomicBool,
    pub shutdown_failed: AtomicBool,
    pub shutdown_done: AtomicBool,
    pub agent_error: std::sync::OnceLock<String>,
    pub exit_ready: AtomicBool,
    agent_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    pub agent_stop: watch::Sender<bool>,
}

impl Service {
    pub async fn start(
        directory: PathBuf,
        locations: Option<githubsp_lib::relocation::Locations>,
    ) -> Result<Arc<Self>, String> {
        let store = githubsp_lib::store::Store::open(&directory.join("tasks.sqlite3"))
            .map_err(|e| e.to_string())?;
        let settings = store.settings().map_err(|e| e.to_string())?;
        store.close().map_err(|e| e.to_string())?;
        crate::log::init(&directory, settings.log_enabled);
        let token = githubsp_lib::credentials::get_token(&directory).unwrap_or_else(|error| {
            crate::log::write("warn", &format!("读取 GitHub Token 失败：{error}"));
            None
        });
        let network =
            githubsp_lib::network::Network::production_with_token(&settings.network, token)
                .map_err(|e| e.to_string())?;
        let shared_network = githubsp_lib::network::SharedNetwork::new(network);
        let engine = Engine::production_shared(shared_network.clone());
        let catalog = Catalog::new_shared(shared_network.clone());
        let default_install_root = if locations.is_none() {
            directory.join("Apps")
        } else {
            crate::system_actions::default_install_root()?
        };
        let (send, state) = watch::channel(None::<Arc<Snapshot>>);
        let publish = Arc::new(move |snapshot: Snapshot| {
            send.send_if_modified(|old| {
                if old
                    .as_ref()
                    .is_some_and(|old| old.revision >= snapshot.revision)
                {
                    return false;
                }
                *old = Some(Arc::new(snapshot));
                true
            });
        });
        let manager = Manager::start(&directory.join("tasks.sqlite3"), engine, publish.clone())
            .map_err(|e| e.to_string())?;
        publish(manager.snapshot().await.map_err(|e| e.to_string())?);
        let library = Library::new(catalog.clone(), manager.clone());
        let (agent_stop, _) = watch::channel(false);
        let service = Arc::new(Self {
            network: shared_network,
            store_catalog: githubsp_lib::store_catalog::StoreCatalog::new(&directory),
            hardware: crate::hardware::detect_host_hardware(),
            install_jobs: Arc::default(),
            default_install_root,
            install_task: Mutex::new(None),
            avatars: githubsp_lib::avatar::Avatars::new(&directory),
            directory,
            locations,
            manager,
            catalog,
            library,
            state,
            gate: RwLock::new(()),
            migration_lock: Mutex::new(None),
            closing: AtomicBool::new(false),
            shutdown_failed: AtomicBool::new(false),
            shutdown_done: AtomicBool::new(false),
            agent_error: std::sync::OnceLock::new(),
            exit_ready: AtomicBool::new(false),
            agent_task: Mutex::new(None),
            agent_stop,
        });
        *service
            .install_task
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(crate::install_jobs::listen(&service));
        if settings.agent.enabled {
            match crate::agent::start(service.clone()) {
                Ok(task) => {
                    *service.agent_task.lock().unwrap_or_else(|e| e.into_inner()) = Some(task)
                }
                Err(error) => {
                    let message = format!("本机 Agent 接口启动失败，其他功能仍可使用：{error}");
                    crate::log::write("error", &message);
                    let _ = service.agent_error.set(message);
                }
            }
        }
        Ok(service)
    }

    pub async fn shutdown(&self) -> Result<(), String> {
        self.closing.store(true, Ordering::Release);
        self.agent_stop.send_replace(true);
        self.catalog.stop();
        self.library.stop();
        let installs = self
            .install_task
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(task) = installs {
            if let Err(error) = task.await {
                crate::log::write("warn", &format!("安装监听退出异常：{error}"));
            }
        }
        let task = self
            .agent_task
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(task) = task {
            if let Err(error) = task.await {
                crate::log::write("warn", &format!("Agent 接口退出异常：{error}"));
            }
        }
        let result = self
            .manager
            .shutdown()
            .await
            .map(|_| ())
            .map_err(|e| e.to_string());
        self.shutdown_failed
            .store(result.is_err(), Ordering::Release);
        self.shutdown_done.store(true, Ordering::Release);
        result
    }

    pub fn restart(&self) -> Result<(), String> {
        if !self.shutdown_done.load(Ordering::Acquire) || self.exit_ready.load(Ordering::Acquire) {
            return Err("请先等待服务停止并保存进度".into());
        }
        let directory = self.locations.is_none().then_some(self.directory.as_path());
        crate::platform::restart(directory)
            .inspect_err(|_| self.shutdown_failed.store(true, Ordering::Release))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn host_records_failed_shutdown_for_subsequent_exit() {
        let root = tempfile::tempdir().unwrap();
        let service = Service::start(root.path().into(), None).await.unwrap();
        service.manager.shutdown().await.unwrap();
        assert!(service.shutdown().await.is_err());
        assert!(service.shutdown_done.load(Ordering::Acquire));
        assert!(service.shutdown_failed.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn host_shutdown_flushes_settings_and_reopens_the_same_database() {
        let temporary = tempfile::tempdir().unwrap();
        let directory = temporary.path().to_owned();
        let service = Service::start(directory.clone(), None).await.unwrap();
        assert!(service.restart().is_err());
        let mut settings = service.manager.snapshot().await.unwrap().settings;
        settings.limit_kib = 731;
        settings.reduce_motion = true;
        service.manager.settings(settings).await.unwrap();
        service.shutdown().await.unwrap();
        assert!(service.closing.load(Ordering::Acquire));
        assert!(service.shutdown_done.load(Ordering::Acquire));
        assert!(!service.shutdown_failed.load(Ordering::Acquire));
        drop(service);
        let reopened = Service::start(directory, None).await.unwrap();
        let snapshot = reopened.manager.snapshot().await.unwrap();
        assert_eq!(snapshot.settings.limit_kib, 731);
        assert!(snapshot.settings.reduce_motion);
        assert!(snapshot.tasks.is_empty());
        reopened.shutdown().await.unwrap();
    }
}
