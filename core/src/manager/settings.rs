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

    pub(super) fn sync_network(&mut self, next_network: crate::network::Network) -> Result<()> {
        let routes = next_network.routes.clone();
        self.engine.replace_network(next_network);
        self.diagnostics
            .retain(|report| routes.iter().any(|route| route.id == report.id));
        for route in &routes {
            if !self.diagnostics.iter().any(|r| r.id == route.id) {
                self.diagnostics.push(RouteReport {
                    id: route.id.clone(),
                    name: route.name.clone(),
                    checked_at: 0,
                    bytes_per_second: 0.0,
                    available: false,
                    error: Some("尚未检测".into()),
                });
            }
        }
        self.store.set_json("diagnostics", &self.diagnostics)?;
        Ok(())
    }

    pub(super) fn set_github_token(&mut self, token: Option<String>) -> Result<()> {
        let cleaned = token.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
        if self.engine.live_network.is_some() {
            let next_network = crate::network::Network::production_with_token(
                &self.settings.network,
                cleaned.clone(),
            )?;
            self.sync_network(next_network)?;
        }
        self.github_token = cleaned;
        self.publish();
        Ok(())
    }

    pub(super) fn update_settings(&mut self, settings: Settings) -> Result<()> {
        settings.network.validate()?;
        settings.agent.validate()?;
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
        if settings.watch_asset_pattern.len() > 200 {
            return Err(DownloadError::new(
                ErrorKind::InvalidInput,
                "附件匹配规则过长，请控制在 200 个字符内",
            ));
        }
        let network_changed = settings.network != self.settings.network;
        let interval_changed = settings.watch_interval_ms != self.settings.watch_interval_ms;
        if network_changed && self.engine.live_network.is_some() {
            let next_network = crate::network::Network::production_with_token(
                &settings.network,
                self.github_token.clone(),
            )?;
            self.sync_network(next_network)?;
        }
        self.store.set_json("preferences", &settings)?;
        self.engine.limiter.set(settings.limit_kib);
        self.engine.connections.set(settings.connections);
        if settings.limit_kib != 0 {
            self.cancel_suggestion("下载限速已启用，本次换线未执行");
            for record in &mut self.records {
                record.task.details.route_suggestion = None;
            }
        }
        if interval_changed {
            let now = now_ms();
            for favorite in &mut self.favorites {
                if favorite.error.is_none() {
                    favorite.next_check = Some(now.saturating_add(settings.watch_interval_ms));
                    if let Err(error) = self.store.save_favorite(favorite) {
                        crate::logging::warn(&format!("收藏检查计划更新失败：{error}"));
                    }
                }
            }
        }
        self.settings = settings;
        self.publish();
        Ok(())
    }
}
