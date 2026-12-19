use crate::{
    error::{DownloadError, ErrorKind, Result},
    files::Workspace,
    model::{
        Checkpoint, DownloadedFile, EngineUpdate, Part, RetryInfo, RouteFailure, StoredTask,
        TaskStatus,
    },
    network::{self, Network, Probe},
    source::parse_release_url,
};
use futures_util::future::join_all;
use reqwest::{header, StatusCode};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    sync::{mpsc, oneshot, Mutex},
};
use tokio_util::sync::CancellationToken;

pub struct ProgressMessage {
    pub update: EngineUpdate,
    pub ack: oneshot::Sender<Result<()>>,
}

#[derive(Clone, Default)]
pub struct Reporter {
    sender: Option<mpsc::Sender<ProgressMessage>>,
}

impl Reporter {
    pub fn channel() -> (Self, mpsc::Receiver<ProgressMessage>) {
        let (sender, receiver) = mpsc::channel(16);
        (
            Self {
                sender: Some(sender),
            },
            receiver,
        )
    }

    pub async fn emit(&self, update: EngineUpdate) -> Result<()> {
        Self::wait_for_ack(self.enqueue(update).await?).await
    }

    async fn enqueue(&self, update: EngineUpdate) -> Result<Option<oneshot::Receiver<Result<()>>>> {
        if let Some(sender) = &self.sender {
            let (ack, received) = oneshot::channel();
            sender
                .send(ProgressMessage { update, ack })
                .await
                .map_err(|_| DownloadError::new(ErrorKind::Storage, "任务管理器已关闭"))?;
            Ok(Some(received))
        } else {
            Ok(None)
        }
    }

    async fn wait_for_ack(received: Option<oneshot::Receiver<Result<()>>>) -> Result<()> {
        if let Some(received) = received {
            received
                .await
                .map_err(|_| DownloadError::new(ErrorKind::Storage, "恢复信息未能确认保存"))??;
        }
        Ok(())
    }

    async fn update_checkpoint(
        &self,
        checkpoint: &Mutex<Checkpoint>,
        update: impl FnOnce(&mut Checkpoint),
    ) -> Result<()> {
        let received = {
            let mut checkpoint = checkpoint.lock().await;
            update(&mut checkpoint);
            self.enqueue(EngineUpdate::Checkpoint(checkpoint.clone()))
                .await?
        };
        // 快照按修改顺序入队，等待数据库确认时允许其他分片继续提交。
        Self::wait_for_ack(received).await
    }
}

#[derive(Clone)]
pub struct Engine {
    pub(crate) network: Network,
    pub(crate) live_network: Option<network::SharedNetwork>,
    pub(crate) limiter: Arc<crate::limiter::RateLimiter>,
    pub(crate) connections: Arc<Connections>,
}

/// 默认同时连接数。
pub const DEFAULT_CONNECTIONS: u8 = 4;
/// 每个分段至少 1 MiB；文件达到 2 MiB 才分段。
pub(crate) const MIN_SEGMENT: u64 = 1024 * 1024;

/// 新任务使用的同时连接数，设置保存后立即对之后开始的下载生效。
pub struct Connections(std::sync::atomic::AtomicUsize);
impl Default for Connections {
    fn default() -> Self {
        Self(std::sync::atomic::AtomicUsize::new(
            DEFAULT_CONNECTIONS as usize,
        ))
    }
}
impl Connections {
    pub fn set(&self, count: u8) {
        self.0.store(
            (count as usize).clamp(1, crate::files::MAX_PARTS),
            std::sync::atomic::Ordering::Relaxed,
        );
    }
    pub fn get(&self) -> usize {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// 按文件大小和连接数切分字节范围；不支持分段或大小未知时只用一个连接。
pub(crate) fn plan_parts(
    total: Option<u64>,
    range_supported: bool,
    connections: usize,
) -> Vec<(u64, Option<u64>)> {
    match total {
        Some(total) if range_supported && total >= 2 * MIN_SEGMENT => {
            let count = (connections.clamp(1, crate::files::MAX_PARTS) as u64)
                .min(total / MIN_SEGMENT)
                .max(1);
            let size = total.div_ceil(count);
            (0..count)
                .map(|index| {
                    let start = index * size;
                    (start, Some((index + 1).saturating_mul(size).min(total) - 1))
                })
                .collect()
        }
        _ => vec![(0, total.and_then(|total| total.checked_sub(1)))],
    }
}

#[derive(Default)]
pub(crate) struct RunOptions {
    pub first_route: Option<String>,
    pub cooldowns: HashMap<String, Instant>,
}

async fn report_cooldown(
    route: &network::Route,
    error: &DownloadError,
    reporter: &Reporter,
) -> Result<()> {
    if let Some(wait) = error.retry_after {
        let deadline = Instant::now() + wait.min(network::MAX_COOLDOWN);
        reporter
            .emit(EngineUpdate::Cooldown(route.id.clone(), deadline))
            .await?;
    }
    Ok(())
}

fn route_failure(route: &network::Route, error: &DownloadError) -> RouteFailure {
    RouteFailure {
        route_id: route.id.clone(),
        route_name: route.name.clone(),
        message: error.message.clone(),
        temporary: error.retryable(),
    }
}

impl Engine {
    pub fn network(&self) -> &Network {
        &self.network
    }

    pub fn current_network(&self) -> Arc<Network> {
        self.live_network
            .as_ref()
            .map(network::SharedNetwork::current)
            .unwrap_or_else(|| Arc::new(self.network.clone()))
    }

    pub fn replace_network(&self, network: Network) {
        if let Some(shared) = &self.live_network {
            shared.replace(network);
        }
    }

    pub fn production() -> Result<Self> {
        Self::production_with(&Default::default())
    }

    pub fn production_with(settings: &crate::network_settings::NetworkSettings) -> Result<Self> {
        let network = Network::production_with(settings)?;
        Ok(Self {
            live_network: Some(network::SharedNetwork::new(network.clone())),
            network,
            limiter: Arc::new(crate::limiter::RateLimiter::default()),
            connections: Arc::default(),
        })
    }

    pub fn production_shared(shared: network::SharedNetwork) -> Self {
        let network = (*shared.current()).clone();
        Self {
            network,
            live_network: Some(shared),
            limiter: Arc::new(crate::limiter::RateLimiter::default()),
            connections: Arc::default(),
        }
    }

    pub async fn run(
        &self,
        record: StoredTask,
        token: CancellationToken,
        reporter: Reporter,
    ) -> Result<DownloadedFile> {
        self.run_with(record, token, reporter, RunOptions::default())
            .await
    }

    pub(crate) async fn run_with(
        &self,
        record: StoredTask,
        token: CancellationToken,
        reporter: Reporter,
        options: RunOptions,
    ) -> Result<DownloadedFile> {
        let source = parse_release_url(&record.task.url)?;
        let workspace = Workspace::new(&record.task.directory, &record.task.id)?;
        if let Some(publication) = record
            .checkpoint
            .as_ref()
            .and_then(|checkpoint| checkpoint.publication.clone())
        {
            let work = workspace.clone();
            let cancel = token.clone();
            reporter
                .emit(EngineUpdate::Status(
                    TaskStatus::Verifying,
                    record.task.route.clone(),
                ))
                .await?;
            if let Some(file) =
                tokio::task::spawn_blocking(move || work.recover_published(&publication, &cancel))
                    .await
                    .map_err(join_error)??
            {
                return Ok(file);
            }
        }
        reporter
            .emit(EngineUpdate::Status(TaskStatus::Probing, None))
            .await?;
        crate::preflight::check_async(record.task.directory.clone(), None, 0).await?;
        let active_network = self.current_network();
        if record
            .task
            .details
            .preferred_route
            .as_ref()
            .is_some_and(|id| !active_network.routes.iter().any(|r| &r.id == id))
        {
            return Err(DownloadError::new(
                ErrorKind::InvalidInput,
                "指定的下载线路已移除，请重新选择线路",
            ));
        }
        let metadata = active_network.metadata(&source, &token).await.or_else(|| {
            record.task.total.map(|size| network::Metadata {
                asset_id: record.task.details.asset_id,
                size,
                sha256: record.task.details.official_sha256.clone(),
            })
        });
        if let Some(metadata) = &metadata {
            reporter
                .emit(EngineUpdate::Metadata(metadata.clone()))
                .await?;
        }
        if token.is_cancelled() {
            return Err(DownloadError::cancelled());
        }
        let routes: Vec<_> = active_network
            .routes
            .iter()
            .filter(|r| {
                record
                    .task
                    .details
                    .preferred_route
                    .as_ref()
                    .is_none_or(|id| *id == r.id)
            })
            .cloned()
            .collect();
        let probes = join_all(routes.iter().map(|route| {
            let active_network = &active_network;
            let cooldowns = &options.cooldowns;
            let source = &source;
            let metadata = metadata.as_ref();
            let token = &token;
            async move {
                if let Some(deadline) = cooldowns
                    .get(&route.id)
                    .filter(|deadline| **deadline > Instant::now())
                {
                    let mut error =
                        DownloadError::new(ErrorKind::Network, "服务端要求稍后重试，线路正在冷却");
                    error.retry_after = Some(deadline.saturating_duration_since(Instant::now()));
                    return Err(error);
                }
                active_network
                    .probe(route.clone(), source, metadata, token)
                    .await
            }
        }))
        .await;
        if token.is_cancelled() {
            return Err(DownloadError::cancelled());
        }
        let mut errors = Vec::new();
        let mut failures = Vec::new();
        let mut last_kind = ErrorKind::Network;
        let mut candidates = Vec::new();
        let reports = routes
            .iter()
            .zip(&probes)
            .map(|(r, p)| network::report(r, p))
            .collect();
        reporter.emit(EngineUpdate::Diagnostics(reports)).await?;
        for (route, result) in routes.iter().zip(probes) {
            match result {
                Ok(probe) => candidates.push(probe),
                Err(error) => {
                    report_cooldown(route, &error, &reporter).await?;
                    failures.push(route_failure(route, &error));
                    last_kind = error.kind;
                    errors.push(format!("{}：{}", route.name, error.message));
                }
            }
        }
        candidates.sort_by(|left, right| right.throughput().total_cmp(&left.throughput()));
        let expected = metadata.as_ref().and_then(|value| value.sha256.clone());
        let mut previous = record.checkpoint;
        let mut last_route = previous
            .as_ref()
            .map(|checkpoint| checkpoint.route_id.clone());
        let mut forced_first = false;
        if let Some(index) = options
            .first_route
            .as_ref()
            .and_then(|id| candidates.iter().position(|probe| &probe.route.id == id))
        {
            let candidate = candidates.remove(index);
            candidates.insert(0, candidate);
            forced_first = true;
        }
        while !candidates.is_empty() {
            if token.is_cancelled() {
                return Err(DownloadError::cancelled());
            }
            // 用户显式切换首选线路时优先尝试该线路；否则优先挑选能复用现有分片的候选，避免提前清空磁盘进度。
            let pick_index = if std::mem::take(&mut forced_first) {
                0
            } else {
                previous
                    .as_ref()
                    .filter(|c| c.downloaded() > 0)
                    .and_then(|checkpoint| {
                        candidates
                            .iter()
                            .position(|probe| can_resume(checkpoint, probe, expected.as_deref()))
                    })
                    .unwrap_or(0)
            };
            let probe = candidates.remove(pick_index);
            let (mut checkpoint, mut initial_hashers) = match previous.as_ref() {
                Some(checkpoint)
                    if checkpoint.downloaded() > 0
                        && can_resume(checkpoint, &probe, expected.as_deref()) =>
                {
                    let checked = checkpoint.clone();
                    let work = workspace.clone();
                    let cancel = token.clone();
                    if let Some(hashers) = tokio::task::spawn_blocking(move || {
                        work.verify_parts_with_hashers(&checked, &cancel)
                    })
                    .await
                    .map_err(join_error)??
                    {
                        // 允许跨线路续传时，将检查点绑定到当前新线路并更新 ETag。
                        let mut checkpoint = checkpoint.clone();
                        checkpoint.route_id = probe.route.id.clone();
                        checkpoint.etag = probe.etag.clone();
                        (checkpoint, Some(hashers.into_iter().map(Some).collect()))
                    } else {
                        (
                            fresh_checkpoint(&probe, expected.clone(), self.connections.get()),
                            None,
                        )
                    }
                }
                _ => (
                    fresh_checkpoint(&probe, expected.clone(), self.connections.get()),
                    None,
                ),
            };
            if let Some(expected) = &expected {
                checkpoint.expected_sha256 = Some(expected.clone());
            }
            if checkpoint.downloaded() == 0 {
                previous = None;
                workspace.clear_parts()?;
            }
            crate::preflight::check_parts_async(
                record.task.directory.clone(),
                probe.total,
                checkpoint.downloaded(),
                checkpoint.parts.len() == 1,
            )
            .await?;
            reporter
                .emit(EngineUpdate::Checkpoint(checkpoint.clone()))
                .await?;
            let shared = Arc::new(Mutex::new(checkpoint));
            let switching = last_route.as_ref().is_some_and(|id| *id != probe.route.id);
            reporter
                .emit(EngineUpdate::SelectedRoute(
                    probe.route.id.clone(),
                    probe.throughput(),
                    switching,
                ))
                .await?;
            last_route = Some(probe.route.id.clone());
            for attempt in 0..3 {
                reporter
                    .emit(EngineUpdate::Status(
                        TaskStatus::Downloading,
                        Some(probe.route.name.clone()),
                    ))
                    .await?;
                let context = Transfer {
                    network: active_network.clone(),
                    url: probe.route.url(&source),
                    filename: source.filename.clone(),
                    workspace: workspace.clone(),
                    checkpoint: shared.clone(),
                    initial_hashers: Arc::new(Mutex::new(initial_hashers.take())),
                    reporter: reporter.clone(),
                    limiter: self.limiter.clone(),
                };
                let outcome = context.download(token.clone()).await;
                let outcome = match outcome {
                    Ok(()) => {
                        reporter
                            .emit(EngineUpdate::Status(
                                TaskStatus::Verifying,
                                Some(probe.route.name.clone()),
                            ))
                            .await?;
                        let checked = shared.lock().await.clone();
                        let work = workspace.clone();
                        let filename = source.filename.clone();
                        let cancel = token.clone();
                        let publisher = reporter.clone();
                        let publish_checkpoint = shared.clone();
                        let runtime = tokio::runtime::Handle::current();
                        tokio::task::spawn_blocking(move || {
                            work.assemble(&checked, &filename, &cancel, |publication| {
                                runtime.block_on(publisher.update_checkpoint(
                                    &publish_checkpoint,
                                    |checkpoint| {
                                        checkpoint.publication = Some(publication);
                                    },
                                ))
                            })
                        })
                        .await
                        .map_err(join_error)?
                    }
                    Err(error) => Err(error),
                };
                match outcome {
                    Ok(file) => return Ok(file),
                    Err(error) if error.kind == ErrorKind::Integrity => {
                        let _ = workspace.clear_parts();
                        previous = None;
                        reporter
                            .emit(EngineUpdate::Checkpoint(fresh_checkpoint(
                                &probe,
                                expected.clone(),
                                self.connections.get(),
                            )))
                            .await?;
                        failures.push(route_failure(&probe.route, &error));
                        last_kind = error.kind;
                        errors.push(format!("{}：{}", probe.route.name, error));
                        break;
                    }
                    Err(error)
                        if matches!(
                            error.kind,
                            ErrorKind::Cancelled
                                | ErrorKind::Io
                                | ErrorKind::Storage
                                | ErrorKind::Permission
                                | ErrorKind::DiskSpace
                        ) =>
                    {
                        return Err(error)
                    }
                    Err(error) => {
                        report_cooldown(&probe.route, &error, &reporter).await?;
                        if last_kind != ErrorKind::Integrity {
                            last_kind = error.kind;
                        }
                        if !error.retryable()
                            || attempt == 2
                            || error
                                .retry_after
                                .is_some_and(|duration| duration > Duration::from_secs(30))
                        {
                            let latest = shared.lock().await;
                            if latest.downloaded() > 0 {
                                previous = Some(latest.clone());
                            }
                            failures.push(route_failure(&probe.route, &error));
                            errors.push(format!("{}：{}", probe.route.name, error));
                            break;
                        }
                        reporter
                            .emit(EngineUpdate::Status(
                                TaskStatus::Retrying,
                                Some(probe.route.name.clone()),
                            ))
                            .await?;
                        let wait = error
                            .retry_after
                            .unwrap_or(active_network.retry_delay * (1 << attempt));
                        let preserves_progress = {
                            let checkpoint = shared.lock().await;
                            can_resume(&checkpoint, &probe, expected.as_deref())
                        };
                        reporter
                            .emit(EngineUpdate::Retry(
                                RetryInfo {
                                    phase: "retrying".into(),
                                    attempt: attempt + 2,
                                    max_attempts: 3,
                                    reason: format!(
                                        "{}；{}",
                                        error.message,
                                        if preserves_progress {
                                            "将尝试保留进度续传"
                                        } else {
                                            "当前线路不满足续传条件，将重新下载"
                                        }
                                    ),
                                    retry_in_ms: crate::route_policy::millis(wait),
                                },
                                wait,
                            ))
                            .await?;
                        tokio::select! { _ = token.cancelled() => return Err(DownloadError::cancelled()), _ = tokio::time::sleep(wait) => () }
                        let current = shared.lock().await.clone();
                        if !can_resume(&current, &probe, expected.as_deref()) {
                            workspace.clear_parts()?;
                            reporter
                                .update_checkpoint(&shared, |checkpoint| {
                                    *checkpoint = fresh_checkpoint(
                                        &probe,
                                        expected.clone(),
                                        self.connections.get(),
                                    );
                                })
                                .await?;
                        }
                    }
                }
            }
        }
        let recoverable =
            last_kind != ErrorKind::Integrity && failures.iter().any(|failure| failure.temporary);
        let mut error = DownloadError::new(
            if recoverable {
                ErrorKind::Network
            } else {
                last_kind
            },
            format!(
                "{}。{}",
                if record.task.details.preferred_route.is_some() {
                    "指定线路未完成下载，可暂停后切回自动模式"
                } else {
                    "所有线路均未完成下载"
                },
                errors.join("；")
            ),
        );
        error.recoverable = recoverable;
        error.route_failures = failures;
        Err(error)
    }
}

pub fn can_resume(checkpoint: &Checkpoint, probe: &Probe, expected: Option<&str>) -> bool {
    if !probe.range_supported
        || !checkpoint.range_supported
        || checkpoint.total.is_none()
        || checkpoint.total != probe.total
    {
        return false;
    }
    // 具备一致的官方 SHA-256 摘要时，即使切换线路也可安全复用已下载分片（落盘前由整文件摘要兜底校验）。
    if let (Some(old), Some(new)) = (checkpoint.expected_sha256.as_deref(), expected) {
        return old == new;
    }
    checkpoint.route_id == probe.route.id
        && checkpoint.etag.is_some()
        && checkpoint.etag == probe.etag
}

fn fresh_checkpoint(
    probe: &Probe,
    expected_sha256: Option<String>,
    connections: usize,
) -> Checkpoint {
    let empty_sha = format!("{:x}", Sha256::digest([]));
    let parts = plan_parts(probe.total, probe.range_supported, connections)
        .into_iter()
        .map(|(start, end)| Part {
            start,
            end,
            downloaded: 0,
            sha256: empty_sha.clone(),
        })
        .collect();
    Checkpoint {
        route_id: probe.route.id.clone(),
        total: probe.total,
        etag: probe.etag.clone(),
        expected_sha256,
        range_supported: probe.range_supported,
        parts,
        publication: None,
    }
}

struct Transfer {
    network: Arc<Network>,
    url: String,
    filename: String,
    workspace: Workspace,
    checkpoint: Arc<Mutex<Checkpoint>>,
    initial_hashers: Arc<Mutex<Option<Vec<Option<Sha256>>>>>,
    reporter: Reporter,
    limiter: Arc<crate::limiter::RateLimiter>,
}

impl Transfer {
    async fn download(&self, token: CancellationToken) -> Result<()> {
        let group = token.child_token();
        let count = self.checkpoint.lock().await.parts.len();
        let work = (0..count).map(|index| {
            let group = group.clone();
            async move {
                let result = self.part_with_retries(index, group.clone()).await;
                if result.is_err() {
                    group.cancel();
                }
                result
            }
        });
        // 等待所有写入结束后再重试或换线，取消时也不遗留后台写入。
        let outcomes = join_all(work).await;
        if token.is_cancelled() {
            return Err(DownloadError::cancelled());
        }
        outcomes
            .into_iter()
            .filter_map(Result::err)
            .min_by_key(|e| match e.kind {
                ErrorKind::Cancelled => 2,
                ErrorKind::Network => 1,
                _ => 0,
            })
            .map_or(Ok(()), Err)
    }

    /// 多分片场景下对单分片瞬时网络波动做局部重试，避免牵连其余健康连接。
    async fn part_with_retries(&self, index: usize, token: CancellationToken) -> Result<()> {
        let part_count = self.checkpoint.lock().await.parts.len();
        let max_local_retries = if part_count > 1 { 2 } else { 0 };
        for local_attempt in 0..=max_local_retries {
            match self.part(index, token.clone()).await {
                Ok(()) => return Ok(()),
                Err(error)
                    if local_attempt < max_local_retries
                        && error.retryable()
                        && error
                            .retry_after
                            .is_none_or(|wait| wait <= Duration::from_secs(15))
                        && !token.is_cancelled() =>
                {
                    {
                        let checkpoint = self.checkpoint.lock().await;
                        if checkpoint.parts[index].downloaded > 0
                            && checkpoint.etag.is_none()
                            && checkpoint.expected_sha256.is_none()
                        {
                            return Err(error);
                        }
                    }
                    let wait = error
                        .retry_after
                        .unwrap_or(self.network.retry_delay * (1 << local_attempt));
                    tokio::select! {
                        _ = token.cancelled() => return Err(DownloadError::cancelled()),
                        _ = tokio::time::sleep(wait) => {}
                    }
                }
                Err(error) => return Err(error),
            }
        }
        unreachable!()
    }

    async fn part(&self, index: usize, token: CancellationToken) -> Result<()> {
        let checkpoint = self.checkpoint.lock().await.clone();
        let mut part = checkpoint.parts[index].clone();
        if part.downloaded > 0 && part.length() == Some(part.downloaded) {
            return Ok(());
        }
        let path = self.workspace.part(index)?;
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .await?;
        file.set_len(part.downloaded).await?;
        let prewarmed = {
            let mut guard = self.initial_hashers.lock().await;
            guard
                .as_mut()
                .and_then(|vec| vec.get_mut(index))
                .and_then(Option::take)
        };
        let mut hasher = if let Some(hasher) = prewarmed {
            hasher
        } else {
            let mut hasher = Sha256::new();
            let mut buffer = vec![0; 256 * 1024];
            let mut remaining = part.downloaded;
            while remaining > 0 {
                if token.is_cancelled() {
                    return Err(DownloadError::cancelled());
                }
                let count = buffer.len().min(remaining as usize);
                file.read_exact(&mut buffer[..count]).await?;
                hasher.update(&buffer[..count]);
                remaining -= count as u64;
            }
            if format!("{:x}", hasher.clone().finalize()) != part.sha256 {
                return Err(DownloadError::new(
                    ErrorKind::Integrity,
                    "分片在重试前发生变化，已停止续传",
                ));
            }
            hasher
        };
        let mut file = tokio::io::BufWriter::with_capacity(256 * 1024, file);
        if part
            .length()
            .is_some_and(|length| length == part.downloaded)
            || checkpoint.total == Some(0)
        {
            return self.commit(index, part, &hasher, &mut file).await;
        }
        file.seek(std::io::SeekFrom::Start(part.downloaded)).await?;
        let start = part.start + part.downloaded;
        let mut request = self
            .network
            .client
            .get(&self.url)
            .header(header::ACCEPT_ENCODING, "identity");
        let ranged = checkpoint.range_supported && part.end.is_some();
        if ranged {
            request = request.header(
                header::RANGE,
                format!("bytes={start}-{}", part.end.unwrap_or_default()),
            );
            if let Some(etag) = &checkpoint.etag {
                request = request.header(header::IF_RANGE, etag);
            }
        }
        let mut response = tokio::select! {
            _ = token.cancelled() => return Err(DownloadError::cancelled()),
            response = tokio::time::timeout(self.network.idle_timeout, request.send()) => response.map_err(|_| DownloadError::new(ErrorKind::Network, "等待下载响应超时"))??,
        };
        network::check_status(&response)?;
        network::check_encoding(&response)?;
        if ranged {
            if response.status() != StatusCode::PARTIAL_CONTENT {
                return Err(network::protocol("服务器忽略了分段请求，已停止追加内容"));
            }
            let range = network::content_range(&response)?;
            if range.start != start
                || Some(range.end) != part.end
                || Some(range.total) != checkpoint.total
            {
                return Err(network::protocol("服务器返回的字节范围或总长度发生变化"));
            }
            if response
                .content_length()
                .is_some_and(|length| length != range.end - range.start + 1)
            {
                return Err(network::protocol("分段响应长度不一致"));
            }
        } else {
            if response.status() != StatusCode::OK {
                return Err(network::protocol("完整下载收到意外的分段响应"));
            }
            if let (Some(length), Some(total)) = (response.content_length(), checkpoint.total) {
                if length != total {
                    return Err(network::protocol("文件大小在探测后发生变化"));
                }
            }
        }
        if let (Some(expected), Some(actual)) = (&checkpoint.etag, network::strong_etag(&response))
        {
            if *expected != actual {
                return Err(network::protocol("文件 ETag 在下载期间发生变化"));
            }
        }
        let html_type = network::is_html_type(&response);
        // 分段越多，每段保存恢复点的间隔越长，避免频繁写盘。
        let commit_every = Duration::from_millis(250 * checkpoint.parts.len().max(2) as u64);
        let mut prefix = Vec::with_capacity(512);
        let mut sniff = true;
        let mut announced_data = false;
        let mut last_commit = Instant::now();
        let outcome = 'transfer: loop {
            let chunk = tokio::select! {
                _ = token.cancelled() => break Err(DownloadError::cancelled()),
                result = tokio::time::timeout(self.network.idle_timeout, response.chunk()) => match result {
                    Ok(Ok(value)) => value,
                    Ok(Err(error)) => break Err(error.into()),
                    Err(_) => break Err(DownloadError::new(ErrorKind::Network, format!("连续 {} 秒未收到下载数据",self.network.idle_timeout.as_secs()))),
                }
            };
            let eof = chunk.is_none();
            let mut bytes = chunk.as_deref().unwrap_or_default();
            let mut head = &[][..];
            if sniff {
                let (start, rest) = bytes.split_at(bytes.len().min(512 - prefix.len()));
                prefix.extend_from_slice(start);
                if !eof && prefix.len() < 512 {
                    continue;
                }
                network::reject_error_page(&prefix, html_type, &self.filename)?;
                head = &prefix;
                bytes = rest;
                sniff = false;
            }
            for chunk in [head, bytes]
                .into_iter()
                .flat_map(|b| b.chunks(self.limiter.chunk_size()))
            {
                if part
                    .length()
                    .is_some_and(|length| part.downloaded + chunk.len() as u64 > length)
                {
                    break 'transfer Err(network::protocol("收到的数据超出了请求范围"));
                }
                if let Err(error) = self.limiter.consume(chunk.len(), &token).await {
                    break 'transfer Err(error);
                }
                if let Err(error) = file.write_all(chunk).await {
                    break 'transfer Err(error.into());
                }
                if !announced_data && !chunk.is_empty() {
                    if let Err(error) = self.reporter.emit(EngineUpdate::DataReceived).await {
                        break 'transfer Err(error);
                    }
                    announced_data = true;
                }
                hasher.update(chunk);
                part.downloaded += chunk.len() as u64;
                if last_commit.elapsed() >= commit_every {
                    self.commit(index, part.clone(), &hasher, &mut file).await?;
                    last_commit = Instant::now();
                }
            }
            if eof {
                break Ok(());
            }
        };
        self.commit(index, part.clone(), &hasher, &mut file).await?;
        outcome?;
        if part
            .length()
            .is_some_and(|length| part.downloaded != length)
        {
            return Err(network::protocol("下载连接提前结束，文件不完整"));
        }
        Ok(())
    }

    async fn commit(
        &self,
        index: usize,
        mut part: Part,
        hasher: &Sha256,
        file: &mut tokio::io::BufWriter<tokio::fs::File>,
    ) -> Result<()> {
        file.flush().await?;
        file.get_ref().sync_data().await?;
        part.sha256 = format!("{:x}", hasher.clone().finalize());
        self.reporter
            .update_checkpoint(&self.checkpoint, |checkpoint| {
                checkpoint.parts[index] = part
            })
            .await
    }
}

fn join_error(error: tokio::task::JoinError) -> DownloadError {
    DownloadError::new(ErrorKind::Io, format!("文件处理任务异常：{error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::pin::pin;

    #[tokio::test]
    async fn checkpoint_updates_enqueue_in_order_without_waiting_for_previous_ack() {
        let probe = Probe {
            route: network::Route {
                id: "direct".into(),
                name: "直连".into(),
                prefix: None,
            },
            total: Some(2 * MIN_SEGMENT),
            etag: None,
            range_supported: true,
            bytes: 0,
            seconds: 1.0,
        };
        let checkpoint = Mutex::new(fresh_checkpoint(&probe, None, 2));
        let (reporter, mut updates) = Reporter::channel();
        let capacity = updates.max_capacity();
        for _ in 0..capacity {
            reporter
                .enqueue(EngineUpdate::Status(TaskStatus::Downloading, None))
                .await
                .unwrap();
        }
        let mut first = pin!(reporter.update_checkpoint(&checkpoint, |state| {
            state.parts[0].downloaded = 10;
        }));
        let mut second = pin!(reporter.update_checkpoint(&checkpoint, |state| {
            state.parts[1].downloaded = 20;
        }));
        assert!(futures_util::poll!(&mut first).is_pending());
        assert!(checkpoint.try_lock().is_err());
        assert!(futures_util::poll!(&mut second).is_pending());
        updates.try_recv().unwrap();
        assert!(futures_util::poll!(&mut first).is_pending());
        for _ in 1..capacity {
            updates.try_recv().unwrap();
        }
        assert!(futures_util::poll!(&mut second).is_pending());

        let first_message = updates.try_recv().unwrap();
        let second_message = updates.try_recv().unwrap();
        for (message, expected) in [(&first_message, [10, 0]), (&second_message, [10, 20])] {
            let EngineUpdate::Checkpoint(snapshot) = &message.update else {
                panic!("应收到恢复点快照");
            };
            assert_eq!(
                [snapshot.parts[0].downloaded, snapshot.parts[1].downloaded],
                expected
            );
        }
        second_message.ack.send(Ok(())).unwrap();
        second.await.unwrap();
        first_message.ack.send(Ok(())).unwrap();
        first.await.unwrap();
    }
}
