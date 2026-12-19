use crate::{service::Service, system_actions};
use githubsp_lib::{
    error::{DownloadError, ErrorKind},
    installer::{self, InstallMode, InstalledApp, InstalledMode},
    model::{now_ms, StoreSettings, Task, TaskStatus, Verification},
    source::parse_release_url,
    store_catalog::{find_by_repository, StoreApp},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{
    sync::{watch, Mutex},
    task::spawn_blocking,
};

#[derive(Clone, Default)]
pub struct PendingInstall {
    pub desktop: Option<bool>,
    pub start_menu: Option<bool>,
    pub auto_launch: bool,
    pub expected: Option<String>,
    pub hint: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallJobState {
    pub task_id: String,
    pub app_id: String,
    pub repository: String,
    pub display_name: String,
    pub version_tag: String,
    pub mode: InstallMode,
    pub stage: &'static str,
    pub message: String,
    pub smart_screen_tip: bool,
    pub installer_path: Option<PathBuf>,
    pub executable_path: Option<PathBuf>,
    pub install_dir: Option<PathBuf>,
    pub shortcuts: Vec<PathBuf>,
    pub updated_at: u64,
    pub verification: Verification,
    #[serde(skip)]
    pending: Option<PendingInstall>,
    #[serde(skip)]
    expected: Option<String>,
}

pub fn app_id(app: Option<&StoreApp>, repository: &str) -> String {
    app.map(|a| a.id.clone()).unwrap_or_else(|| {
        let hash = Sha256::digest(repository.to_ascii_lowercase());
        format!("repo-{hash:x}")
    })
}

impl InstallJobState {
    pub fn new(
        task: &Task,
        app: Option<&StoreApp>,
        mode: Option<InstallMode>,
        mut options: PendingInstall,
    ) -> Result<Self, String> {
        let source = parse_release_url(&task.url).map_err(|e| e.to_string())?;
        let repository = format!("{}/{}", source.owner, source.repo);
        let mode = mode
            .or_else(|| installer::detect_local_install_mode(&task.filename))
            .ok_or("不支持此附件格式")?;
        check_mode(Path::new(&task.filename), mode)?;
        options.hint = app.and_then(|a| a.install_strategy.executable_hint.clone());
        Ok(Self {
            task_id: task.id.clone(),
            app_id: app_id(app, &repository),
            display_name: app.map_or(source.repo, |a| a.name.clone()),
            repository,
            version_tag: source.tag,
            mode,
            stage: "downloading",
            message: "正在下载".into(),
            smart_screen_tip: app.map_or(mode == InstallMode::Installer, |a| {
                a.install_strategy.smart_screen_tip
            }),
            installer_path: None,
            executable_path: None,
            install_dir: None,
            shortcuts: Vec::new(),
            updated_at: now_ms(),
            verification: task.verification,
            expected: options
                .expected
                .take()
                .or_else(|| task.details.official_sha256.clone()),
            pending: Some(options),
        })
    }

    fn finished(&self) -> bool {
        matches!(self.stage, "completed" | "failed" | "cancelled")
    }
}

pub struct InstallJobs {
    states: watch::Sender<Vec<InstallJobState>>,
    // installed_apps 是整表写回，需串行化读、文件操作和保存。
    serial: Mutex<()>,
}

impl Default for InstallJobs {
    fn default() -> Self {
        Self {
            states: watch::channel(Vec::new()).0,
            serial: Mutex::new(()),
        }
    }
}

impl InstallJobs {
    pub fn subscribe(&self) -> watch::Receiver<Vec<InstallJobState>> {
        self.states.subscribe()
    }

    pub fn list(&self) -> Vec<InstallJobState> {
        self.states.borrow().clone()
    }

    pub fn publish(&self, job: &InstallJobState) {
        self.states.send_modify(|jobs| {
            jobs.retain(|j| j.task_id != job.task_id);
            jobs.insert(0, job.clone());
            let mut recent = 0;
            jobs.retain(|j| {
                if j.finished() {
                    recent += 1;
                }
                !j.finished() || recent <= 50
            });
        });
    }

    fn update(&self, job: &mut InstallJobState, stage: &'static str, message: impl Into<String>) {
        job.stage = stage;
        job.message = message.into();
        job.updated_at = now_ms();
        self.publish(job);
    }

    pub fn dismiss(&self, id: &str) -> Result<(), String> {
        if self.states.send_if_modified(|jobs| {
            let before = jobs.len();
            jobs.retain(|j| j.task_id != id || !j.finished());
            before != jobs.len()
        }) {
            Ok(())
        } else {
            Err("没有可清除的安装提示".into())
        }
    }
}

pub fn listen(service: &Arc<Service>) -> tokio::task::JoinHandle<()> {
    let mut state = service.state.clone();
    let mut jobs = service.install_jobs.subscribe();
    let mut stop = service.agent_stop.subscribe();
    let weak = Arc::downgrade(service);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = stop.changed() => break,
                result = state.changed() => if result.is_err() { break },
                result = jobs.changed() => if result.is_err() { break },
            }
            let Some(service) = weak.upgrade() else { break };
            let snapshot = state.borrow_and_update().clone();
            let pending: Vec<_> = jobs
                .borrow_and_update()
                .iter()
                .filter(|j| j.pending.is_some())
                .cloned()
                .collect();
            for mut job in pending {
                if *stop.borrow() {
                    return;
                }
                let task = match snapshot
                    .as_ref()
                    .and_then(|s| s.tasks.iter().find(|t| t.id == job.task_id))
                {
                    Some(task) => task.clone(),
                    None => match service.manager.task(job.task_id.clone()).await {
                        Ok(task) => task,
                        Err(e) => {
                            job.pending = None;
                            let stage = if e.kind == githubsp_lib::error::ErrorKind::NotFound {
                                "cancelled"
                            } else {
                                "failed"
                            };
                            service.install_jobs.update(&mut job, stage, e.to_string());
                            continue;
                        }
                    },
                };
                job.verification = task.verification;
                match task.status {
                    TaskStatus::Completed => {
                        let _guard = service.install_jobs.serial.lock().await;
                        if *stop.borrow() {
                            return;
                        }
                        let _ = service.finish_install(job, task).await;
                    }
                    TaskStatus::Failed | TaskStatus::Cancelled => {
                        job.pending = None;
                        if task.status == TaskStatus::Failed {
                            service.install_jobs.update(
                                &mut job,
                                "failed",
                                task.error.unwrap_or_else(|| "下载失败".into()),
                            );
                        } else {
                            service
                                .install_jobs
                                .update(&mut job, "cancelled", "下载已取消");
                        }
                    }
                    TaskStatus::Verifying if job.stage != "verifying" => service
                        .install_jobs
                        .update(&mut job, "verifying", "正在校验下载文件"),
                    _ => (),
                }
            }
        }
    })
}

pub fn check_mode(path: &Path, mode: InstallMode) -> Result<(), String> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match (mode, ext.as_str()) {
        (InstallMode::Installer, "exe" | "msi" | "msix" | "appinstaller")
        | (InstallMode::PortableExe, "exe")
        | (InstallMode::PortableZip, "zip") => Ok(()),
        _ => Err("附件格式与安装模式不匹配".into()),
    }
}

fn verify(
    task: &Task,
    mode: InstallMode,
    companion: Option<&str>,
) -> githubsp_lib::error::Result<(PathBuf, File, String)> {
    let invalid = |msg| DownloadError::new(ErrorKind::InvalidInput, msg);
    if task.status != TaskStatus::Completed || task.verification == Verification::Pending {
        return Err(invalid("下载或校验尚未完成"));
    }
    let failed = || DownloadError::new(ErrorKind::Integrity, "SHA-256 校验未通过，拒绝安装");
    if task.verification == Verification::Failed {
        return Err(failed());
    }
    let path = task
        .final_path
        .as_deref()
        .ok_or_else(|| invalid("下载文件路径缺失"))?;
    let actual = dunce::canonicalize(path)?;
    let dir = dunce::canonicalize(&task.directory)?;
    if actual.parent() != Some(&dir) || !actual.is_file() || actual.file_name() != path.file_name()
    {
        return Err(invalid("下载文件已移动或发生重定向"));
    }
    check_mode(&actual, mode).map_err(|msg| DownloadError::new(ErrorKind::InvalidInput, msg))?;
    // 直到解压、复制或交给系统前都不允许改写、删除已校验的文件。
    let mut file = File::options()
        .read(true)
        .share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ)
        .open(&actual)?;
    let mut hash = Sha256::new();
    let size = std::io::copy(&mut file, &mut hash)?;
    let digest = format!("{:x}", hash.finalize());
    let expected = [
        task.details.sha256.as_deref(),
        task.details.official_sha256.as_deref(),
        companion,
    ];
    if size == 0
        || task.total.is_some_and(|n| n != size)
        || (task.verification == Verification::Verified && expected.iter().all(Option::is_none))
        || expected
            .into_iter()
            .flatten()
            .any(|s| !s.eq_ignore_ascii_case(&digest))
    {
        return Err(failed());
    }
    Ok((actual, file, digest))
}

fn shortcuts(
    job: &mut InstallJobState,
    settings: &StoreSettings,
    options: &PendingInstall,
) -> Vec<String> {
    let mut warnings = Vec::new();
    let Some(exe) = &job.executable_path else {
        return warnings;
    };
    let name =
        if githubsp_lib::source::validate_filename(&format!("{}.lnk", job.display_name)).is_ok() {
            &job.display_name
        } else {
            &job.app_id
        };
    for (enabled, folder) in [
        (
            options.desktop.unwrap_or(settings.create_desktop_shortcut),
            system_actions::user_desktop_dir as fn() -> Option<PathBuf>,
        ),
        (
            options
                .start_menu
                .unwrap_or(settings.create_start_menu_shortcut),
            system_actions::user_start_menu_programs_dir as fn() -> Option<PathBuf>,
        ),
    ] {
        if !enabled {
            continue;
        }
        let Some(dir) = folder() else {
            warnings.push("无法读取快捷方式目录".into());
            continue;
        };
        let filename = format!("{name}.lnk");
        let Some(link) = (0..100)
            .map(|i| dir.join(githubsp_lib::files::collision_name(&filename, i)))
            .find(|p| !p.exists())
        else {
            warnings.push("快捷方式同名文件过多".into());
            continue;
        };
        match system_actions::create_shortcut(exe, &link, exe.parent().unwrap(), &job.display_name)
        {
            Ok(()) => job.shortcuts.push(link),
            Err(e) => warnings.push(e),
        }
    }
    warnings
}

impl Service {
    pub fn store_settings(&self) -> StoreSettings {
        self.state
            .borrow()
            .as_ref()
            .map(|s| s.settings.store.clone())
            .unwrap_or_default()
    }

    pub fn install_root(&self) -> PathBuf {
        self.store_settings()
            .install_root
            .unwrap_or_else(|| self.default_install_root.clone())
    }

    pub async fn install_completed(
        &self,
        id: String,
        mode: Option<InstallMode>,
        options: PendingInstall,
    ) -> Result<InstallJobState, String> {
        let _guard = self.install_jobs.serial.lock().await;
        if self
            .install_jobs
            .states
            .borrow()
            .iter()
            .any(|j| j.task_id == id && !j.finished())
        {
            return Err("该任务已在安装流程中".into());
        }
        let task = self.manager.task(id).await.map_err(|e| e.to_string())?;
        if task.status != TaskStatus::Completed {
            return Err("下载尚未完成".into());
        }
        let repo = parse_release_url(&task.url).map_err(|e| e.to_string())?;
        let index = self.store_catalog.load_cached_or_bundled().index;
        let app = find_by_repository(&index, &format!("{}/{}", repo.owner, repo.repo));
        let job = InstallJobState::new(&task, app, mode, options)?;
        self.finish_install(job, task).await
    }

    pub async fn launch_installer(&self, id: String) -> Result<InstallJobState, String> {
        let _guard = self.install_jobs.serial.lock().await;
        let mut job = self
            .install_jobs
            .list()
            .into_iter()
            .find(|j| {
                j.task_id == id && j.mode == InstallMode::Installer && j.stage == "ready_to_launch"
            })
            .ok_or("安装程序尚未就绪")?;
        let task = self.manager.task(id).await.map_err(|e| {
            self.install_jobs.update(&mut job, "failed", e.to_string());
            e.to_string()
        })?;
        job.pending = Some(PendingInstall {
            auto_launch: true,
            ..Default::default()
        });
        self.finish_install(job, task).await
    }

    async fn finish_install(
        &self,
        mut job: InstallJobState,
        task: Task,
    ) -> Result<InstallJobState, String> {
        let options = job.pending.take().ok_or("缺少安装意图")?;
        self.install_jobs
            .update(&mut job, "verifying", "正在核对 SHA-256");
        if let Err(error) = self.apply_install(&mut job, task, options).await {
            self.install_jobs.update(&mut job, "failed", error.clone());
            return Err(error);
        }
        Ok(job)
    }

    async fn apply_install(
        &self,
        job: &mut InstallJobState,
        task: Task,
        options: PendingInstall,
    ) -> Result<(), String> {
        let mode = job.mode;
        let expected = job.expected.clone();
        let (source, file, digest) =
            spawn_blocking(move || verify(&task, mode, expected.as_deref()))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| {
                    if e.kind == ErrorKind::Integrity {
                        job.verification = Verification::Failed;
                    }
                    e.to_string()
                })?;
        if *self.agent_stop.borrow() {
            return Err("应用正在退出，安装已停止".into());
        }
        if job.expected.is_some() && job.installer_path.is_none() {
            job.verification = Verification::Verified;
        }
        if mode == InstallMode::Installer {
            if job.installer_path.as_ref().is_some_and(|p| p != &source) {
                return Err("安装程序路径已更改".into());
            }
            job.installer_path = Some(source.clone());
            if !options.auto_launch {
                job.expected = Some(digest);
                self.install_jobs.update(
                    job,
                    "ready_to_launch",
                    "安装程序已就绪，请确认来源后启动安装向导",
                );
                return Ok(());
            }
        }
        let mut apps = self
            .manager
            .installed_apps()
            .await
            .map_err(|e| e.to_string())?;
        let root = self.install_root();
        if !root.is_absolute() {
            return Err("安装目录必须是绝对路径".into());
        }
        if mode == InstallMode::Installer
            && apps
                .iter()
                .any(|a| a.app_id == job.app_id && a.mode != InstalledMode::InstallerLaunched)
        {
            job.app_id = format!("installer-{}", job.app_id);
        }
        let old = apps
            .iter()
            .position(|a| a.app_id == job.app_id)
            .map(|i| apps.remove(i));
        let mut previous_versions = Vec::new();
        let mut old_links = Vec::new();
        if let Some(app) = &old {
            if !app.repository.eq_ignore_ascii_case(&job.repository) {
                return Err("软件标识已由其他仓库使用".into());
            }
            if let Some(dir) = &app.install_dir {
                if dir.try_exists().map_err(|e| e.to_string())? {
                    previous_versions.push(
                        installer::managed_install_dir(&root, app).map_err(|e| e.to_string())?,
                    );
                }
                previous_versions.extend_from_slice(&app.previous_versions);
                old_links.clone_from(&app.shortcuts);
            }
        }
        self.install_jobs.update(
            job,
            "installing",
            if mode == InstallMode::Installer {
                "正在启动安装向导"
            } else {
                "正在安装便携版"
            },
        );
        let settings = self.store_settings();
        let mut next = job.clone();
        let (updated, mut warnings) = spawn_blocking(move || {
            let _file = file;
            if mode == InstallMode::Installer {
                system_actions::launch_file(&source)?;
                return Ok::<_, String>((next, Vec::new()));
            }
            let tag = installer::portable_install_tag(&root, &next.app_id, &next.version_tag)
                .map_err(|e| e.to_string())?;
            let install = if mode == InstallMode::PortableZip {
                installer::install_portable_zip
            } else {
                installer::install_portable_exe
            };
            let output = install(&source, &root, &next.app_id, &tag, options.hint.as_deref())
                .map_err(|e| e.to_string())?;
            next.install_dir = Some(output.install_dir);
            next.executable_path = Some(output.executable_path);
            let warnings = shortcuts(&mut next, &settings, &options);
            Ok((next, warnings))
        })
        .await
        .map_err(|e| e.to_string())??;
        *job = updated;
        previous_versions.retain(|p| Some(p) != job.install_dir.as_ref());
        old_links.retain(|p| !job.shortcuts.contains(p));
        let now = now_ms();
        let app = InstalledApp {
            app_id: job.app_id.clone(),
            repository: job.repository.clone(),
            display_name: job.display_name.clone(),
            version_tag: job.version_tag.clone(),
            mode: match mode {
                InstallMode::Installer => InstalledMode::InstallerLaunched,
                InstallMode::PortableZip => InstalledMode::ManagedPortable,
                InstallMode::PortableExe => InstalledMode::ManagedSingleExe,
            },
            install_dir: job.install_dir.clone(),
            executable_path: job.executable_path.clone(),
            installer_path: job.installer_path.clone(),
            shortcuts: job.shortcuts.clone(),
            installed_at: old.map_or(now, |a| a.installed_at),
            updated_at: now,
            source_task_id: Some(job.task_id.clone()),
            verification: job.verification,
            previous_versions,
        };
        apps.push(app);
        if let Err(error) = self.manager.save_installed_apps(apps).await {
            let _ = system_actions::remove_shortcuts(&job.shortcuts);
            return Err(format!("保存安装记录失败，请检查安装结果：{error}"));
        }
        warnings.extend(system_actions::remove_shortcuts(&old_links));
        let mut message = if mode == InstallMode::Installer {
            "安装向导已启动"
        } else {
            "便携版安装完成"
        }
        .to_owned();
        for warning in warnings {
            message.push_str(&format!("；{warning}"));
        }
        self.install_jobs.update(job, "completed", message);
        Ok(())
    }

    pub async fn open_installed(&self, id: String, launch: bool) -> Result<(), String> {
        let _guard = self.install_jobs.serial.lock().await;
        let app = self
            .manager
            .installed_apps()
            .await
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|a| a.app_id == id)
            .ok_or("未找到软件")?;
        let root = self.install_root();
        spawn_blocking(move || {
            let dir = installer::managed_install_dir(&root, &app).map_err(|e| e.to_string())?;
            if !launch {
                return system_actions::open_directory(&dir);
            }
            let path = app.executable_path.ok_or("缺少主程序")?;
            let exe = installer::validate_managed_path(&dir, &path).map_err(|e| e.to_string())?;
            check_mode(&exe, InstallMode::PortableExe)?;
            system_actions::launch_file(&exe)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    pub async fn uninstall(&self, id: String) -> Result<Vec<String>, String> {
        let _guard = self.install_jobs.serial.lock().await;
        let mut apps = self
            .manager
            .installed_apps()
            .await
            .map_err(|e| e.to_string())?;
        let index = apps
            .iter()
            .position(|a| a.app_id == id)
            .ok_or("未找到软件")?;
        let app = apps.remove(index);
        let root = self.install_root();
        let warnings = spawn_blocking(move || {
            installer::uninstall_managed_files(&root, &app)
                .map(|paths| system_actions::remove_shortcuts(&paths))
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())??;
        self.manager
            .save_installed_apps(apps)
            .await
            .map_err(|e| e.to_string())?;
        Ok(warnings)
    }
}
