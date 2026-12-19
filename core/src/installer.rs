use crate::{
    catalog::{Asset, Release},
    error::{DownloadError, ErrorKind, Result},
    model::Verification,
    selection::{recommend, AssetPreference},
    source::validate_filename,
    store_catalog::{valid_id, InstallStrategy, StoreApp},
    zip_extract::extract_zip_safely,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InstallMode {
    Installer,
    PortableZip,
    PortableExe,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InstalledMode {
    InstallerLaunched,
    ManagedPortable,
    ManagedSingleExe,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    pub name: String,
    pub vram_mb: Option<u64>,
    pub vendor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostHardware {
    pub arch: String,
    pub memory_gb: u64,
    pub gpus: Vec<GpuInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InstalledApp {
    pub app_id: String,
    pub repository: String,
    pub display_name: String,
    pub mode: InstalledMode,
    pub version_tag: String,
    pub install_dir: Option<PathBuf>,
    pub executable_path: Option<PathBuf>,
    pub installer_path: Option<PathBuf>,
    pub shortcuts: Vec<PathBuf>,
    pub installed_at: u64,
    pub updated_at: u64,
    pub source_task_id: Option<String>,
    pub verification: Verification,
    pub previous_versions: Vec<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallResolution {
    pub asset: Asset,
    pub mode: InstallMode,
    pub reason: String,
    pub smart_screen_tip: bool,
    pub hardware_note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortableInstallOutput {
    pub install_dir: PathBuf,
    pub executable_path: PathBuf,
    pub files_extracted: usize,
    pub total_bytes: u64,
}

impl Default for HostHardware {
    fn default() -> Self {
        Self {
            arch: match std::env::consts::ARCH {
                "aarch64" => "arm64",
                "x86_64" => "x64",
                other => other,
            }
            .into(),
            memory_gb: 0,
            gpus: Vec::new(),
        }
    }
}
impl HostHardware {
    #[cfg(not(windows))]
    pub fn detect() -> Self {
        Self::default()
    }

    #[cfg(windows)]
    pub fn detect() -> Self {
        use windows_sys::Win32::{
            Graphics::Gdi::{
                EnumDisplayDevicesW, DISPLAY_DEVICEW, DISPLAY_DEVICE_MIRRORING_DRIVER,
            },
            System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        };
        let mut host = Self::default();
        let mut memory = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // 两个系统调用只写入已按结构大小初始化的本地缓冲区。
        if unsafe { GlobalMemoryStatusEx(&mut memory) } != 0 {
            host.memory_gb = memory.ullTotalPhys.div_ceil(1 << 30);
        }
        for i in 0..64 {
            let mut dev = DISPLAY_DEVICEW {
                cb: size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            if unsafe { EnumDisplayDevicesW(std::ptr::null(), i, &mut dev, 0) } == 0 {
                break;
            }
            if dev.StateFlags & DISPLAY_DEVICE_MIRRORING_DRIVER != 0 {
                continue;
            }
            let name = String::from_utf16_lossy(&dev.DeviceString)
                .trim_end_matches('\0')
                .to_owned();
            if name.is_empty() || host.gpus.iter().any(|g| g.name == name) {
                continue;
            }
            let vendor = ["NVIDIA", "AMD", "Intel"]
                .into_iter()
                .find(|s| name.to_ascii_lowercase().contains(&s.to_ascii_lowercase()))
                .unwrap_or("unknown");
            host.gpus.push(GpuInfo {
                name,
                vendor: vendor.into(),
                vram_mb: None,
            });
        }
        host
    }

    fn nvidia(&self) -> bool {
        self.gpus.iter().any(|g| {
            g.vendor.eq_ignore_ascii_case("nvidia")
                || g.name.to_ascii_lowercase().contains("nvidia")
        })
    }
    fn note(&self, hint: &str) -> Option<String> {
        let message = match hint {
            "optional_gpu" => "显卡加速可选，请核对显卡型号和驱动兼容性。",
            "recommended_vram_8g" => "较大的本地模型建议至少 8 GB 显存，显存不足时可先试小模型。",
            _ => return None,
        };
        let memory = if self.memory_gb == 0 {
            "系统内存未知".into()
        } else {
            format!("系统内存 {} GB", self.memory_gb)
        };
        let gpu = self.gpus.iter().max_by_key(|g| g.vram_mb).map_or_else(
            || "未检测到显卡".into(),
            |g| {
                let vram = g
                    .vram_mb
                    .map_or_else(|| "显存未知".into(), |v| format!("显存 {v} MB"));
                format!("{}（{vram}）", g.name)
            },
        );
        Some(format!("{memory}，{gpu}。{message}"))
    }
}

// gpuHint 属于应用，单独传入安装策略时不推断硬件要求。
pub trait InstallPolicy {
    fn strategy(&self) -> &InstallStrategy;
    fn gpu_hint(&self) -> &str {
        "none"
    }
}
impl InstallPolicy for StoreApp {
    fn strategy(&self) -> &InstallStrategy {
        &self.install_strategy
    }
    fn gpu_hint(&self) -> &str {
        &self.gpu_hint
    }
}
impl InstallPolicy for InstallStrategy {
    fn strategy(&self) -> &InstallStrategy {
        self
    }
}

fn invalid(message: &str) -> DownloadError {
    DownloadError::new(ErrorKind::InvalidInput, message)
}

pub fn detect_local_install_mode(filename: &str) -> Option<InstallMode> {
    let name = filename.to_ascii_lowercase();
    match name.rsplit_once('.')?.1 {
        "msi" | "msix" => Some(InstallMode::Installer),
        "zip" => Some(InstallMode::PortableZip),
        "exe" if name.contains("portable") => Some(InstallMode::PortableExe),
        "exe" => Some(InstallMode::Installer),
        _ => None,
    }
}

pub fn resolve_install_asset(
    release: &Release,
    policy: Option<&dyn InstallPolicy>,
    host: &HostHardware,
    mode_override: Option<InstallMode>,
) -> Result<InstallResolution> {
    let strategy = policy.map(InstallPolicy::strategy);
    let requested = mode_override.or_else(|| strategy.map(|s| s.preferred_mode));
    let mode = requested.unwrap_or(InstallMode::Installer);
    let arch = host.arch.as_str();
    if !matches!(arch, "x64" | "arm64") {
        return Err(invalid("未知 Windows 架构，请手动选择附件"));
    }
    let resolve = |asset: &Asset, mode, reason: String| InstallResolution {
        asset: asset.clone(),
        mode,
        reason,
        smart_screen_tip: strategy.is_some_and(|s| s.smart_screen_tip),
        hardware_note: policy.and_then(|p| host.note(p.gpu_hint())),
    };
    let manual = || invalid("无法唯一确定可用的 Windows 附件，请手动选择");
    let preference = AssetPreference {
        architecture: arch.into(),
        package: if mode == InstallMode::Installer {
            "installer"
        } else {
            "portable"
        }
        .into(),
        ..Default::default()
    };
    let usable = |asset: &Asset| {
        asset.size > 0 && (host.nvidia() || !asset.name.to_ascii_lowercase().contains("cuda"))
    };
    if let Some(s) = strategy {
        let p = &s.asset_patterns;
        let primary = match (arch, mode) {
            ("arm64", InstallMode::Installer) => &p.installer_arm64,
            ("arm64", _) => &p.portable_arm64,
            (_, InstallMode::Installer) => &p.installer_x64,
            _ => &p.portable_x64,
        };
        let gpu = arch == "x64" && host.nvidia();
        let patterns = [
            (gpu.then_some(&p.gpu_cuda_x64), "NVIDIA CUDA"),
            ((arch == "x64").then_some(&p.cpu_x64), "CPU"),
            (Some(primary), "商店"),
        ];
        for (pattern, label) in patterns {
            let Some(pattern) = pattern.and_then(|p| p.as_deref()) else {
                continue;
            };
            let lower = pattern.to_ascii_lowercase();
            if !match mode {
                InstallMode::Installer => lower.ends_with(".exe") || lower.ends_with(".msi"),
                InstallMode::PortableZip => lower.ends_with(".zip"),
                InstallMode::PortableExe => lower.ends_with(".exe"),
            } {
                continue;
            }
            let result = recommend(release, None, Some(pattern))?;
            let mut hits = release
                .assets
                .iter()
                .zip(result.candidates)
                .filter(|(a, c)| {
                    c.eligible
                        && usable(a)
                        && crate::selection::distribution_mismatch(&a.name, &preference, true)
                            .is_none()
                });
            if let Some((asset, _)) = hits.next() {
                if hits.next().is_some() {
                    return Err(manual());
                }
                return Ok(resolve(
                    asset,
                    mode,
                    format!("唯一命中 {label} 的 {arch} 文件名规则"),
                ));
            }
        }
    }
    let mut preference = preference;
    loop {
        let result = recommend(release, Some(&preference), None)?;
        let mut hits = release
            .assets
            .iter()
            .zip(result.candidates)
            .filter_map(|(asset, c)| {
                let detected = detect_local_install_mode(&asset.name)?;
                (c.eligible && usable(asset) && requested.is_none_or(|m| m == detected))
                    .then_some((asset, detected, c.reason))
            });
        if let Some((asset, detected, reason)) = hits.next() {
            if hits.next().is_some() {
                return Err(manual());
            }
            return Ok(resolve(asset, detected, reason));
        }
        if requested.is_some() || preference.package == "portable" {
            return Err(manual());
        }
        preference.package = "portable".into();
    }
}

fn check_id(id: &str) -> Result<()> {
    if !valid_id(id) {
        return Err(invalid("无效的软件标识"));
    }
    validate_filename(id)
}
fn safe_tag(tag: &str) -> Result<String> {
    if tag
        .split(['/', '\\'])
        .any(|p| p.is_empty() || matches!(p, "." | ".."))
        || tag.contains(['\\', ':'])
        || tag.chars().any(char::is_control)
    {
        return Err(invalid("版本标签包含不安全的路径"));
    }
    let name = tag.replace(['/', '<', '>', '"', '|', '?', '*'], "_");
    validate_filename(&name)?;
    Ok(name)
}

pub fn validate_managed_path(install_root: &Path, target: &Path) -> Result<PathBuf> {
    let root = dunce::canonicalize(install_root)?;
    let path = dunce::canonicalize(target)?;
    if !root.is_dir() || path == root || !path.starts_with(&root) {
        return Err(invalid("目标超出托管安装目录"));
    }
    Ok(path)
}

/// 重装时保留原目录，底层发布仍拒绝覆盖任何已有文件。
pub fn portable_install_tag(root: &Path, id: &str, tag: &str) -> Result<String> {
    check_id(id)?;
    let name = safe_tag(tag)?;
    if root.join(id).join(&name).try_exists()? {
        Ok(format!("reinstall-{}", uuid::Uuid::new_v4()))
    } else {
        Ok(name)
    }
}

fn prepare(install_root: &Path, id: &str, tag: &str) -> Result<(tempfile::TempDir, PathBuf)> {
    check_id(id)?;
    let tag = safe_tag(tag)?;
    fs::create_dir_all(install_root)?;
    let root = dunce::canonicalize(install_root)?;
    let app = root.join(id);
    match fs::create_dir(&app) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.into()),
        _ => (),
    }
    if validate_managed_path(&root, &app)? != app {
        return Err(invalid("安装目录不能重定向"));
    }
    let target = app.join(tag);
    if target.try_exists()? {
        return Err(invalid("该版本目录已存在，请先检查原有文件"));
    }
    Ok((tempfile::tempdir_in(app)?, target))
}

fn main_exe(base: &Path, hint: Option<&str>, id: &str) -> Result<PathBuf> {
    let mut dirs = vec![PathBuf::new()];
    let mut candidates = Vec::new();
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(base.join(&dir))? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let path = dir.join(entry.file_name());
            if kind.is_dir() {
                dirs.push(path);
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if !kind.is_file()
                || !name.ends_with(".exe")
                || [
                    "unins",
                    "crashpad",
                    "elevate",
                    "vc_redist",
                    "setup",
                    "update",
                    "uninstall",
                    "helper",
                    "crashreport",
                ]
                .iter()
                .any(|s| name.starts_with(s))
            {
                continue;
            }
            let exact = hint.is_some_and(|s| name.eq_ignore_ascii_case(s));
            let similar =
                name.trim_end_matches(".exe").replace([' ', '-', '_'], "") == id.replace('-', "");
            candidates.push((!exact, path.components().count(), !similar, path));
        }
    }
    candidates
        .into_iter()
        .min()
        .map(|(_, _, _, path)| path)
        .ok_or_else(|| invalid("便携包内找不到可用的主程序 .exe"))
}

pub fn install_portable_zip(
    archive: &Path,
    install_root: &Path,
    app_id: &str,
    version_tag: &str,
    executable_hint: Option<&str>,
) -> Result<PortableInstallOutput> {
    let (stage, install_dir) = prepare(install_root, app_id, version_tag)?;
    let base = stage.path().join("files");
    let report = extract_zip_safely(archive, &base, Default::default())?;
    let exe = main_exe(&base, executable_hint, app_id)?;
    fs::rename(base, &install_dir)?;
    Ok(PortableInstallOutput {
        executable_path: install_dir.join(exe),
        install_dir,
        files_extracted: report.files_extracted,
        total_bytes: report.total_bytes,
    })
}

pub fn install_portable_exe(
    source_file: &Path,
    install_root: &Path,
    app_id: &str,
    version_tag: &str,
    preferred_name: Option<&str>,
) -> Result<PortableInstallOutput> {
    let name = preferred_name
        .or_else(|| source_file.file_name()?.to_str())
        .ok_or_else(|| invalid("无效的主程序文件名"))?;
    validate_filename(name)?;
    if !name.to_ascii_lowercase().ends_with(".exe")
        || !source_file.is_file()
        || !source_file
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
    {
        return Err(invalid("请选择单文件 EXE 程序"));
    }
    let (stage, install_dir) = prepare(install_root, app_id, version_tag)?;
    let total_bytes = fs::copy(source_file, stage.path().join(name))?;
    fs::rename(stage.path(), &install_dir)?;
    Ok(PortableInstallOutput {
        executable_path: install_dir.join(name),
        install_dir,
        files_extracted: 1,
        total_bytes,
    })
}

pub fn managed_install_dir(install_root: &Path, app: &InstalledApp) -> Result<PathBuf> {
    if app.mode == InstalledMode::InstallerLaunched {
        return Err(invalid("请通过系统卸载安装版软件"));
    }
    check_id(&app.app_id)?;
    let root = dunce::canonicalize(install_root)?;
    let dir = app
        .install_dir
        .as_deref()
        .ok_or_else(|| invalid("缺少托管安装目录"))?;
    let path = validate_managed_path(&root, dir)?;
    let parent = root.join(&app.app_id);
    let isolated = path
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix("reinstall-"))
        .is_some_and(|s| uuid::Uuid::parse_str(s).is_ok_and(|v| v.to_string() == s));
    if path != dir
        || path.parent() != Some(&parent)
        || (!isolated && path != parent.join(safe_tag(&app.version_tag)?))
        || !path.is_dir()
    {
        return Err(invalid("安装目录与软件或版本不一致"));
    }
    Ok(path)
}

pub fn uninstall_managed_files(install_root: &Path, app: &InstalledApp) -> Result<Vec<PathBuf>> {
    let path = managed_install_dir(install_root, app)?;
    let mut previous = Vec::new();
    for dir in &app.previous_versions {
        if dir.try_exists()? {
            let old = validate_managed_path(install_root, dir)?;
            if old != *dir || old.parent() != path.parent() || old == path || !old.is_dir() {
                return Err(invalid("旧版本目录与软件不一致"));
            }
            previous.push(old);
        }
    }
    for old in previous {
        fs::remove_dir_all(old)?;
    }
    fs::remove_dir_all(path)?;
    Ok(app.shortcuts.clone())
}

#[cfg(test)]
pub(crate) mod tests;
