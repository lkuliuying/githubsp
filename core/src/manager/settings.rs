use super::*;

impl Actor {
    pub(super) fn validate_route(&self, route: Option<&str>) -> Result<()> {
        if route.is_some_and(|id| {
            !self
                .engine
                .current_network()
                .routes
                .iter()
                .any(|route| route.id == id)
        }) {
            return Err(DownloadError::new(
                ErrorKind::InvalidInput,
                "下载线路不在当前线路列表中",
            ));
        }
        Ok(())
    }
    pub(super) fn add_notice(
        &mut self,
        kind: NoticeKind,
        task_id: Option<String>,
        message: String,
    ) {
        if self.notices.len() >= 100 {
            self.notices.remove(0);
        }
        self.notices.push(crate::model::Notice {
            id: uuid::Uuid::new_v4().to_string(),
            kind,
            task_id,
            message,
            created_at: now_ms(),
            completion: None,
        });
    }
    pub(super) fn pending_diagnostics(&self) -> Vec<RouteReport> {
        self.engine
            .current_network()
            .routes
            .iter()
            .map(|route| RouteReport {
                id: route.id.clone(),
                name: route.name.clone(),
                checked_at: 0,
                bytes_per_second: 0.0,
                available: false,
                error: None,
            })
            .collect()
    }

    pub(super) fn start_diagnostic(
        &mut self,
        source: ReleaseSource,
        origin: DiagnosticSource,
        reply: oneshot::Sender<Result<Snapshot>>,
    ) {
        self.diagnostic_generation = self.diagnostic_generation.wrapping_add(1);
        let context = DiagnosticContext {
            source: origin,
            filename: source.filename.clone(),
        };
        let network = self.engine.current_network();
        let token = self.token.clone();
        let worker = tokio::spawn(async move {
            let metadata = network.metadata(&source, &token).await;
            let mut reports = Vec::new();
            for route in &network.routes {
                if token.is_cancelled() {
                    return Err(DownloadError::cancelled());
                }
                let result = network
                    .probe(route.clone(), &source, metadata.as_ref(), &token)
                    .await;
                reports.push(crate::network::report(route, &result));
            }
            if token.is_cancelled() {
                return Err(DownloadError::cancelled());
            }
            Ok(reports)
        });
        self.diagnostic = Some(DiagnosticRun {
            generation: self.diagnostic_generation,
            context: context.clone(),
            worker,
            reply,
        });
        self.diagnostics = self.pending_diagnostics();
        self.diagnostic_context = Some(context);
        self.publish();
    }

    pub(super) fn finish_diagnostic(&mut self, result: DiagnosticResult) {
        let Some(run) = self.diagnostic.take() else {
            return;
        };
        let result = result.unwrap_or_else(|error| {
            Err(DownloadError::new(
                ErrorKind::Network,
                format!("线路检测工作任务异常：{error}"),
            ))
        });
        let result = result.and_then(|reports| {
            if run.generation != self.diagnostic_generation {
                return Err(DownloadError::new(
                    ErrorKind::InvalidInput,
                    "该轮线路检测结果已过期，请重新检测",
                ));
            }
            self.save_diagnostics(reports, run.context)
        });
        // 即使检测异常或保存失败，也要先释放运行状态，允许用户再次检测。
        if result.is_err() {
            self.publish();
        }
        let _ = run.reply.send(result.map(|()| self.snapshot()));
    }

    pub(super) fn save_diagnostics(
        &mut self,
        reports: Vec<RouteReport>,
        context: DiagnosticContext,
    ) -> Result<()> {
        let mut diagnostics = self.pending_diagnostics();
        for report in reports {
            if let Some(index) = diagnostics.iter().position(|r| r.id == report.id) {
                diagnostics[index] = report;
            }
        }
        self.store.set_json("diagnostics", &diagnostics)?;
        self.diagnostics = diagnostics;
        self.diagnostic_context = Some(context);
        self.publish();
        Ok(())
    }

    fn diagnostics_for_routes(&self, routes: &[crate::network::Route]) -> Vec<RouteReport> {
        let mut diagnostics = self.diagnostics.clone();
        diagnostics.retain(|report| routes.iter().any(|route| route.id == report.id));
        for route in routes {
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
        diagnostics
    }

    pub(super) fn set_github_token(
        &mut self,
        token: Option<String>,
        persist: impl FnOnce(Option<&str>) -> Result<()>,
    ) -> Result<()> {
        let cleaned = token.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
        // 凭据写入和生效由同一个 actor 串行处理，写入成功后只切换内存状态。
        persist(cleaned.as_deref())?;
        if let Some(network) = &self.engine.live_network {
            network.set_github_token(cleaned.clone());
        } else {
            self.engine.network.github_token = cleaned.clone();
        }
        self.github_token = cleaned;
        self.api_status = ApiStatus::default();
        self.publish();
        Ok(())
    }

    pub(super) fn update_settings(&mut self, settings: Settings) -> Result<()> {
        settings.network.validate()?;
        settings.agent.validate()?;
        settings.store.validate()?;
        if settings.limit_kib > 10_000_000 {
            return Err(DownloadError::new(
                ErrorKind::InvalidInput,
                "下载限速超出允许范围，请输入 0（不限速）或 0.001024 至 10240 MB/s 之间的数值",
            ));
        }
        if !(1..=crate::files::MAX_PARTS as u8).contains(&settings.connections) {
            return Err(DownloadError::new(
                ErrorKind::InvalidInput,
                "同时连接数只支持 1 至 8",
            ));
        }
        if !(1..=Settings::MAX_CONCURRENT_DOWNLOADS).contains(&settings.max_concurrent_downloads) {
            return Err(DownloadError::new(
                ErrorKind::InvalidInput,
                "同时下载任务数只支持 1 至 3",
            ));
        }
        if !Settings::CHECK_INTERVALS_MS.contains(&settings.watch_interval_ms) {
            return Err(DownloadError::new(
                ErrorKind::InvalidInput,
                "检查间隔只支持 15 分钟、1 小时、6 小时或 24 小时",
            ));
        }
        if settings.watch_asset_mode > 2 {
            return Err(DownloadError::new(
                ErrorKind::InvalidInput,
                "自动下载附件模式无效",
            ));
        }
        if settings.watch_asset_pattern.chars().count() > 200 {
            return Err(DownloadError::new(
                ErrorKind::InvalidInput,
                "附件匹配规则过长，请控制在 200 个字符内",
            ));
        }
        let network_changed = settings.network != self.settings.network;
        let interval_changed = settings.watch_interval_ms != self.settings.watch_interval_ms;
        let mut favorites = interval_changed.then(|| self.favorites.clone());
        if let Some(favorites) = &mut favorites {
            let now = now_ms();
            for favorite in favorites.iter_mut().filter(|f| f.error.is_none()) {
                favorite.next_check = Some(now.saturating_add(settings.watch_interval_ms));
            }
        }
        let network = (network_changed && self.engine.live_network.is_some())
            .then(|| {
                crate::network::Network::production_with_token(
                    &settings.network,
                    self.github_token.clone(),
                )
            })
            .transpose()?;
        let diagnostics = network
            .as_ref()
            .map(|next| self.diagnostics_for_routes(&next.routes));
        self.store.save_settings(
            &settings,
            diagnostics.as_deref(),
            favorites.as_deref().unwrap_or_default(),
        )?;
        if let Some(favorites) = favorites {
            self.favorites = favorites;
        }
        if let Some(network) = network {
            self.engine.replace_network(network);
        }
        if let Some(diagnostics) = diagnostics {
            self.diagnostics = diagnostics;
        }
        if network_changed {
            self.diagnostic_generation = self.diagnostic_generation.wrapping_add(1);
            if let Some(run) = self.diagnostic.take() {
                run.worker.abort();
                let _ = run.reply.send(Err(DownloadError::cancelled()));
            }
            self.diagnostic_context = None;
            self.api_status = ApiStatus::default();
            self.cancel_suggestion("网络设置已变更，请重新检测线路");
            self.route_ux.cooldowns.clear();
            self.route_ux.next_probe.clear();
            for record in &mut self.records {
                record.task.details.route_suggestion = None;
            }
        }
        self.engine.limiter.set(settings.limit_kib);
        self.engine.connections.set(settings.connections);
        if settings.limit_kib != 0 {
            self.cancel_suggestion("下载限速已启用，本次换线未执行");
            for record in &mut self.records {
                record.task.details.route_suggestion = None;
            }
        }
        self.settings = settings;
        self.publish();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_and_favorites_roll_back_together() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("tasks.sqlite3");
        let mut actor = super::super::diagnostic_tests::actor(&path);
        for repo in ["a", "b"] {
            actor
                .add_favorite(format!("https://github.com/test/{repo}"))
                .unwrap();
        }
        rusqlite::Connection::open(&path).unwrap().execute_batch("CREATE TRIGGER block_plan BEFORE UPDATE ON favorites WHEN NEW.repository='test/b' BEGIN SELECT RAISE(ABORT,'plan failure'); END;").unwrap();
        let mut settings = actor.settings.clone();
        settings.watch_interval_ms = 900_000;
        assert!(actor.update_settings(settings).is_err());
        assert_eq!(
            actor.store.settings().unwrap().watch_interval_ms,
            Settings::DEFAULT_WATCH_INTERVAL_MS
        );
        assert!(actor
            .favorites
            .iter()
            .chain(&actor.store.favorites().unwrap())
            .all(|f| f.next_check.is_none()));
    }
    #[test]
    fn diagnostics_write_failure_rolls_back_preferences_and_keeps_live_network() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("tasks.sqlite3");
        let mut actor = super::super::diagnostic_tests::actor(&path);
        actor
            .store
            .set_json("preferences", &actor.settings)
            .unwrap();
        let database = rusqlite::Connection::open(&path).unwrap();
        database
            .execute_batch(
                "CREATE TRIGGER block_diagnostics BEFORE INSERT ON settings
                 WHEN NEW.key = 'diagnostics'
                 BEGIN SELECT RAISE(ABORT, 'diagnostics write failed'); END;",
            )
            .unwrap();
        let mut settings = actor.settings.clone();
        settings.network.mirrors = vec!["https://mirror.example.com/".into()];
        assert!(actor.update_settings(settings.clone()).is_err());
        assert_ne!(actor.store.settings().unwrap().network, settings.network);
        assert_ne!(actor.settings.network, settings.network);
        assert_eq!(actor.engine.current_network().routes.len(), 3);
        assert!(actor.diagnostics.is_empty());

        database
            .execute_batch("DROP TRIGGER block_diagnostics")
            .unwrap();
        actor
            .route_ux
            .record_cooldown("old".into(), Instant::now() + Duration::from_secs(60));
        let generation = actor.diagnostic_generation;
        actor.update_settings(settings.clone()).unwrap();
        assert!(actor.diagnostic_generation > generation && actor.route_ux.cooldowns.is_empty());
        assert_eq!(actor.store.settings().unwrap().network, settings.network);
        assert_eq!(actor.settings.network, settings.network);
        assert_eq!(actor.engine.current_network().routes.len(), 4);
        assert_eq!(actor.diagnostics.len(), 4);
    }

    #[test]
    fn credential_write_failure_keeps_previous_token_and_status() {
        let root = tempfile::tempdir().unwrap();
        let mut actor = super::super::diagnostic_tests::actor(&root.path().join("tasks.sqlite3"));
        let old = "test_old_token";
        let mut saved = None;
        actor
            .set_github_token(Some(old.into()), |token| {
                saved = token.map(str::to_owned);
                Ok(())
            })
            .unwrap();
        actor.api_status.error = Some("配额耗尽".into());

        for proposed in [Some("test_new_token".into()), None] {
            let result = actor.set_github_token(proposed, |_| {
                Err(DownloadError::new(ErrorKind::Permission, "测试写入失败"))
            });
            assert_eq!(result.unwrap_err().kind, ErrorKind::Permission);
            assert_eq!(saved.as_deref(), Some(old));
            assert_eq!(actor.github_token.as_deref(), Some(old));
            assert_eq!(
                actor.engine.current_network().github_token.as_deref(),
                Some(old)
            );
            assert_eq!(actor.api_status.error.as_deref(), Some("配额耗尽"));
        }

        actor
            .set_github_token(None, |token| {
                saved = token.map(str::to_owned);
                Ok(())
            })
            .unwrap();
        assert!(saved.is_none());
        assert!(actor.github_token.is_none());
        assert!(actor.engine.current_network().github_token.is_none());
        assert!(actor.api_status.error.is_none());
    }
}
