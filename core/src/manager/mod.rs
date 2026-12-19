use crate::{
    engine::{Engine, ProgressMessage, Reporter},
    error::{DownloadError, ErrorKind, Result},
    files::Workspace,
    installer::InstalledApp,
    model::{
        now_ms, ApiStatus, CheckProgress, CreateOptions, DiagnosticContext, DiagnosticSource,
        DownloadedFile, EngineUpdate, Favorite, NoticeKind, RouteReport, Settings, Snapshot,
        StoredTask, Task, TaskDetails, TaskStatus, Verification, WatchEntry, WatchRule, WatchState,
    },
    source::{parse_release_url, ReleaseSource},
    store::Store,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

mod reads;
mod route_ux;
mod scheduler;
mod settings;
mod watch;
use crate::route_policy::RoutePolicy;
use route_ux::{ActiveRouteState, RouteRuntime, SuggestionResult};

const DEFAULT_DIAGNOSTIC_URL: &str = "https://github.com/lkuliuying/githubsp/releases/download/v0.2.2/GitHubSP-v0.2.2-windows-x64.exe";

#[derive(Clone)]
pub struct Manager {
    history_revision: Arc<AtomicU64>,
    connections: Arc<crate::engine::Connections>,
    sender: mpsc::Sender<Request>,
    token: CancellationToken,
    readers: Arc<reads::Readers>,
}

#[cfg(test)]
mod timing_tests {
    use super::*;

    #[test]
    fn execution_time_counts_each_segment_once_and_preserves_unknown() {
        let started = Instant::now();
        let first = ExecutionTime {
            base_ms: Some(0),
            started,
        };
        let stopped = first.value_at(started + Duration::from_millis(1530));
        assert_eq!(stopped, Some(1530));
        let resumed = ExecutionTime {
            base_ms: stopped,
            started: started + Duration::from_secs(60),
        };
        assert_eq!(
            resumed.value_at(started + Duration::from_millis(62300)),
            Some(3830)
        );
        assert_eq!(
            resumed.value_at(started + Duration::from_millis(62300)),
            Some(3830)
        );
        assert_eq!(
            ExecutionTime {
                base_ms: None,
                started
            }
            .value_at(started + Duration::from_secs(60)),
            None
        );
        assert_eq!(
            ExecutionTime {
                base_ms: Some(u64::MAX),
                started
            }
            .value_at(started + Duration::from_secs(1)),
            Some(u64::MAX)
        );
    }
}

#[cfg(test)]
mod diagnostic_tests {
    use super::*;

    pub(super) fn actor(path: &Path) -> Actor {
        let (_, receiver) = mpsc::channel(1);
        let (progress_tx, progress_rx) = mpsc::channel(64);
        let (finished_tx, finished_rx) = mpsc::unbounded_channel();
        Actor {
            store: Store::open(path).unwrap(),
            readers: reads::Readers::new(path),
            records: Vec::new(),
            total_tasks: 0,
            completed_tasks: 0,
            history_revision: Arc::default(),
            window_dirty: false,
            last_directory: None,
            engine: Engine::production().unwrap(),
            emit: Arc::new(|_| {}),
            receiver,
            actives: std::collections::BTreeMap::new(),
            progress_tx,
            progress_rx,
            finished_tx,
            finished_rx,
            github_token: None,
            closing: false,
            shutdown_waiters: Vec::new(),
            error: None,
            revision: 0,
            settings: Settings::default(),
            queue_revision: 0,
            diagnostics: Vec::new(),
            diagnostic_context: None,
            diagnostic_generation: 1,
            diagnostic: None,
            token: CancellationToken::new(),
            notices: Vec::new(),
            favorites: Vec::new(),
            watch_state: WatchState::default(),
            checking: CheckProgress::default(),
            api_status: ApiStatus::default(),
            route_ux: RouteRuntime::new(RoutePolicy::default()),
        }
    }

    fn attach(
        actor: &mut Actor,
        worker: tokio::task::JoinHandle<Result<Vec<RouteReport>>>,
    ) -> oneshot::Receiver<Result<Snapshot>> {
        let (reply, receive) = oneshot::channel();
        actor.diagnostic = Some(DiagnosticRun {
            generation: actor.diagnostic_generation,
            context: DiagnosticContext {
                source: DiagnosticSource::Input,
                filename: "DLSS5-Swapper-Setup-2.2.9.exe".into(),
            },
            worker,
            reply,
        });
        receive
    }

    #[tokio::test]
    async fn closing_request_channel_drops_buffered_progress_acks_before_joining_workers() {
        let root = tempfile::tempdir().unwrap();
        let mut actor = actor(&root.path().join("tasks.sqlite3"));
        let (ack, received) = oneshot::channel();
        assert!(actor
            .progress_tx
            .send((
                "测试任务".into(),
                ProgressMessage {
                    update: EngineUpdate::Status(TaskStatus::Downloading, None),
                    ack,
                },
            ))
            .await
            .is_ok());
        // 没有活跃下载时，select 不会先取走缓冲中的进度消息。
        let worker = tokio::spawn(async move {
            assert!(received.await.is_err());
            Ok(Vec::new())
        });
        let reply = attach(&mut actor, worker);
        tokio::time::timeout(Duration::from_secs(2), actor.run())
            .await
            .unwrap();
        assert_eq!(reply.await.unwrap().unwrap_err().kind, ErrorKind::Cancelled);
    }

    #[tokio::test]
    async fn panicked_or_aborted_worker_releases_busy_state_and_allows_another_round() {
        for panics in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let mut actor = actor(&root.path().join("worker.sqlite3"));
            let worker = tokio::spawn(async move {
                if panics {
                    panic!("测试线路检测工作任务异常");
                }
                std::future::pending::<Result<Vec<RouteReport>>>().await
            });
            if !panics {
                worker.abort();
            }
            let reply = attach(&mut actor, worker);
            assert!(actor.snapshot().diagnosing);
            let result = (&mut actor.diagnostic.as_mut().unwrap().worker).await;
            assert!(result.is_err());
            actor.finish_diagnostic(result);
            assert!(reply
                .await
                .unwrap()
                .unwrap_err()
                .message
                .contains("线路检测工作任务异常"));
            assert!(!actor.snapshot().diagnosing);
            assert!(actor.snapshot().error.is_none());
            let mut reports = actor.pending_diagnostics();
            reports[0].available = true;
            reports[0].checked_at = now_ms();
            let reply = attach(&mut actor, tokio::spawn(async move { Ok(reports) }));
            let result = (&mut actor.diagnostic.as_mut().unwrap().worker).await;
            actor.finish_diagnostic(result);
            let recovered = reply.await.unwrap().unwrap();
            assert!(!recovered.diagnosing);
            assert!(recovered.diagnostics[0].available);
            assert!(recovered.error.is_none());
        }
    }

    #[tokio::test]
    async fn expired_round_cannot_overwrite_newer_display_or_saved_reports() {
        let root = tempfile::tempdir().unwrap();
        let mut actor = actor(&root.path().join("generation.sqlite3"));
        let mut reports = actor.pending_diagnostics();
        reports[0].available = true;
        reports[0].checked_at = 123;
        actor
            .save_diagnostics(
                reports,
                DiagnosticContext {
                    source: DiagnosticSource::Download,
                    filename: "v2rayN-windows-64-desktop.zip".into(),
                },
            )
            .unwrap();
        let reply = attach(&mut actor, tokio::spawn(async { Ok(Vec::new()) }));
        actor.diagnostic_generation += 1;
        let result = (&mut actor.diagnostic.as_mut().unwrap().worker).await;
        actor.finish_diagnostic(result);
        assert!(reply.await.unwrap().unwrap_err().message.contains("已过期"));
        let snapshot = actor.snapshot();
        assert!(!snapshot.diagnosing);
        assert_eq!(snapshot.diagnostics[0].checked_at, 123);
        assert_eq!(
            snapshot.diagnostic_context.unwrap().filename,
            "v2rayN-windows-64-desktop.zip"
        );
        let saved: Vec<RouteReport> = actor.store.get_json("diagnostics").unwrap().unwrap();
        assert_eq!(saved[0].checked_at, 123);
    }
}

#[cfg(test)]
mod recovery_state_tests {
    use super::*;

    #[test]
    fn rejected_route_change_retains_waiting_budget_and_due_order_uses_queue_position() {
        let root = tempfile::tempdir().unwrap();
        let mut actor = super::diagnostic_tests::actor(&root.path().join("recovery.sqlite3"));
        for filename in ["first.bin", "second.bin"] {
            actor
                .create(
                    format!("https://github.com/test/repo/releases/download/v1/{filename}"),
                    root.path().into(),
                    CreateOptions::default(),
                )
                .unwrap();
        }
        let now = Instant::now();
        for index in 0..2 {
            actor.records[index].task.status = TaskStatus::WaitingNetwork;
            let mut clock = crate::route_policy::RecoveryClock::new(now, &actor.route_ux.policy, 0);
            clock.wait = Duration::ZERO;
            actor
                .route_ux
                .recoveries
                .insert(actor.records[index].task.id.clone(), clock);
        }
        actor.tick_routes().unwrap();
        assert_eq!(actor.next_recovery(), Some(0));
        let id = actor.records[0].task.id.clone();
        actor.records[0].checkpoint = Some(crate::model::Checkpoint {
            route_id: actor.engine.network.routes[0].id.clone(),
            total: Some(100),
            etag: None,
            expected_sha256: None,
            range_supported: true,
            publication: None,
            parts: vec![crate::model::Part {
                start: 0,
                end: Some(99),
                downloaded: 10,
                sha256: String::new(),
            }],
        });
        let route = actor.engine.network.routes[1].id.clone();
        assert!(actor.change_route(&id, Some(route), false).is_err());
        assert_eq!(actor.records[0].task.status, TaskStatus::WaitingNetwork);
        assert!(actor.route_ux.recoveries.contains_key(&id));
        assert_eq!(actor.next_recovery(), Some(0));
        actor.action(&id, Action::Pause).unwrap();
        assert_eq!(actor.next_recovery(), Some(1));
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Action {
    Pause,
    Resume,
    Cancel,
    Remove,
}

enum Operation {
    Snapshot,
    SaveInstalledApps(Vec<InstalledApp>),
    LiveTask(String, bool, oneshot::Sender<Option<Task>>),
    CreateWith(String, PathBuf, CreateOptions),
    Route(String, Option<String>, bool),
    ApplySuggestion(String, String),
    DismissSuggestion(String, String),
    Diagnose(ReleaseSource, DiagnosticSource),
    Settings(Settings),
    SetGithubToken(PathBuf, Option<String>),
    Reorder(Vec<String>, u64),
    Acknowledge,
    AddFavorite(String),
    RemoveFavorite(String),
    UpdateFavorite(crate::model::Favorite, bool),
    WatchUpdate(
        crate::model::Favorite,
        Box<WatchEntry>,
        bool,
        Option<Box<crate::catalog::Release>>,
    ),
    UpdateAction(u64, String),
    SkipRelease(String, u64, bool),
    AssetPreference(String, crate::selection::AssetPreference),
    ProjectLabels(String, String, Vec<String>),
    ImportWatchlist(String, PathBuf, String, String),
    AckWatch(Option<String>),
    WatchRule(String, WatchRule),
    CheckProgress(CheckProgress),
    ApiStatus(ApiStatus, u64),
    Action(String, Action),
    RemoveCompleted(u64),
    Shutdown,
}
struct Request {
    operation: Operation,
    reply: oneshot::Sender<Result<Snapshot>>,
}

impl Manager {
    pub fn start(
        path: &Path,
        engine: Engine,
        emit: Arc<dyn Fn(Snapshot) + Send + Sync>,
    ) -> Result<Self> {
        Self::start_with_policy(path, engine, emit, RoutePolicy::default())
    }

    pub(crate) fn start_with_policy(
        path: &Path,
        engine: Engine,
        emit: Arc<dyn Fn(Snapshot) + Send + Sync>,
        policy: RoutePolicy,
    ) -> Result<Self> {
        let store = Store::open(path)?;
        let records = store.recover()?;
        let (total_tasks, completed_tasks) = store.counts()?;
        let last_directory = store.last_directory()?;
        let settings = store.settings()?;
        if let Some(mut ledger) = store.get_json::<crate::update_center::Ledger>("update_ledger")? {
            ledger.validate()?;
            if ledger.prune() {
                store.set_json("update_ledger", &ledger)?;
            }
        } else {
            store.set_json("update_ledger", &crate::update_center::Ledger::default())?;
        }
        let favorites = store.favorites()?;
        let mut watch_state: WatchState = match store.get_json("watch_state") {
            Ok(value) => value.unwrap_or_default(),
            Err(error) => {
                crate::logging::warn(&format!("关注状态读取失败，使用空状态：{error}"));
                WatchState::default()
            }
        };
        // 从旧版升级时 latest 已存在但没有 watch_state：把既有版本视为已读，避免首次启动全量弹窗。
        let mut migrated = false;
        for favorite in &favorites {
            let Some(latest) = favorite.latest.as_ref() else {
                continue;
            };
            let entry = watch_state.entry_mut(&favorite.repository);
            if entry.acked_release_id.is_none() {
                entry.acked_release_id = Some(latest.id);
                entry.notified_release_id.get_or_insert(latest.id);
                migrated = true;
            }
        }
        if migrated {
            store.set_json("watch_state", &watch_state)?;
        }
        engine.limiter.set(settings.limit_kib);
        engine.connections.set(settings.connections);
        let current_routes = &engine.current_network().routes;
        let initial_token = engine.current_network().github_token.clone();
        let mut diagnostics: Vec<RouteReport> = store.get_json("diagnostics")?.unwrap_or_default();
        // 删除的镜像不再出现在线路列表里。
        diagnostics.retain(|report| current_routes.iter().any(|route| route.id == report.id));
        for route in current_routes {
            if !diagnostics.iter().any(|r| r.id == route.id) {
                diagnostics.push(RouteReport {
                    id: route.id.clone(),
                    name: route.name.clone(),
                    checked_at: 0,
                    bytes_per_second: 0.0,
                    available: false,
                    error: Some("尚未检测".into()),
                });
            }
        }
        let token = CancellationToken::new();
        let (sender, receiver) = mpsc::channel(32);
        let (progress_tx, progress_rx) = mpsc::channel(64);
        let (finished_tx, finished_rx) = mpsc::unbounded_channel();
        let readers = reads::Readers::new(path);
        let connections = engine.connections.clone();
        let history_revision = Arc::default();
        let actor = Actor {
            readers: readers.clone(),
            store,
            records,
            total_tasks,
            completed_tasks,
            history_revision: Arc::clone(&history_revision),
            window_dirty: false,
            last_directory,
            engine,
            emit,
            receiver,
            actives: std::collections::BTreeMap::new(),
            progress_tx,
            progress_rx,
            finished_tx,
            finished_rx,
            github_token: initial_token,
            closing: false,
            shutdown_waiters: Vec::new(),
            error: None,
            revision: 0,
            settings,
            queue_revision: 0,
            diagnostics,
            diagnostic_context: None,
            diagnostic_generation: 0,
            diagnostic: None,
            token: token.clone(),
            notices: Vec::new(),
            favorites,
            watch_state,
            checking: CheckProgress::default(),
            api_status: ApiStatus::default(),
            route_ux: RouteRuntime::new(policy),
        };
        tokio::spawn(actor.run());
        Ok(Self {
            connections,
            history_revision,
            sender,
            token,
            readers,
        })
    }

    async fn request(&self, operation: Operation) -> Result<Snapshot> {
        let (reply, receive) = oneshot::channel();
        self.sender
            .send(Request { operation, reply })
            .await
            .map_err(|_| DownloadError::new(ErrorKind::Storage, "任务管理器不可用"))?;
        receive
            .await
            .map_err(|_| DownloadError::new(ErrorKind::Storage, "任务管理器已停止响应"))?
    }

    pub async fn snapshot(&self) -> Result<Snapshot> {
        self.request(Operation::Snapshot).await
    }
    pub async fn installed_apps(&self) -> Result<Vec<InstalledApp>> {
        self.readers
            .run(|store, _| store.load_installed_apps())
            .await
    }
    pub async fn save_installed_apps(&self, apps: Vec<InstalledApp>) -> Result<()> {
        self.request(Operation::SaveInstalledApps(apps))
            .await
            .map(drop)
    }
    pub async fn today_stats(&self, since_ms: u64) -> Result<crate::store::TodayStats> {
        self.readers
            .run(move |store, _| store.today_stats(since_ms))
            .await
    }
    pub async fn set_github_token(
        &self,
        data_dir: PathBuf,
        token: Option<String>,
    ) -> Result<Snapshot> {
        self.request(Operation::SetGithubToken(data_dir, token))
            .await
    }
    pub async fn create(&self, url: String, directory: PathBuf) -> Result<Snapshot> {
        self.create_with(url, directory, CreateOptions::default())
            .await
    }
    pub async fn action(&self, id: String, action: Action) -> Result<Snapshot> {
        self.request(Operation::Action(id, action)).await
    }
    pub async fn shutdown(&self) -> Result<Snapshot> {
        self.token.cancel();
        self.readers.stop();
        // 先让写入方停止调度并保存进度，不能让慢读取推迟退出请求。
        self.request(Operation::Shutdown).await
    }
    async fn live_task(&self, key: &str, agent: bool) -> Result<Option<Task>> {
        let (tx, rx) = oneshot::channel();
        let (reply, _) = oneshot::channel();
        self.sender
            .send(Request {
                operation: Operation::LiveTask(key.into(), agent, tx),
                reply,
            })
            .await
            .map_err(|_| DownloadError::cancelled())?;
        rx.await.map_err(|_| DownloadError::cancelled())
    }
    pub async fn task(&self, id: String) -> Result<Task> {
        if let Some(task) = self.live_task(&id, false).await? {
            return Ok(task);
        }
        self.readers
            .run(move |store, _| {
                store
                    .task(&id)?
                    .map(|record| record.task)
                    .ok_or_else(|| DownloadError::new(ErrorKind::NotFound, "任务已不存在"))
            })
            .await
    }
    pub async fn agent_task(&self, key: String) -> Result<Task> {
        if let Some(task) = self.live_task(&key, true).await? {
            return Ok(task);
        }
        self.readers
            .run(move |store, _| {
                store
                    .agent_task(&key)?
                    .map(|record| record.task)
                    .ok_or_else(|| DownloadError::new(ErrorKind::NotFound, "未找到此幂等请求"))
            })
            .await
    }
    pub async fn history(
        &self,
        query: String,
        status: Option<TaskStatus>,
        page: u32,
    ) -> Result<crate::history::HistoryPage> {
        self.history_sized(query, status, page, crate::history::PAGE_SIZE)
            .await
    }
    pub async fn history_sized(
        &self,
        query: String,
        status: Option<TaskStatus>,
        page: u32,
        page_size: usize,
    ) -> Result<crate::history::HistoryPage> {
        self.history_with_options(query, status, page, page_size, Default::default())
            .await
    }
    pub async fn history_with_options(
        &self,
        query: String,
        status: Option<TaskStatus>,
        page: u32,
        page_size: usize,
        options: crate::history::HistoryOptions,
    ) -> Result<crate::history::HistoryPage> {
        crate::history::normalize_query(&query, page)?;
        Store::validate_page_size(status, page_size, options.by_completion)?;
        let revision = self.history_revision.load(Ordering::Acquire);
        self.readers
            .run(move |store, _| {
                store.query_history_with_options(&query, status, page, page_size, revision, options)
            })
            .await
    }
    pub async fn export_backup(&self, target: PathBuf) -> Result<()> {
        self.readers
            .backup(move |store, closing| {
                store.export_backup(&target, &|| {
                    closing.load(std::sync::atomic::Ordering::Acquire)
                })
            })
            .await
    }
    pub async fn remove_completed(&self, history_revision: u64) -> Result<Snapshot> {
        self.request(Operation::RemoveCompleted(history_revision))
            .await
    }
    pub async fn create_with(
        &self,
        url: String,
        directory: PathBuf,
        options: CreateOptions,
    ) -> Result<Snapshot> {
        parse_release_url(&url)?;
        let single = self.connections.get() == 1
            || options
                .size
                .is_some_and(|size| size < 2 * crate::engine::MIN_SEGMENT);
        let directory = crate::preflight::check_parts_async(directory, options.size, 0, single)
            .await?
            .directory;
        self.request(Operation::CreateWith(url, directory, options))
            .await
    }
    pub async fn settings(&self, settings: Settings) -> Result<Snapshot> {
        self.request(Operation::Settings(settings)).await
    }
    pub async fn reorder(&self, ids: Vec<String>, revision: u64) -> Result<Snapshot> {
        self.request(Operation::Reorder(ids, revision)).await
    }
    pub async fn acknowledge(&self) -> Result<Snapshot> {
        self.request(Operation::Acknowledge).await
    }
    pub async fn add_favorite(&self, repository: String) -> Result<Snapshot> {
        self.request(Operation::AddFavorite(repository)).await
    }
    pub async fn remove_favorite(&self, repository: String) -> Result<Snapshot> {
        self.request(Operation::RemoveFavorite(repository)).await
    }
    pub async fn update_favorite(
        &self,
        favorite: crate::model::Favorite,
        notify: bool,
    ) -> Result<Snapshot> {
        self.request(Operation::UpdateFavorite(favorite, notify))
            .await
    }
    /// 检查完成后原子写入收藏与关注状态。
    pub async fn update_watch(
        &self,
        favorite: Favorite,
        entry: WatchEntry,
        notify: bool,
    ) -> Result<Snapshot> {
        self.request(Operation::WatchUpdate(
            favorite,
            Box::new(entry),
            notify,
            None,
        ))
        .await
    }
    pub async fn update_watch_release(
        &self,
        favorite: Favorite,
        entry: WatchEntry,
        notify: bool,
        release: Option<crate::catalog::Release>,
    ) -> Result<Snapshot> {
        self.request(Operation::WatchUpdate(
            favorite,
            Box::new(entry),
            notify,
            release.map(Box::new),
        ))
        .await
    }
    pub async fn update_page(
        &self,
        cursor: Option<String>,
        limit: u32,
        repository: Option<String>,
        recent: bool,
    ) -> Result<crate::update_center::UpdatePage> {
        self.readers
            .run(move |store, _| {
                let ledger = store
                    .get_json::<crate::update_center::Ledger>("update_ledger")?
                    .unwrap_or_default();
                if recent {
                    ledger.recent(cursor.as_deref(), limit, repository.as_deref())
                } else {
                    ledger.page(cursor.as_deref(), limit, repository.as_deref())
                }
            })
            .await
    }
    pub async fn update_event(&self, id: u64) -> Result<crate::update_center::UpdateEvent> {
        self.readers
            .run(move |store, _| {
                Ok(store
                    .get_json::<crate::update_center::Ledger>("update_ledger")?
                    .unwrap_or_default()
                    .event(id)?
                    .clone())
            })
            .await
    }
    pub async fn update_action(&self, id: u64, action: String) -> Result<Snapshot> {
        self.request(Operation::UpdateAction(id, action)).await
    }
    pub async fn skip_release(
        &self,
        repository: String,
        release_id: u64,
        skip: bool,
    ) -> Result<Snapshot> {
        self.request(Operation::SkipRelease(repository, release_id, skip))
            .await
    }
    pub async fn asset_preference(
        &self,
        repository: String,
        preference: crate::selection::AssetPreference,
    ) -> Result<Snapshot> {
        self.request(Operation::AssetPreference(repository, preference))
            .await
    }
    pub async fn project_labels(
        &self,
        repository: String,
        group: String,
        tags: Vec<String>,
    ) -> Result<Snapshot> {
        self.request(Operation::ProjectLabels(repository, group, tags))
            .await
    }
    pub async fn software(
        &self,
        query: String,
        page: u32,
    ) -> Result<crate::software::SoftwarePage> {
        crate::history::normalize_query(&query, page)?;
        let revision = self.history_revision.load(Ordering::Acquire);
        self.readers
            .run(move |store, _| {
                let history = store.query_history_with_options(
                    &query,
                    Some(TaskStatus::Completed),
                    page,
                    crate::history::PAGE_SIZE,
                    revision,
                    crate::history::HistoryOptions {
                        skip_file_checks: true,
                        ..Default::default()
                    },
                )?;
                Ok(crate::software::page(history, &store.favorites()?))
            })
            .await
    }
    /// 按项目汇总本地已下载文件；文件状态只检查每个项目最近一次下载的文件。
    pub async fn software_projects(&self) -> Result<Vec<crate::software::LocalSoftware>> {
        self.readers
            .run(|store, _| {
                Ok(crate::software::projects(
                    store.completed_tasks(crate::software::PROJECT_SCAN_LIMIT)?,
                ))
            })
            .await
    }
    pub async fn watchlist_export(&self) -> Result<crate::watchlist::Manifest> {
        let snapshot = self.snapshot().await?;
        Ok(crate::watchlist::export(
            &snapshot.favorites,
            &snapshot.watch_state,
            snapshot.settings.watch_auto_download,
        ))
    }
    pub async fn watchlist_preview(
        &self,
        input: String,
        directory: PathBuf,
        policy: String,
    ) -> Result<crate::watchlist::Preview> {
        let manifest = crate::watchlist::parse(&input)?;
        let snapshot = self.snapshot().await?;
        crate::watchlist::preview(
            &manifest,
            &directory,
            &policy,
            &snapshot.favorites,
            &snapshot.watch_state,
            snapshot.settings.watch_auto_download,
        )
    }
    pub async fn import_watchlist(
        &self,
        input: String,
        directory: PathBuf,
        policy: String,
        fingerprint: String,
    ) -> Result<Snapshot> {
        self.request(Operation::ImportWatchlist(
            input,
            directory,
            policy,
            fingerprint,
        ))
        .await
    }
    pub async fn ack_watch(&self, repository: Option<String>) -> Result<Snapshot> {
        self.request(Operation::AckWatch(repository)).await
    }
    pub async fn watch_rule(&self, repository: String, rule: WatchRule) -> Result<Snapshot> {
        self.request(Operation::WatchRule(repository, rule)).await
    }
    pub async fn checking(&self, progress: CheckProgress) -> Result<Snapshot> {
        self.request(Operation::CheckProgress(progress)).await
    }
    pub async fn refresh_api_status(&self, catalog: &crate::catalog::Catalog) -> Result<Snapshot> {
        let (status, generation) = catalog.api_status_with_auth_generation().await;
        self.request(Operation::ApiStatus(status, generation)).await
    }
    pub async fn route(
        &self,
        id: String,
        route: Option<String>,
        restart: bool,
    ) -> Result<Snapshot> {
        self.request(Operation::Route(id, route, restart)).await
    }
    pub async fn apply_route_suggestion(
        &self,
        id: String,
        suggestion_id: String,
    ) -> Result<Snapshot> {
        self.request(Operation::ApplySuggestion(id, suggestion_id))
            .await
    }
    pub async fn dismiss_route_suggestion(
        &self,
        id: String,
        suggestion_id: String,
    ) -> Result<Snapshot> {
        self.request(Operation::DismissSuggestion(id, suggestion_id))
            .await
    }
    pub async fn diagnose(&self, url: &str) -> Result<Snapshot> {
        let input = url.trim();
        let (target, origin) = if input.is_empty() {
            (DEFAULT_DIAGNOSTIC_URL, DiagnosticSource::Default)
        } else {
            (input, DiagnosticSource::Input)
        };
        let source = parse_release_url(target).map_err(|_| {
            DownloadError::new(
                ErrorKind::InvalidInput,
                "请输入附件直链，或清空输入后使用默认测试文件",
            )
        })?;
        self.request(Operation::Diagnose(source, origin)).await
    }
}

type DiagnosticResult = std::result::Result<Result<Vec<RouteReport>>, tokio::task::JoinError>;

struct DiagnosticRun {
    generation: u64,
    context: DiagnosticContext,
    worker: tokio::task::JoinHandle<Result<Vec<RouteReport>>>,
    reply: oneshot::Sender<Result<Snapshot>>,
}

type FinishedOutcome = (
    String,
    std::result::Result<Result<DownloadedFile>, tokio::task::JoinError>,
);

struct Active {
    id: String,
    token: CancellationToken,
    stop: Option<Action>,
    resume_after_pause: bool,
    worker: tokio::task::JoinHandle<()>,
    elapsed: ExecutionTime,
    last_saved: Instant,
    diagnostic_generation: Option<u64>,
    ux: ActiveRouteState,
}

struct ExecutionTime {
    base_ms: Option<u64>,
    started: Instant,
}

impl ExecutionTime {
    fn value_at(&self, now: Instant) -> Option<u64> {
        self.base_ms.map(|base| {
            base.saturating_add(
                now.saturating_duration_since(self.started)
                    .as_millis()
                    .min(u64::MAX as u128) as u64,
            )
        })
    }
}

struct Actor {
    readers: Arc<reads::Readers>,
    store: Store,
    records: Vec<StoredTask>,
    total_tasks: usize,
    completed_tasks: usize,
    history_revision: Arc<AtomicU64>,
    window_dirty: bool,
    last_directory: Option<String>,
    engine: Engine,
    emit: Arc<dyn Fn(Snapshot) + Send + Sync>,
    receiver: mpsc::Receiver<Request>,
    actives: std::collections::BTreeMap<String, Active>,
    progress_tx: mpsc::Sender<(String, ProgressMessage)>,
    progress_rx: mpsc::Receiver<(String, ProgressMessage)>,
    finished_tx: mpsc::UnboundedSender<FinishedOutcome>,
    finished_rx: mpsc::UnboundedReceiver<FinishedOutcome>,
    github_token: Option<String>,
    closing: bool,
    shutdown_waiters: Vec<oneshot::Sender<Result<Snapshot>>>,
    error: Option<String>,
    revision: u64,
    settings: Settings,
    queue_revision: u64,
    diagnostics: Vec<RouteReport>,
    diagnostic_context: Option<DiagnosticContext>,
    diagnostic_generation: u64,
    diagnostic: Option<DiagnosticRun>,
    token: CancellationToken,
    notices: Vec<crate::model::Notice>,
    favorites: Vec<crate::model::Favorite>,
    watch_state: WatchState,
    checking: CheckProgress,
    api_status: ApiStatus,
    route_ux: RouteRuntime,
}

enum ActorEvent {
    Request(Option<Request>),
    Progress(Option<(String, ProgressMessage)>),
    Finished(Option<FinishedOutcome>),
    Diagnosed(DiagnosticResult),
    Suggested(SuggestionResult),
    Tick,
}

impl Actor {
    pub(super) fn has_slot(&self) -> bool {
        let limit = self
            .settings
            .max_concurrent_downloads
            .clamp(1, Settings::MAX_CONCURRENT_DOWNLOADS) as usize;
        self.actives.len() < limit
    }

    async fn run(mut self) {
        let mut timer = tokio::time::interval(self.route_ux.policy.tick);
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let event = {
                let suggestion = async {
                    match &mut self.route_ux.job {
                        Some(run) => (&mut run.worker).await,
                        None => std::future::pending().await,
                    }
                };
                let diagnostic = async {
                    match &mut self.diagnostic {
                        Some(run) => (&mut run.worker).await,
                        None => std::future::pending().await,
                    }
                };
                let has_active = !self.actives.is_empty();
                tokio::select! {
                    request = self.receiver.recv() => ActorEvent::Request(request),
                    update = self.progress_rx.recv(), if has_active => ActorEvent::Progress(update),
                    finished = self.finished_rx.recv(), if has_active => ActorEvent::Finished(finished),
                    result = diagnostic => ActorEvent::Diagnosed(result),
                    result = suggestion => ActorEvent::Suggested(result),
                    _ = timer.tick(), if has_active || !self.route_ux.recoveries.is_empty() => ActorEvent::Tick,
                }
            };
            self.account_recovery_time();
            match event {
                ActorEvent::Suggested(result) => self.finish_suggestion(result),
                ActorEvent::Diagnosed(result) => self.finish_diagnostic(result),
                ActorEvent::Tick => {
                    if self.error.is_none() {
                        if let Err(error) = self.tick() {
                            self.fail_storage(&error);
                        }
                    }
                }
                ActorEvent::Request(Some(request)) => self.handle(request),
                ActorEvent::Request(None) => {
                    self.token.cancel();
                    self.cancel_suggestion("任务管理器已关闭");
                    let actives: Vec<_> = std::mem::take(&mut self.actives).into_values().collect();
                    for active in &actives {
                        active.token.cancel();
                    }
                    self.progress_rx.close();
                    while self.progress_rx.recv().await.is_some() {}
                    for active in actives {
                        if let Err(error) = active.worker.await {
                            crate::logging::error(&format!("下载任务退出异常：{error}"));
                        }
                    }
                    if let Some(run) = self.diagnostic.take() {
                        if let Err(error) = run.worker.await {
                            crate::logging::error(&format!("线路检测退出异常：{error}"));
                        }
                        let _ = run.reply.send(Err(DownloadError::cancelled()));
                    }
                    break;
                }
                ActorEvent::Progress(Some((id, message))) => {
                    let result = self.progress(&id, message.update);
                    if let Err(error) = &result {
                        self.fail_storage(error);
                    }
                    let _ = message.ack.send(result);
                }
                ActorEvent::Progress(None) => {}
                ActorEvent::Finished(Some((id, result))) => {
                    let result = result.unwrap_or_else(|error| {
                        Err(DownloadError::new(
                            ErrorKind::Io,
                            format!("下载工作任务异常：{error}"),
                        ))
                    });
                    if let Err(error) = self.finish(&id, result) {
                        self.fail_storage(&error);
                    }
                }
                ActorEvent::Finished(None) => {}
            }
            if self.window_dirty {
                if let Err(error) = self.refresh_window() {
                    self.fail_storage(&error);
                }
            }
            if self.closing && self.actives.is_empty() && self.diagnostic.is_none() {
                if let Err(error) = self.readers.shutdown().await {
                    self.error.get_or_insert_with(|| error.to_string());
                }
                let snapshot = self.snapshot();
                let close_error = self.store.close().err().map(|error| error.to_string());
                for waiter in self.shutdown_waiters.drain(..) {
                    let result =
                        if let Some(error) = snapshot.error.as_ref().or(close_error.as_ref()) {
                            Err(DownloadError::new(ErrorKind::Storage, error))
                        } else {
                            Ok(snapshot.clone())
                        };
                    let _ = waiter.send(result);
                }
                return;
            }
            while !self.closing && self.error.is_none() && self.has_slot() {
                match self.start_next() {
                    Ok(true) => continue,
                    Ok(false) => break,
                    Err(error) => {
                        self.fail_storage(&error);
                        break;
                    }
                }
            }
        }
    }

    fn has_queued(&self) -> bool {
        self.records
            .iter()
            .any(|r| r.task.status == TaskStatus::Queued)
    }
    fn project_task(&self, record: &StoredTask, has_queued: bool) -> Task {
        let mut task = record.task.clone();
        if let Some(active) = self.actives.get(&task.id) {
            task.details.elapsed_ms = active.elapsed.value_at(Instant::now());
        }
        self.project_route_state(&mut task, has_queued);
        task
    }
    fn snapshot(&self) -> Snapshot {
        let has_queued = self.has_queued();
        let mut terminal: Vec<_> = self
            .records
            .iter()
            .filter(|r| r.task.status.terminal())
            .collect();
        terminal
            .sort_by(|a, b| (b.task.created_at, &b.task.id).cmp(&(a.task.created_at, &a.task.id)));
        let visible: std::collections::HashSet<_> = terminal
            .into_iter()
            .take(crate::history::RECENT_TASKS)
            .map(|r| r.task.id.as_str())
            .collect();
        Snapshot {
            tasks: self
                .records
                .iter()
                .filter(|record| {
                    !record.task.status.terminal() || visible.contains(record.task.id.as_str())
                })
                .map(|record| self.project_task(record, has_queued))
                .collect(),
            total_tasks: self.total_tasks,
            completed_tasks: self.completed_tasks,
            history_revision: self.history_revision.load(Ordering::Acquire),
            last_directory: self.last_directory.clone(),
            error: self.error.clone(),
            revision: self.revision,
            settings: self.settings.clone(),
            queue_revision: self.queue_revision,
            diagnostics: self.diagnostics.clone(),
            diagnostic_context: self.diagnostic_context.clone(),
            diagnosing: self.diagnostic.is_some(),
            notices: self.notices.clone(),
            favorites: self.favorites.clone(),
            watch_state: self.watch_state.clone(),
            checking: self.checking.clone(),
            api_status: self.api_status.clone(),
        }
    }

    fn publish(&mut self) {
        self.revision += 1;
        (self.emit)(self.snapshot());
    }

    fn persist(&mut self, index: usize, mut record: StoredTask) -> Result<()> {
        if let Some(active) = self.actives.get(&record.task.id) {
            record.task.details.elapsed_ms = active.elapsed.value_at(Instant::now());
        }
        if self.records[index].task.status != record.task.status {
            self.queue_revision += 1;
        }
        record.task.revision = self.records[index].task.revision + 1;
        if self.records[index].task.status == TaskStatus::Completed
            && record.task.status == TaskStatus::Completed
        {
            self.store.save_records(std::slice::from_ref(&record))?;
        } else {
            self.store.save(&record)?;
        }
        let old = &self.records[index].task;
        if crate::history::changed(old, &record.task) {
            self.history_revision.fetch_add(1, Ordering::Release);
        }
        if old.status != record.task.status {
            if old.status == TaskStatus::Completed {
                self.completed_tasks -= 1;
            }
            if record.task.status == TaskStatus::Completed {
                self.completed_tasks += 1;
            }
            self.window_dirty |= old.status.terminal() || record.task.status.terminal();
        }
        if let Some(active) = self.actives.get_mut(&record.task.id) {
            active.last_saved = Instant::now();
        }
        if self.records[index].task.status != record.task.status
            && matches!(
                record.task.status,
                TaskStatus::Completed | TaskStatus::Failed
            )
        {
            self.add_notice(
                if record.task.status == TaskStatus::Completed {
                    NoticeKind::DownloadCompleted
                } else {
                    NoticeKind::DownloadFailed
                },
                Some(record.task.id.clone()),
                format!(
                    "{}：{}",
                    if record.task.status == TaskStatus::Completed {
                        "下载完成"
                    } else {
                        "下载失败"
                    },
                    record.task.filename
                ),
            );
            if record.task.status == TaskStatus::Completed {
                if let Some(notice) = self.notices.last_mut() {
                    notice.completion = Some(crate::model::CompletionSummary {
                        filename: record.task.filename.clone(),
                        elapsed_ms: record.task.details.elapsed_ms,
                        elapsed_is_partial: record.task.details.elapsed_is_partial,
                    });
                }
            }
        }
        self.records[index] = record;
        self.publish();
        Ok(())
    }

    fn refresh_window(&mut self) -> Result<()> {
        let recent = self.store.recent_terminal()?;
        self.records.retain(|r| !r.task.status.terminal());
        self.records.extend(recent);
        self.records.sort_by(|a, b| {
            (a.task.details.queue_position, a.task.created_at, &a.task.id).cmp(&(
                b.task.details.queue_position,
                b.task.created_at,
                &b.task.id,
            ))
        });
        self.window_dirty = false;
        self.publish();
        Ok(())
    }

    fn clear_completed(&mut self, revision: u64) -> Result<()> {
        if revision != self.history_revision.load(Ordering::Acquire) {
            return Err(DownloadError::new(
                ErrorKind::InvalidInput,
                "历史记录已变化，请重新确认清理数量",
            ));
        }
        let removed = self.store.remove_completed()?;
        self.records
            .retain(|r| r.task.status != TaskStatus::Completed);
        self.total_tasks -= removed;
        self.completed_tasks = 0;
        self.history_revision.fetch_add(1, Ordering::Release);
        self.queue_revision += 1;
        self.refresh_window()
    }

    fn fail_storage(&mut self, error: &DownloadError) {
        if error.kind != ErrorKind::Storage {
            crate::logging::warn(&error.to_string());
            return;
        }
        self.error
            .get_or_insert_with(|| format!("任务状态无法可靠保存，已停止调度：{error}"));
        self.cancel_suggestion("任务状态无法可靠保存");
        for active in self.actives.values() {
            active.token.cancel();
        }
        self.publish();
    }

    fn tick(&mut self) -> Result<()> {
        self.tick_routes()?;
        let due_ids: Vec<String> = self
            .actives
            .values()
            .filter(|active| active.last_saved.elapsed() >= Duration::from_secs(5))
            .map(|active| active.id.clone())
            .collect();
        if !due_ids.is_empty() {
            for id in due_ids {
                if let Ok(index) = self.index(&id) {
                    self.persist(index, self.records[index].clone())?;
                }
            }
            return Ok(());
        }
        if !self.actives.is_empty() || !self.route_ux.recoveries.is_empty() {
            self.publish();
        }
        Ok(())
    }

    fn handle(&mut self, request: Request) {
        if let Operation::LiveTask(key, agent, reply) = request.operation {
            let task = self.records.iter().find(|r| {
                if agent {
                    r.task.details.agent_request_key.as_deref() == Some(key.as_str())
                } else {
                    r.task.id == key
                }
            });
            let _ = reply.send(task.map(|r| self.project_task(r, self.has_queued())));
            return;
        }
        if matches!(request.operation, Operation::Snapshot) {
            let _ = request.reply.send(Ok(self.snapshot()));
            return;
        }
        if matches!(request.operation, Operation::Shutdown) {
            self.begin_shutdown();
            self.shutdown_waiters.push(request.reply);
            return;
        }
        if self.closing || self.error.is_some() {
            let _ = request.reply.send(Err(DownloadError::new(
                ErrorKind::Storage,
                self.error.as_deref().unwrap_or("应用正在保存进度并退出"),
            )));
            return;
        }
        let result = match request.operation {
            Operation::SaveInstalledApps(apps) => self.store.save_installed_apps(&apps),
            Operation::CreateWith(url, directory, options) => self.create(url, directory, options),
            Operation::Route(id, route, restart) => self.change_route(&id, route, restart),
            Operation::ApplySuggestion(id, suggestion_id) => {
                self.confirm_suggestion(&id, &suggestion_id, request.reply);
                return;
            }
            Operation::DismissSuggestion(id, suggestion_id) => {
                self.dismiss_suggestion(&id, &suggestion_id)
            }
            Operation::Diagnose(source, origin) => {
                if self.diagnostic.is_some() {
                    Err(DownloadError::new(
                        ErrorKind::InvalidInput,
                        "线路检测正在进行，请等待本轮检测结束",
                    ))
                } else {
                    self.cancel_suggestion("手动线路检测优先，请稍后重新确认换线建议");
                    self.start_diagnostic(source, origin, request.reply);
                    return;
                }
            }
            Operation::Settings(settings) => self.update_settings(settings),
            Operation::SetGithubToken(data_dir, token) => self.set_github_token(token, |token| {
                crate::credentials::set_token(&data_dir, token).map(|_| ())
            }),
            Operation::Reorder(ids, revision) => self.reorder(ids, revision),
            Operation::Acknowledge => {
                self.notices.clear();
                self.publish();
                Ok(())
            }
            Operation::AddFavorite(repository) => self.add_favorite(repository),
            Operation::RemoveFavorite(repository) => {
                let mut state = self.watch_state.clone();
                state.repositories.remove(&repository.to_ascii_lowercase());
                self.store
                    .save_center(None, Some(&repository), &state, None)
                    .map(|()| {
                        self.favorites
                            .retain(|f| !f.repository.eq_ignore_ascii_case(&repository));
                        self.watch_state = state;
                        self.publish();
                    })
            }
            Operation::UpdateFavorite(favorite, notify) => self.update_favorite(favorite, notify),
            Operation::WatchUpdate(favorite, entry, notify, release) => {
                self.update_watch(favorite, *entry, notify, release.as_deref())
            }
            Operation::SkipRelease(repository, release_id, skip) => {
                self.skip_release(&repository, release_id, skip)
            }
            Operation::AssetPreference(repository, preference) => {
                let mut rule = self
                    .watch_state
                    .entry(&repository)
                    .map(|entry| entry.rule.clone())
                    .unwrap_or_default();
                rule.preference = Some(preference);
                self.set_watch_rule(&repository, rule)
            }
            Operation::UpdateAction(id, action) => self.update_disposition(id, &action),
            Operation::ProjectLabels(repository, group, tags) => {
                self.project_labels(&repository, group, tags)
            }
            Operation::ImportWatchlist(input, directory, policy, fingerprint) => {
                self.import_watchlist(&input, &directory, &policy, &fingerprint)
            }
            Operation::AckWatch(repository) => self.ack_watch(repository),
            Operation::WatchRule(repository, mut rule) => {
                // 旧版 Agent 和项目设置通过 autoDownload 显式指定开关。
                rule.auto_download_override = Some(rule.auto_download);
                self.set_watch_rule(&repository, rule)
            }
            Operation::CheckProgress(progress) => {
                self.checking = progress;
                self.publish();
                Ok(())
            }
            Operation::ApiStatus(status, generation) => {
                if self
                    .engine
                    .live_network
                    .as_ref()
                    .is_none_or(|network| network.current_with_auth_generation().1 == generation)
                {
                    self.api_status = status;
                    self.publish();
                }
                Ok(())
            }
            Operation::Action(id, action) => self.action(&id, action),
            Operation::RemoveCompleted(revision) => self.clear_completed(revision),
            _ => Ok(()),
        };
        let _ = request.reply.send(result.map(|()| self.snapshot()));
    }

    fn create(&mut self, url: String, directory: PathBuf, options: CreateOptions) -> Result<()> {
        let source = parse_release_url(&url)?;
        self.validate_route(options.preferred_route.as_deref())?;
        let fingerprint = serde_json::to_string(&(
            source.url.as_str(),
            &directory,
            options.asset_id,
            options.size,
            &options.official_sha256,
            &options.preferred_route,
        ))?;
        if let Some(key) = &options.request_key {
            if key.is_empty()
                || key.len() > 128
                || !key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-.:".contains(c))
            {
                return Err(DownloadError::new(
                    ErrorKind::InvalidInput,
                    "请求键需为 1–128 位字母、数字或 _-.:",
                ));
            }
            if let Some(old) = self.store.agent_task(key)? {
                if old.task.details.agent_request_fingerprint.as_deref() == Some(&fingerprint) {
                    return Ok(());
                }
                return Err(DownloadError::new(
                    ErrorKind::InvalidInput,
                    "相同请求键已用于不同下载参数",
                ));
            }
        }
        if self.records.iter().any(|record| {
            parse_release_url(&record.task.url).is_ok_and(|old| old.url == source.url)
                && record.task.directory == directory
                && !matches!(
                    record.task.status,
                    TaskStatus::Completed | TaskStatus::Cancelled
                )
        }) {
            return Err(DownloadError::new(
                ErrorKind::InvalidInput,
                "此目录中已有相同下载任务，请继续或重试原任务",
            ));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let workspace = Workspace::new(&directory, &id)?;
        let record = StoredTask {
            task: Task {
                details: TaskDetails {
                    agent_request_key: options.request_key,
                    agent_request_fingerprint: Some(fingerprint),
                    repository: Some(format!("{}/{}", source.owner, source.repo)),
                    tag: Some(source.tag.clone()),
                    asset_id: options.asset_id,
                    official_sha256: options.official_sha256,
                    preferred_route: options.preferred_route,
                    elapsed_ms: Some(0),
                    queue_position: self.store.next_position()?,
                    ..TaskDetails::default()
                },
                id,
                url: source.url.to_string(),
                filename: source.filename,
                directory,
                status: TaskStatus::Queued,
                downloaded: 0,
                total: options.size,
                speed: 0.0,
                eta: None,
                route: None,
                verification: Verification::Pending,
                error: None,
                final_path: None,
                created_at: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64,
                revision: 1,
            },
            checkpoint: None,
        };
        if let Err(error) = self.store.insert(&record) {
            if let Err(cleanup) = workspace.cleanup() {
                return Err(DownloadError::new(
                    ErrorKind::Storage,
                    format!("{error}；临时目录清理失败：{cleanup}"),
                ));
            }
            return Err(error);
        }
        self.last_directory = Some(record.task.directory.to_string_lossy().into_owned());
        self.records.push(record);
        self.total_tasks += 1;
        self.history_revision.fetch_add(1, Ordering::Release);
        self.queue_revision += 1;
        self.publish();
        Ok(())
    }
}
