use super::*;

impl Actor {
    pub(super) fn reorder(&mut self, ids: Vec<String>, revision: u64) -> Result<()> {
        let queued: Vec<_> = self
            .records
            .iter()
            .filter(|r| r.task.status == TaskStatus::Queued)
            .map(|r| r.task.id.clone())
            .collect();
        let mut actual = ids.clone();
        actual.sort();
        actual.dedup();
        let mut expected = queued;
        expected.sort();
        if revision != self.queue_revision || actual != expected || actual.len() != ids.len() {
            return Err(DownloadError::new(
                ErrorKind::InvalidInput,
                "队列已变化，请刷新后重试排序",
            ));
        }
        let mut records = Vec::with_capacity(ids.len());
        let positions: Vec<_> = self
            .records
            .iter()
            .enumerate()
            .filter(|(_, r)| r.task.status == TaskStatus::Queued)
            .map(|(i, _)| i)
            .collect();
        for (position, id) in positions.iter().zip(ids) {
            let source = self.index(&id)?;
            let mut record = self.records[source].clone();
            record.task.details.queue_position =
                self.records[*position].task.details.queue_position;
            record.task.revision += 1;
            records.push(record);
        }
        self.store.save_records(&records)?;
        for (index, record) in positions.into_iter().zip(records) {
            self.records[index] = record;
        }
        self.queue_revision += 1;
        self.publish();
        Ok(())
    }
    pub(super) fn change_route(
        &mut self,
        id: &str,
        route: Option<String>,
        restart: bool,
    ) -> Result<()> {
        self.validate_route(route.as_deref())?;
        let index = self.index(id)?;
        let mut record = self.records[index].clone();
        if !matches!(
            record.task.status,
            TaskStatus::Paused
                | TaskStatus::Failed
                | TaskStatus::Queued
                | TaskStatus::WaitingNetwork
        ) {
            return Err(DownloadError::new(
                ErrorKind::InvalidInput,
                "请先暂停任务，等待写入停止后修改线路",
            ));
        }
        if record.task.details.preferred_route == route {
            return Ok(());
        }
        let discards = record.checkpoint.as_ref().is_some_and(|c| {
            route.as_deref().is_some_and(|r| r != c.route_id) && c.downloaded() > 0
        });
        if discards && !restart {
            return Err(DownloadError::new(
                ErrorKind::InvalidInput,
                "切换线路将丢弃分片并重新下载，请确认后再操作",
            ));
        }
        if discards {
            Workspace::new(&record.task.directory, id)?.clear_parts()?;
            record.checkpoint = None;
            record.task.downloaded = 0;
        }
        if record.task.status == TaskStatus::WaitingNetwork {
            self.clear_recovery(id);
            record.task.status = TaskStatus::Paused;
            record.task.details.retry_info = None;
        }
        record.task.details.preferred_route = route;
        self.persist(index, record)
    }

    pub(super) fn index(&self, id: &str) -> Result<usize> {
        self.records
            .iter()
            .position(|record| record.task.id == id)
            .ok_or_else(|| DownloadError::new(ErrorKind::InvalidInput, "下载任务不存在"))
    }

    pub(super) fn action(&mut self, id: &str, action: Action) -> Result<()> {
        if matches!(action, Action::Remove) {
            let record = self
                .store
                .task(id)?
                .ok_or_else(|| DownloadError::new(ErrorKind::NotFound, "任务已不存在"))?;
            if !record.task.status.terminal() {
                return Err(DownloadError::new(
                    ErrorKind::InvalidInput,
                    "当前状态不支持此操作",
                ));
            }
            self.store.remove(id)?;
            self.records.retain(|r| r.task.id != id);
            self.total_tasks -= 1;
            if record.task.status == TaskStatus::Completed {
                self.completed_tasks -= 1;
            }
            self.history_revision.fetch_add(1, Ordering::Release);
            self.queue_revision += 1;
            return self.refresh_window();
        }
        let index = self.index(id)?;
        let mut record = self.records[index].clone();
        let is_active = self.actives.contains_key(id);
        if matches!(action, Action::Pause | Action::Cancel) {
            self.stop_route_work(id);
            record.task.details.retry_info = None;
            record.task.details.route_suggestion = None;
        }
        match action {
            Action::Pause | Action::Cancel if is_active => {
                if record.task.status == TaskStatus::Cancelling {
                    return Ok(());
                }
                if let Some(active) = self.actives.get_mut(id) {
                    active.stop = Some(action);
                    active.resume_after_pause = false;
                    active.token.cancel();
                }
                record.task.status = if matches!(action, Action::Pause) {
                    TaskStatus::Pausing
                } else {
                    TaskStatus::Cancelling
                };
            }
            Action::Pause
                if matches!(
                    record.task.status,
                    TaskStatus::Queued | TaskStatus::WaitingNetwork
                ) =>
            {
                record.task.status = TaskStatus::Paused
            }
            Action::Pause if record.task.status == TaskStatus::Paused => return Ok(()),
            Action::Resume if record.task.status == TaskStatus::WaitingNetwork => {
                if let Some(clock) = self.route_ux.recoveries.get_mut(id) {
                    clock.wait = Duration::ZERO;
                }
                self.publish();
                return Ok(());
            }
            Action::Resume if record.task.status.resumable() => {
                if record.task.verification == Verification::Failed {
                    record.task.verification = Verification::Pending;
                }
                record.task.status = TaskStatus::Queued;
                record.task.error = None;
                record.task.details.failure = None;
                record.task.details.retry_info = None;
                record.task.details.route_failures.clear();
            }
            Action::Resume if record.task.status == TaskStatus::Pausing && is_active => {
                if let Some(active) = self.actives.get_mut(id) {
                    active.resume_after_pause = true;
                }
                return Ok(());
            }
            Action::Resume
                if record.task.status == TaskStatus::Queued
                    || (record.task.status.running()
                        && record.task.status != TaskStatus::Cancelling) =>
            {
                return Ok(())
            }
            Action::Cancel
                if matches!(
                    record.task.status,
                    TaskStatus::Queued
                        | TaskStatus::Paused
                        | TaskStatus::Failed
                        | TaskStatus::WaitingNetwork
                ) =>
            {
                if let Err(error) = Workspace::cleanup_if_exists(&record.task.directory, id) {
                    if record.task.status == TaskStatus::WaitingNetwork {
                        record.task.status = TaskStatus::Failed;
                        record.task.error =
                            Some(format!("已停止恢复，但临时数据清理失败：{error}"));
                        record.task.details.failure = Some(error.failure());
                        self.persist(index, record)?;
                    }
                    return Err(error);
                }
                record.task.status = TaskStatus::Cancelled;
                record.checkpoint = None;
                record.task.error = None;
            }
            Action::Cancel if record.task.status == TaskStatus::Cancelled => return Ok(()),
            _ => {
                return Err(DownloadError::new(
                    ErrorKind::InvalidInput,
                    "当前状态不支持此操作",
                ))
            }
        }
        record.task.speed = 0.0;
        record.task.eta = None;
        self.persist(index, record)
    }

    pub(super) fn start_next(&mut self) -> Result<bool> {
        let forced = self.records.iter().position(|r| {
            r.task.status == TaskStatus::Queued
                && self.route_ux.first_route.contains_key(&r.task.id)
        });
        let Some(index) = forced
            .or_else(|| {
                self.records
                    .iter()
                    .position(|record| record.task.status == TaskStatus::Queued)
            })
            .or_else(|| self.next_recovery())
        else {
            return Ok(false);
        };
        let mut record = self.records[index].clone();
        record.task.status = TaskStatus::Probing;
        record.task.error = None;
        if self.route_ux.recoveries.contains_key(&record.task.id) {
            record.task.details.retry_info = Some(crate::model::RetryInfo {
                phase: "recovering".into(),
                attempt: 0,
                max_attempts: 0,
                reason: "正在重新检测线路，满足续传条件时保留进度".into(),
                retry_in_ms: 0,
            });
        }
        self.persist(index, record.clone())?;
        let engine = self.engine.clone();
        let token = CancellationToken::new();
        let cancel = token.clone();
        let (reporter, mut updates) = Reporter::channel();
        let id = record.task.id.clone();
        let started = Instant::now();
        let elapsed = ExecutionTime {
            base_ms: record.task.details.elapsed_ms,
            started,
        };
        // 手动检测拥有展示优先权；期间开始的下载仍自行选线，但不发布到线路面板。
        let diagnostic_generation = if self.diagnostic.is_none() {
            self.diagnostic_generation = self.diagnostic_generation.wrapping_add(1);
            Some(self.diagnostic_generation)
        } else {
            None
        };
        let ux = ActiveRouteState::new(started, record.task.downloaded, &self.route_ux.policy);
        let first_route = self.route_ux.first_route.remove(&id);
        let options = crate::engine::RunOptions {
            first_route,
            cooldowns: self.route_ux.cooldowns.clone(),
        };
        let progress_tx = self.progress_tx.clone();
        let finished_tx = self.finished_tx.clone();
        let worker_id = id.clone();
        let worker = tokio::spawn(async move {
            let fwd_id = worker_id.clone();
            let forwarder = tokio::spawn(async move {
                while let Some(msg) = updates.recv().await {
                    if progress_tx.send((fwd_id.clone(), msg)).await.is_err() {
                        break;
                    }
                }
            });
            let outcome =
                tokio::spawn(
                    async move { engine.run_with(record, cancel, reporter, options).await },
                )
                .await;
            let _ = forwarder.await;
            let _ = finished_tx.send((worker_id, outcome));
        });
        self.actives.insert(
            id.clone(),
            Active {
                id,
                token,
                stop: None,
                resume_after_pause: false,
                worker,
                elapsed,
                last_saved: started,
                diagnostic_generation,
                ux,
            },
        );
        Ok(true)
    }

    pub(super) fn progress(&mut self, task_id: &str, update: EngineUpdate) -> Result<()> {
        let Some(active) = self.actives.get(task_id) else {
            return Err(DownloadError::cancelled());
        };
        let index = self.index(task_id)?;
        let stopping = active.stop.is_some();
        let diagnostic_generation = active.diagnostic_generation;
        let mut record = self.records[index].clone();
        match update {
            EngineUpdate::Cooldown(id, deadline) => {
                self.route_ux.record_cooldown(id, deadline);
                return Ok(());
            }
            EngineUpdate::DataReceived => {
                self.clear_recovery(&record.task.id);
                return Ok(());
            }
            EngineUpdate::Retry(info, wait) => {
                if !stopping {
                    record.task.details.retry_info = Some(info);
                    if let Some(active) = self.actives.get_mut(task_id) {
                        active.ux.retry_deadline = Instant::now().checked_add(wait);
                    }
                }
            }
            EngineUpdate::SelectedRoute(id, throughput, switching) => {
                self.cancel_suggestion_for(task_id, "下载线路已变化，本次换线建议已失效");
                record.task.details.route_suggestion = None;
                if let Some(active) = self.actives.get_mut(task_id) {
                    active.ux.selected = Some((id.clone(), throughput));
                    active.ux.samples = crate::route_policy::SpeedWindow::new(
                        Instant::now(),
                        record.task.downloaded,
                        self.route_ux.policy.slow_window,
                    );
                }
                let routes = &self.engine.current_network().routes;
                record.task.details.retry_info = switching.then(|| crate::model::RetryInfo {
                    phase: "switching".into(),
                    attempt: 1,
                    max_attempts: 3,
                    reason: format!(
                        "已改用 {}，继续下载",
                        routes
                            .iter()
                            .find(|route| route.id == id)
                            .map(|route| route.name.as_str())
                            .unwrap_or(&id)
                    ),
                    retry_in_ms: 0,
                });
            }
            EngineUpdate::Metadata(metadata) => {
                record.task.total = Some(metadata.size);
                record.task.details.asset_id = metadata.asset_id;
                record.task.details.official_sha256 = metadata.sha256;
            }
            EngineUpdate::Diagnostics(reports) => {
                if self.diagnostic.is_none()
                    && diagnostic_generation == Some(self.diagnostic_generation)
                {
                    return self.save_diagnostics(
                        reports,
                        DiagnosticContext {
                            source: DiagnosticSource::Download,
                            filename: record.task.filename,
                        },
                    );
                }
                return Ok(());
            }
            EngineUpdate::Status(status, route) => {
                if !stopping {
                    record.task.status = status;
                }
                if route.is_some() {
                    record.task.route = route;
                }
                if status != TaskStatus::Downloading {
                    record.task.speed = 0.0;
                    record.task.eta = None;
                    self.cancel_suggestion_for(task_id, "下载阶段已变化，本次换线建议已失效");
                    record.task.details.route_suggestion = None;
                } else if !stopping {
                    if record
                        .task
                        .details
                        .retry_info
                        .as_ref()
                        .is_some_and(|info| info.phase != "switching")
                    {
                        record.task.details.retry_info = None;
                    }
                    if let Some(active) = self.actives.get_mut(task_id) {
                        active.ux.retry_deadline = None;
                        active.ux.samples = crate::route_policy::SpeedWindow::new(
                            Instant::now(),
                            record.task.downloaded,
                            self.route_ux.policy.slow_window,
                        );
                    }
                }
            }
            EngineUpdate::Checkpoint(checkpoint) => {
                let downloaded = checkpoint.downloaded();
                if let Some(active) = self.actives.get_mut(task_id) {
                    active.ux.samples.record(Instant::now(), downloaded);
                }
                record.task.speed = if stopping {
                    0.0
                } else {
                    self.actives
                        .get(task_id)
                        .and_then(|active| {
                            active
                                .ux
                                .samples
                                .average(Instant::now(), Duration::from_secs(5), false)
                        })
                        .unwrap_or(0.0)
                };
                record.task.downloaded = downloaded;
                record.task.total = checkpoint.total;
                record.task.verification = if checkpoint.expected_sha256.is_some() {
                    Verification::Pending
                } else {
                    Verification::Unverified
                };
                record.task.eta =
                    checkpoint
                        .total
                        .filter(|_| record.task.speed > 0.0)
                        .map(|total| {
                            (total.saturating_sub(downloaded) as f64 / record.task.speed).ceil()
                                as u64
                        });
                record.checkpoint = Some(checkpoint);
            }
        }
        self.persist(index, record)
    }

    pub(super) fn finish(&mut self, task_id: &str, outcome: Result<DownloadedFile>) -> Result<()> {
        let Some(mut active) = self.actives.remove(task_id) else {
            return Ok(());
        };
        let index = self.index(&active.id)?;
        let mut record = self.records[index].clone();
        record.task.speed = 0.0;
        record.task.eta = None;
        record.task.details.elapsed_ms = active.elapsed.value_at(Instant::now());
        self.cancel_suggestion_for(&active.id, "下载已结束，本次换线未执行");
        record.task.details.route_suggestion = None;
        record.task.details.retry_info = None;
        if let Some(pending) = active.ux.switch.take() {
            if outcome
                .as_ref()
                .is_err_and(|error| error.kind == ErrorKind::Cancelled)
                && !self.closing
            {
                match self
                    .validate_route(Some(&pending.route))
                    .and_then(|_| Workspace::new(&record.task.directory, &active.id))
                    .and_then(|workspace| workspace.clear_parts())
                {
                    Ok(()) => {
                        record.checkpoint = None;
                        record.task.downloaded = 0;
                        record.task.error = None;
                        record.task.status = TaskStatus::Queued;
                        if let Err(error) = self.persist(index, record) {
                            let _ = pending
                                .reply
                                .send(Err(DownloadError::new(error.kind, error.message.clone())));
                            return Err(error);
                        }
                        self.route_ux.first_route.insert(active.id, pending.route);
                        let _ = pending.reply.send(Ok(self.snapshot()));
                        return Ok(());
                    }
                    Err(error) => {
                        record.task.status = TaskStatus::Failed;
                        record.task.error = Some(error.message.clone());
                        record.task.details.failure = Some(error.failure());
                        let _ = pending.reply.send(Err(error));
                        return self.persist(index, record);
                    }
                }
            }
            let _ = pending.reply.send(Err(DownloadError::new(
                ErrorKind::InvalidInput,
                "任务已结束，本次换线未执行",
            )));
        }
        let outcome = if active.ux.recovery_expired && outcome.is_err() {
            Err(route_ux::recovery_exhausted())
        } else {
            outcome
        };
        match outcome {
            Ok(file) => {
                self.clear_recovery(&active.id);
                record.task.status = TaskStatus::Completed;
                record.task.downloaded = file.size;
                record.task.total = Some(file.size);
                record.task.final_path = Some(file.path);
                record.task.details.sha256 = Some(file.sha256);
                record.task.verification = if file.verified {
                    Verification::Verified
                } else {
                    Verification::Unverified
                };
                record.task.error = None;
                record.task.details.completed_at = Some(now_ms());
                record.task.details.failure = None;
                self.persist(index, record.clone())?;
                match Workspace::cleanup_if_exists(&record.task.directory, &active.id) {
                    Ok(()) => {
                        record.checkpoint = None;
                    }
                    Err(error) => {
                        record.task.error = Some(format!("文件已完成，临时数据清理失败：{error}"));
                    }
                }
                return self.persist(index, record);
            }
            Err(_) if matches!(active.stop, Some(Action::Cancel)) => {
                match Workspace::cleanup_if_exists(&record.task.directory, &active.id) {
                    Ok(()) => {
                        record.task.status = TaskStatus::Cancelled;
                        record.checkpoint = None;
                        record.task.error = None;
                    }
                    Err(error) => {
                        record.task.status = TaskStatus::Failed;
                        record.task.details.failure = Some(error.failure());
                        record.task.error = Some(format!("已停止下载，但清理失败：{error}"));
                    }
                }
            }
            Err(error) if error.kind == ErrorKind::Cancelled => {
                record.task.status = if active.resume_after_pause && !self.closing {
                    TaskStatus::Queued
                } else {
                    TaskStatus::Paused
                };
            }
            Err(error)
                if error.recoverable
                    && active.stop.is_none()
                    && !self.closing
                    && !active.ux.recovery_expired =>
            {
                self.wait_for_recovery(&mut record, &error);
            }
            Err(error) => {
                record.task.status = TaskStatus::Failed;
                record.task.details.failure = Some(error.failure());
                if !error.route_failures.is_empty() {
                    record.task.details.route_failures = error.route_failures.clone();
                }
                if error.kind == ErrorKind::Integrity {
                    record.checkpoint = None;
                    record.task.downloaded = 0;
                    record.task.verification = Verification::Failed;
                }
                record.task.error = Some(error.to_string());
            }
        }
        if record.task.status != TaskStatus::WaitingNetwork {
            self.clear_recovery(&active.id);
        }
        self.persist(index, record)
    }

    pub(super) fn begin_shutdown(&mut self) {
        self.closing = true;
        self.cancel_suggestion("应用正在退出，本次换线未执行");
        for index in 0..self.records.len() {
            if matches!(
                self.records[index].task.status,
                TaskStatus::Queued | TaskStatus::WaitingNetwork
            ) {
                let mut record = self.records[index].clone();
                record.task.status = TaskStatus::Paused;
                self.clear_recovery(&record.task.id);
                record.task.details.retry_info = None;
                if let Err(error) = self.persist(index, record) {
                    self.fail_storage(&error);
                }
            }
        }
        let active_ids: Vec<String> = self.actives.keys().cloned().collect();
        for id in active_ids {
            if let Err(error) = self.action(&id, Action::Pause) {
                self.fail_storage(&error);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reorder_does_not_rewrite_terminal_tasks() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("tasks.sqlite3");
        let mut actor = super::super::diagnostic_tests::actor(&path);
        for name in ["a", "b", "c"] {
            actor
                .create(
                    format!("https://github.com/test/repo/releases/download/v1/{name}.bin"),
                    root.path().into(),
                    CreateOptions::default(),
                )
                .unwrap();
        }
        let id = actor.records[1].task.id.clone();
        actor.action(&id, Action::Cancel).unwrap();
        let revision = actor.records[1].task.revision;
        rusqlite::Connection::open(&path).unwrap().execute_batch("CREATE TRIGGER immutable BEFORE UPDATE ON tasks WHEN OLD.status='cancelled' BEGIN SELECT RAISE(ABORT,'terminal write'); END;").unwrap();
        let ids = vec![
            actor.records[2].task.id.clone(),
            actor.records[0].task.id.clone(),
        ];
        actor.reorder(ids.clone(), actor.queue_revision).unwrap();
        assert_eq!(actor.records[0].task.id, ids[0]);
        assert_eq!(actor.records[1].task.revision, revision);
    }
    #[tokio::test]
    async fn shutdown_drains_active_worker_even_when_pause_cannot_be_saved() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("tasks.sqlite3");
        let mut actor = super::super::diagnostic_tests::actor(&path);
        let (_sender, receiver) = mpsc::channel(1);
        actor.receiver = receiver;
        for name in ["first", "second"] {
            actor
                .create(
                    format!("https://github.com/test/repo/releases/download/v1/{name}.bin"),
                    root.path().into(),
                    CreateOptions::default(),
                )
                .unwrap();
        }
        assert!(actor.start_next().unwrap());
        let token = actor.actives.values().next().unwrap().token.clone();
        rusqlite::Connection::open(&path).unwrap().execute_batch(
            "CREATE TRIGGER fail_pause BEFORE UPDATE ON tasks BEGIN SELECT RAISE(FAIL,'pause rejected'); END;"
        ).unwrap();
        actor.error = Some("原有存储错误".into());
        let (reply, receive) = oneshot::channel();
        actor.handle(Request {
            operation: Operation::Shutdown,
            reply,
        });
        assert!(actor.closing && token.is_cancelled());
        tokio::time::timeout(Duration::from_secs(3), actor.run())
            .await
            .unwrap();
        assert_eq!(receive.await.unwrap().unwrap_err().message, "原有存储错误");
        assert!(!root.path().join("tasks.sqlite3-wal").exists());
    }

    #[tokio::test]
    async fn cancelled_task_can_be_removed_after_directory_disappears() {
        let root = tempfile::tempdir().unwrap();
        let downloads = tempfile::tempdir().unwrap();
        let mut actor = super::super::diagnostic_tests::actor(&root.path().join("tasks.sqlite3"));
        actor
            .create(
                DEFAULT_DIAGNOSTIC_URL.into(),
                downloads.path().into(),
                CreateOptions::default(),
            )
            .unwrap();
        let id = actor.records[0].task.id.clone();
        actor.action(&id, Action::Pause).unwrap();
        downloads.close().unwrap();
        actor.action(&id, Action::Cancel).unwrap();
        actor.action(&id, Action::Remove).unwrap();
        assert!(actor.store.task(&id).unwrap().is_none());
    }

    #[tokio::test]
    async fn pause_after_resume_while_pausing_keeps_task_paused() {
        let root = tempfile::tempdir().unwrap();
        let mut actor = super::super::diagnostic_tests::actor(&root.path().join("tasks.sqlite3"));
        actor
            .create(
                DEFAULT_DIAGNOSTIC_URL.into(),
                root.path().into(),
                CreateOptions::default(),
            )
            .unwrap();
        let id = actor.records[0].task.id.clone();
        assert!(actor.start_next().unwrap());

        actor.action(&id, Action::Pause).unwrap();
        assert_eq!(actor.records[0].task.status, TaskStatus::Pausing);
        actor.action(&id, Action::Resume).unwrap();
        assert!(actor.actives[&id].resume_after_pause);
        actor.action(&id, Action::Pause).unwrap();
        actor.finish(&id, Err(DownloadError::cancelled())).unwrap();

        assert_eq!(actor.records[0].task.status, TaskStatus::Paused);
        assert_eq!(
            actor.store.task(&id).unwrap().unwrap().task.status,
            TaskStatus::Paused
        );
        assert!(!actor.start_next().unwrap());
    }
}
