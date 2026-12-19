use std::{
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::atomic::{AtomicU32, Ordering},
};
use windows_sys::Win32::System::{
    DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
        IsClipboardFormatAvailable, OpenClipboard, SetClipboardData,
    },
    Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE},
};

const CF_UNICODETEXT: u32 = 13;

/// 本应用最近一次写入剪贴板后的序号；识别链接时跳过自己复制的内容。
static OWN_SEQUENCE: AtomicU32 = AtomicU32::new(0);

struct OpenedClipboard;
impl Drop for OpenedClipboard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

/// 剪贴板内容每次变化都会递增；不打开剪贴板，开销很小。
pub fn clipboard_sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

/// 当前剪贴板内容是否由本应用写入。
pub fn clipboard_is_own(sequence: u32) -> bool {
    sequence != 0 && OWN_SEQUENCE.load(Ordering::Acquire) == sequence
}

struct LockedGlobal(windows_sys::Win32::Foundation::HGLOBAL);
impl Drop for LockedGlobal {
    fn drop(&mut self) {
        unsafe {
            GlobalUnlock(self.0);
        }
    }
}

pub enum ClipboardRead {
    Busy,
    Empty,
    Text(String, u32),
}

pub fn read_text(limit: usize) -> ClipboardRead {
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return ClipboardRead::Busy;
        }
        let _clipboard = OpenedClipboard;
        if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
            return ClipboardRead::Empty;
        }
        let memory = GetClipboardData(CF_UNICODETEXT);
        if memory.is_null() {
            return ClipboardRead::Empty;
        }
        let units = GlobalSize(memory) / 2;
        let pointer = GlobalLock(memory).cast::<u16>();
        if pointer.is_null() {
            return ClipboardRead::Empty;
        }
        let _locked = LockedGlobal(memory);
        let scan = units.min(limit.saturating_add(1));
        let data = std::slice::from_raw_parts(pointer, scan);
        let length = data.iter().position(|&c| c == 0).unwrap_or(scan);
        if length > limit {
            ClipboardRead::Empty
        } else {
            ClipboardRead::Text(
                String::from_utf16_lossy(&data[..length]),
                clipboard_sequence(),
            )
        }
    }
}

pub fn copy(text: &str, owner: windows_sys::Win32::Foundation::HWND) -> Result<(), String> {
    if text.contains('\0') {
        return Err("链接包含无效字符".into());
    }
    let content: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    unsafe {
        if OpenClipboard(owner) == 0 {
            return Err("无法访问剪贴板，请稍后重试".into());
        }
        let _clipboard = OpenedClipboard;
        let size = content.len().checked_mul(2).ok_or("剪贴板内容过长")?;
        let memory = GlobalAlloc(GMEM_MOVEABLE, size);
        if memory.is_null() {
            return Err("剪贴板分配内存失败".into());
        }
        let pointer = GlobalLock(memory);
        if pointer.is_null() {
            windows_sys::Win32::Foundation::GlobalFree(memory);
            return Err("无法写入剪贴板".into());
        }
        std::ptr::copy_nonoverlapping(content.as_ptr(), pointer.cast::<u16>(), content.len());
        GlobalUnlock(memory);
        if EmptyClipboard() == 0 || SetClipboardData(CF_UNICODETEXT, memory).is_null() {
            windows_sys::Win32::Foundation::GlobalFree(memory);
            return Err("复制链接失败，请重试".into());
        }
        OWN_SEQUENCE.store(clipboard_sequence(), Ordering::Release);
        // 成功后内存归系统剪贴板管理，不再释放。
    }
    Ok(())
}

pub fn open_directory(path: &Path) -> Result<(), String> {
    let path = dunce::canonicalize(path).map_err(|e| format!("无法访问保存目录：{e}"))?;
    if !path.is_dir() {
        return Err("保存位置不是目录".into());
    }
    shell_open(path.as_os_str(), "explore")
}

pub fn open_link(link: &str) -> Result<(), String> {
    let url = githubsp_lib::updates::validate_update_link(link)?;
    shell_open(std::ffi::OsStr::new(url.as_str()), "open")
}

struct Sta;
impl Drop for Sta {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::System::Com::CoUninitialize() }
    }
}

fn init_com() -> Result<Option<Sta>, String> {
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    const RPC_E_CHANGED_MODE: i32 = 0x8001_0106_u32 as i32;
    let hr = unsafe {
        CoInitializeEx(
            null_mut(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        )
    };
    match hr {
        0 | 1 => Ok(Some(Sta)),
        RPC_E_CHANGED_MODE => Ok(None),
        _ => Err(format!("无法初始化系统外壳，错误代码 {hr:#x}")),
    }
}

fn shell_open(target: &std::ffi::OsStr, verb: &str) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    let _sta = init_com()?;
    let target: Vec<u16> = target.encode_wide().chain(Some(0)).collect();
    let open: Vec<u16> = verb.encode_utf16().chain(Some(0)).collect();
    let result = unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(
            null_mut(),
            open.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        )
    } as isize;
    if result <= 32 {
        Err(format!("无法打开目标，Windows 错误代码 {result}"))
    } else {
        Ok(())
    }
}

pub fn default_install_root() -> Result<PathBuf, String> {
    crate::platform::known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_LocalAppData)
        .map(|dir| dir.join("GitHubSP").join("Apps"))
}

pub fn user_desktop_dir() -> Option<PathBuf> {
    crate::platform::known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_Desktop).ok()
}

pub fn user_start_menu_programs_dir() -> Option<PathBuf> {
    crate::platform::known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_Programs).ok()
}

#[cfg(test)]
thread_local! {
    static TEST_DESKTOP: tempfile::TempDir = tempfile::tempdir().unwrap();
}

fn checked_shortcut(path: &Path) -> Result<PathBuf, String> {
    let invalid = "快捷方式必须是当前用户桌面或开始菜单中的 .lnk 文件";
    let name = path.file_name().and_then(|n| n.to_str()).ok_or(invalid)?;
    githubsp_lib::source::validate_filename(name).map_err(|e| e.to_string())?;
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
    {
        return Err(invalid.into());
    }
    let parent = dunce::canonicalize(path.parent().ok_or(invalid)?).map_err(|e| e.to_string())?;
    #[cfg(test)]
    if TEST_DESKTOP.with(|dir| dunce::canonicalize(dir.path()).is_ok_and(|d| d == parent)) {
        return Ok(parent.join(name));
    }
    if ![user_desktop_dir(), user_start_menu_programs_dir()]
        .into_iter()
        .flatten()
        .any(|d| dunce::canonicalize(d).is_ok_and(|d| d == parent))
    {
        return Err(invalid.into());
    }
    Ok(parent.join(name))
}

pub fn create_shortcut(
    target_exe: &Path,
    shortcut_path: &Path,
    working_dir: &Path,
    description: &str,
) -> Result<(), String> {
    use windows::{
        core::{Interface, HSTRING},
        Win32::{
            System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER},
            UI::Shell::{IShellLinkW, ShellLink},
        },
    };
    let path = checked_shortcut(shortcut_path)?;
    if !target_exe.is_file()
        || !target_exe
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
        || !working_dir.is_dir()
        || description.contains('\0')
    {
        return Err("快捷方式目标无效".into());
    }
    let _sta = init_com()?;
    // 在同一目录保存后无覆盖发布，避免 Shell 直接改写已有文件或同名链接。
    let temp = tempfile::Builder::new()
        .suffix(".lnk")
        .tempfile_in(path.parent().ok_or("快捷方式目录无效")?)
        .map_err(|e| e.to_string())?
        .into_temp_path();
    let save = || -> windows::core::Result<()> {
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(target_exe))?;
            link.SetWorkingDirectory(&HSTRING::from(working_dir))?;
            link.SetDescription(&HSTRING::from(description))?;
            link.cast::<IPersistFile>()?
                .Save(&HSTRING::from(temp.as_os_str()), true)
        }
    };
    save().map_err(|e| format!("创建快捷方式失败：{e}"))?;
    temp.persist_noclobber(path)
        .map_err(|e| format!("保存快捷方式失败：{e}"))
}

pub fn remove_shortcuts(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .filter_map(|path| {
            let result = checked_shortcut(path).and_then(|p| match std::fs::remove_file(p) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            });
            result
                .err()
                .map(|e| format!("无法清理 {}：{e}", path.display()))
        })
        .collect()
}

pub fn launch_file(path: &Path) -> Result<(), String> {
    let allowed = |p: &Path| {
        p.extension().is_some_and(|ext| {
            ["exe", "msi", "msix", "appinstaller"]
                .iter()
                .any(|s| ext.eq_ignore_ascii_case(s))
        })
    };
    let target = dunce::canonicalize(path).map_err(|e| e.to_string())?;
    if !target.is_file() || !allowed(path) || !allowed(&target) {
        return Err("仅支持启动 EXE、MSI、MSIX 和 AppInstaller 文件".into());
    }
    shell_open(target.as_os_str(), "open")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn shell_link_is_native_and_cleanup_is_scoped() {
        let dir = TEST_DESKTOP.with(|d| d.path().to_owned());
        let target = std::env::current_exe().unwrap();
        let link = dir.join("测试.lnk");
        create_shortcut(&target, &link, &dir, "测试").unwrap();
        let bytes = fs::read(&link).unwrap();
        assert_eq!(&bytes[..8], &[76, 0, 0, 0, 1, 20, 2, 0]);
        assert!(create_shortcut(&target, &link, &dir, "覆盖").is_err());
        let other = tempfile::tempdir().unwrap();
        let outside = other.path().join("outside.lnk");
        let txt = dir.join("keep.txt");
        fs::write(&outside, []).unwrap();
        fs::write(&txt, []).unwrap();
        assert_eq!(
            remove_shortcuts(&[outside.clone(), txt.clone(), link.clone()]).len(),
            2
        );
        assert!(!link.exists() && outside.exists() && txt.exists());
    }

    #[test]
    fn refuses_missing_files_directories_and_scripts() {
        let dir = tempfile::tempdir().unwrap();
        assert!(launch_file(&dir.path().join("missing.exe")).is_err());
        for name in ["a.bat", "a.ps1", "a.txt"] {
            let file = dir.path().join(name);
            fs::write(&file, []).unwrap();
            assert!(launch_file(&file).is_err());
        }
        let folder = dir.path().join("folder.exe");
        fs::create_dir(&folder).unwrap();
        assert!(launch_file(&folder).is_err());
    }
}
