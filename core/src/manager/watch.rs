use super::*;

impl Actor {
    pub(super) fn add_favorite(&mut self, input: String) -> Result<()> {
        let repository = crate::source::parse_resource(&input)?.repository()?;
        if self
            .favorites
            .iter()
            .any(|f| f.repository.eq_ignore_ascii_case(&repository))
        {
            return Ok(());
        }
        if self.favorites.len() >= 200 {
            return Err(DownloadError::new(
                ErrorKind::InvalidInput,
                "最多收藏 200 个项目，请先移除不再使用的收藏",
            ));
        }
        let favorite = crate::model::Favorite {
            id: uuid::Uuid::new_v4().to_string(),
            repository,
            latest: None,
            seen: Vec::new(),
            last_checked: None,
            last_success: None,
            next_check: None,
            error: None,
        };
        self.store.save_favorite(&favorite)?;
        self.favorites.push(favorite);
        self.publish();
        Ok(())
    }
    pub(super) fn update_favorite(
        &mut self,
        favorite: crate::model::Favorite,
        notify: bool,
    ) -> Result<()> {
        let entry = self
            .watch_state
            .entry(&favorite.repository)
            .cloned()
            .unwrap_or_default();
        self.update_watch(favorite, entry, notify, None)
    }

    pub(super) fn update_watch(
        &mut self,
        favorite: crate::model::Favorite,
        mut entry: WatchEntry,
        notify: bool,
        full: Option<&crate::catalog::Release>,
    ) -> Result<()> {
        let Some(index) = self.favorites.iter().position(|f| f.id == favorite.id) else {
            return Ok(());
        };
        if let Some(current) = self.watch_state.entry(&favorite.repository) {
            entry.group = current.group.clone();
            entry.tags = current.tags.clone();
            entry.skipped_release_ids = current.skipped_release_ids.clone();
            entry.rule = current.rule.clone();
            entry.acked_release_id = current.acked_release_id.or(entry.acked_release_id);
            entry.notified_release_id = current.notified_release_id.or(entry.notified_release_id);
            if let Some((old, new)) = self.favorites[index]
                .latest
                .as_ref()
                .zip(favorite.latest.as_ref())
                .filter(|(old, new)| old.tag == new.tag)
            {
                if entry.acked_release_id == Some(old.id) {
                    entry.acked_release_id = Some(new.id);
                }
                if entry.notified_release_id == Some(old.id) {
                    entry.notified_release_id = Some(new.id);
                }
                if entry.skipped_release_ids.contains(&old.id)
                    && !entry.skipped_release_ids.contains(&new.id)
                {
                    entry.skipped_release_ids.push(new.id);
                }
            }
        }
        let latest = favorite.latest.as_ref();
        let mut ledger = self
            .store
            .get_json::<crate::update_center::Ledger>("update_ledger")?
            .unwrap_or_default();
        if let Some(latest) = latest {
            if ledger.append(
                &favorite.repository,
                self.favorites[index].latest.as_ref(),
                latest,
                full,
            )? {
                for id in self
                    .store
                    .matching_completed(&favorite.repository, &latest.tag)?
                {
                    ledger.downloaded(&favorite.repository, &latest.tag, &id)?;
                }
            }
            if let Some(event) = ledger.events.iter().find(|event| {
                event.repository.eq_ignore_ascii_case(&favorite.repository)
                    && event.release.tag == latest.tag
            }) {
                if event.seen_at.is_some() {
                    entry.acked_release_id = Some(latest.id);
                }
                if event.skipped && !entry.skipped_release_ids.contains(&latest.id) {
                    entry.skipped_release_ids.push(latest.id);
                }
            }
        }
        let mut notice = None;
        if notify && self.settings.watch_notifications {
            if let Some(latest) = latest.filter(|latest| {
                entry.notified_release_id != Some(latest.id)
                    && entry.acked_release_id != Some(latest.id)
                    && !entry.skipped_release_ids.contains(&latest.id)
            }) {
                entry.notified_release_id = Some(latest.id);
                notice = Some(format!(
                    "项目有新版本：{} · {}",
                    favorite.repository, latest.tag
                ));
            }
        }
        let mut state = self.watch_state.clone();
        state
            .repositories
            .insert(favorite.repository.to_ascii_lowercase(), entry);
        self.store.save_center(Some(&favorite), &state, &ledger)?;
        self.watch_state = state;
        self.favorites[index] = favorite;
        if let Some(message) = notice {
            self.add_notice(NoticeKind::FavoriteUpdated, None, message);
        }
        self.publish();
        Ok(())
    }

    pub(super) fn update_disposition(&mut self, id: u64, action: &str) -> Result<()> {
        let mut ledger = self
            .store
            .get_json::<crate::update_center::Ledger>("update_ledger")?
            .unwrap_or_default();
        ledger.action(id, action)?;
        let event = ledger.event(id)?;
        let repository = event.repository.clone();
        let release_id = event.release.id;
        self.save_disposition(ledger, &repository, release_id, action)
    }

    pub(super) fn skip_release(
        &mut self,
        repository: &str,
        release_id: u64,
        skip: bool,
    ) -> Result<()> {
        let mut ledger = self
            .store
            .get_json::<crate::update_center::Ledger>("update_ledger")?
            .unwrap_or_default();
        ledger.validate()?;
        let action = if skip { "skip" } else { "unskip" };
        if let Some(id) = ledger
            .events
            .iter()
            .find(|event| {
                event.repository.eq_ignore_ascii_case(repository) && event.release.id == release_id
            })
            .map(|event| event.id)
        {
            ledger.action(id, action)?;
        } else if !self.is_latest(repository, release_id) {
            return Err(DownloadError::new(
                ErrorKind::NotFound,
                "项目版本已变化，请刷新后重试",
            ));
        }
        self.save_disposition(ledger, repository, release_id, action)
    }

    fn is_latest(&self, repository: &str, release_id: u64) -> bool {
        self.favorites.iter().any(|favorite| {
            favorite.repository.eq_ignore_ascii_case(repository)
                && favorite
                    .latest
                    .as_ref()
                    .is_some_and(|latest| latest.id == release_id)
        })
    }

    fn save_disposition(
        &mut self,
        ledger: crate::update_center::Ledger,
        repository: &str,
        release_id: u64,
        action: &str,
    ) -> Result<()> {
        let mut state = self.watch_state.clone();
        let entry = state.entry_mut(repository);
        if action == "skip" && !entry.skipped_release_ids.contains(&release_id) {
            entry.skipped_release_ids.push(release_id);
        }
        if action == "unskip" {
            entry.skipped_release_ids.retain(|id| *id != release_id);
        } else if self.is_latest(repository, release_id) {
            entry.acked_release_id = Some(release_id);
        }
        self.store.save_center(None, &state, &ledger)?;
        self.watch_state = state;
        self.publish();
        Ok(())
    }

    pub(super) fn project_labels(
        &mut self,
        repository: &str,
        group: String,
        tags: Vec<String>,
    ) -> Result<()> {
        let (group, tags) = crate::watchlist::labels(group, tags)?;
        if !self
            .favorites
            .iter()
            .any(|favorite| favorite.repository.eq_ignore_ascii_case(repository))
        {
            return Err(DownloadError::new(ErrorKind::NotFound, "收藏项目不存在"));
        }
        let mut state = self.watch_state.clone();
        let entry = state.entry_mut(repository);
        entry.group = group;
        entry.tags = tags;
        self.store.set_json("watch_state", &state)?;
        self.watch_state = state;
        self.publish();
        Ok(())
    }

    pub(super) fn import_watchlist(
        &mut self,
        input: &str,
        directory: &Path,
        policy: &str,
        fingerprint: &str,
    ) -> Result<()> {
        let manifest = crate::watchlist::parse(input)?;
        let preview = crate::watchlist::preview(
            &manifest,
            directory,
            policy,
            &self.favorites,
            &self.watch_state,
            self.settings.watch_auto_download,
        )?;
        if preview.fingerprint != fingerprint {
            return Err(DownloadError::new(
                ErrorKind::InvalidInput,
                "关注清单或项目规则已变化，请重新预览后导入",
            ));
        }
        let mut favorites = self.favorites.clone();
        let mut state = self.watch_state.clone();
        for project in manifest.projects {
            let existing = favorites.iter().any(|favorite| {
                favorite
                    .repository
                    .eq_ignore_ascii_case(&project.repository)
            });
            if existing && policy == "keep" {
                continue;
            }
            if !existing {
                favorites.push(Favorite {
                    id: uuid::Uuid::new_v4().to_string(),
                    repository: project.repository.clone(),
                    latest: None,
                    seen: Vec::new(),
                    last_checked: None,
                    last_success: None,
                    next_check: None,
                    error: None,
                });
            }
            let entry = state.entry_mut(&project.repository);
            entry.group = project.group;
            entry.tags = project.tags;
            entry.rule = WatchRule {
                auto_download_override: Some(project.rule.auto_download),
                download_directory: Some(preview.directory.clone()),
                include_prerelease: project.rule.include_prerelease,
                auto_download: project.rule.auto_download,
                asset_pattern: project.rule.asset_pattern,
                preference: project.rule.preference,
            };
        }
        self.store.save_watchlist(&favorites, &state)?;
        self.favorites = favorites;
        self.watch_state = state;
        self.publish();
        Ok(())
    }

    pub(super) fn ack_watch(&mut self, repository: Option<String>) -> Result<()> {
        let mut changed = false;
        let mut state = self.watch_state.clone();
        let mut ledger = self
            .store
            .get_json::<crate::update_center::Ledger>("update_ledger")?
            .unwrap_or_default();
        for favorite in &self.favorites {
            if repository
                .as_ref()
                .is_some_and(|repo| !favorite.repository.eq_ignore_ascii_case(repo))
            {
                continue;
            }
            let Some(latest) = favorite.latest.as_ref() else {
                continue;
            };
            let entry = state.entry_mut(&favorite.repository);
            if entry.acked_release_id != Some(latest.id) {
                entry.acked_release_id = Some(latest.id);
                changed = true;
            }
            if entry.notified_release_id.is_none() {
                entry.notified_release_id = Some(latest.id);
                changed = true;
            }
        }
        for event in ledger.events.iter_mut().filter(|event| {
            repository
                .as_ref()
                .is_none_or(|repo| repo.eq_ignore_ascii_case(&event.repository))
        }) {
            if event.seen_at.is_none() {
                event.seen_at = Some(now_ms());
                changed = true;
            }
        }
        if changed {
            self.store.save_center(None, &state, &ledger)?;
            self.watch_state = state;
            self.publish();
        }
        Ok(())
    }

    pub(super) fn set_watch_rule(&mut self, repository: &str, mut rule: WatchRule) -> Result<()> {
        crate::watchlist::validate_rule(&crate::watchlist::PortableRule::from(&rule))?;
        if let Some(directory) = &rule.download_directory {
            if !directory.is_absolute() || !directory.is_dir() {
                return Err(DownloadError::new(
                    ErrorKind::InvalidInput,
                    "项目下载目录必须是已存在的绝对目录",
                ));
            }
            rule.download_directory =
                Some(crate::preflight::inspect_directory(directory)?.directory);
        }
        if !self
            .favorites
            .iter()
            .any(|f| f.repository.eq_ignore_ascii_case(repository))
        {
            return Err(DownloadError::new(ErrorKind::NotFound, "收藏项目不存在"));
        }
        let mut state = self.watch_state.clone();
        state.entry_mut(repository).rule = rule;
        self.store.set_json("watch_state", &state)?;
        self.watch_state = state;
        self.publish();
        Ok(())
    }
}
