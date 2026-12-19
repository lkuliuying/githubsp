use std::{path::PathBuf, ptr::null_mut, sync::OnceLock};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, RECT,
        WPARAM,
    },
    Graphics::Gdi::{CreateSolidBrush, DeleteObject, FillRect, GetDC, ReleaseDC, HBRUSH, HDC},
    System::{
        Com::CoTaskMemFree,
        DataExchange::COPYDATASTRUCT,
        LibraryLoader::GetModuleHandleW,
        Threading::{CreateMutexW, ReleaseMutex},
    },
    UI::{
        Shell::{
            DefSubclassProc, FOLDERID_LocalAppData, GetWindowSubclass, RemoveWindowSubclass,
            SHGetKnownFolderPath, SetWindowSubclass,
        },
        WindowsAndMessaging::*,
    },
};

static ACTIVATE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

pub fn normalize_path(value: &str) -> std::borrow::Cow<'_, str> {
    if let Some(rest) = value.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}").into()
    } else {
        value.strip_prefix(r"\\?\").unwrap_or(value).into()
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

pub struct Startup {
    pub directory: PathBuf,
    pub locations: Option<githubsp_lib::relocation::Locations>,
    pub state: githubsp_lib::relocation::State,
}

fn startup_arguments(
    arguments: &[std::ffi::OsString],
    parent: &std::path::Path,
) -> Result<(Option<u32>, Option<PathBuf>), String> {
    let (pid, rest) = if arguments
        .first()
        .is_some_and(|arg| arg == "--restart-after")
    {
        let pid = arguments
            .get(1)
            .and_then(|arg| arg.to_str())
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|p| *p != 0)
            .ok_or("重启进程标识无效")?;
        (Some(pid), &arguments[2..])
    } else {
        (None, arguments)
    };
    let directory = parse_arguments(rest.iter().cloned())?.or_else(|| {
        parent
            .join("portable-mode.flag")
            .is_file()
            .then(|| parent.join("data"))
    });
    Ok((pid, directory))
}

pub fn startup(parent: &std::path::Path) -> Result<Startup, String> {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let (pid, explicit) = startup_arguments(&arguments, parent)?;
    if let Some(pid) = pid {
        wait_for_exit(pid)?;
    }
    resolve_directory(explicit, || {
        let default_directory = data_directory_default()?;
        let config_file = default_directory
            .parent()
            .ok_or("应用目录无父目录")?
            .join("com.githubsp.desktop-location.json");
        Ok(githubsp_lib::relocation::Locations {
            default_directory,
            config_file,
        })
    })
}

pub(crate) fn resolve_directory(
    explicit: Option<PathBuf>,
    locations: impl FnOnce() -> Result<githubsp_lib::relocation::Locations, String>,
) -> Result<Startup, String> {
    if let Some(directory) = explicit {
        return Ok(Startup {
            directory,
            locations: None,
            state: Default::default(),
        });
    }
    let locations = locations()?;
    let state = locations.load().map_err(|e| e.to_string())?;
    Ok(Startup {
        directory: locations.selected(&state),
        locations: Some(locations),
        state,
    })
}

pub(crate) fn wait_for_exit(pid: u32) -> Result<(), String> {
    use windows_sys::Win32::{
        Foundation::{ERROR_INVALID_PARAMETER, WAIT_OBJECT_0},
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    };
    if pid == std::process::id() {
        return Err("不能等待当前进程退出".into());
    }
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        if unsafe { GetLastError() } == ERROR_INVALID_PARAMETER {
            return Ok(());
        }
        return Err(format!(
            "无法等待旧进程退出：{}",
            std::io::Error::last_os_error()
        ));
    }
    let result = unsafe { WaitForSingleObject(handle, 30_000) };
    unsafe {
        CloseHandle(handle);
    }
    if result != WAIT_OBJECT_0 {
        return Err("旧进程尚未退出，迁移数据已保留，请稍后重新打开 GitHubSP".into());
    }
    Ok(())
}

pub fn restart(directory: Option<&std::path::Path>) -> Result<(), String> {
    restart_executable(
        &std::env::current_exe().map_err(|e| e.to_string())?,
        directory,
    )
}

fn restart_executable(
    executable: &std::path::Path,
    directory: Option<&std::path::Path>,
) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let mut command = std::process::Command::new(executable);
    command.args(["--restart-after", &std::process::id().to_string()]);
    if let Some(directory) = directory {
        command.arg("--data-dir").arg(directory);
    }
    command
        .creation_flags(0x08000000)
        .spawn()
        .map_err(|e| format!("自动重启失败，请重新打开程序：{e}"))?;
    Ok(())
}

/// 仅依赖命名对象存续期，不跨线程转移 Windows 互斥锁的线程所有权。
pub struct DirectoryLock(HANDLE);
unsafe impl Send for DirectoryLock {}

impl DirectoryLock {
    pub fn acquire(directory: &std::path::Path) -> Result<Self, String> {
        Self::acquire_id(&instance_id(directory)?)
    }

    fn acquire_id(id: &str) -> Result<Self, String> {
        let name = wide(&format!("{id}-sim"));
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                CloseHandle(handle);
            }
            return Err("该数据目录正在被另一个 GitHubSP 实例使用，请退出该实例后重试".into());
        }
        Ok(Self(handle))
    }
}

impl Drop for DirectoryLock {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn parse_arguments(
    mut arguments: impl Iterator<Item = std::ffi::OsString>,
) -> Result<Option<PathBuf>, String> {
    match arguments.next() {
        Some(flag) if flag == "--data-dir" => {
            let path = PathBuf::from(arguments.next().ok_or("--data-dir 缺少路径")?);
            if !path.is_absolute() || arguments.next().is_some() {
                return Err("--data-dir 需要一个绝对路径".into());
            }
            Ok(Some(path))
        }
        Some(_) => Err("不支持的启动参数；可使用 --data-dir 指定隔离数据目录".into()),
        None => Ok(None),
    }
}

pub fn instance_id(directory: &std::path::Path) -> Result<String, String> {
    let normal = data_directory_default()?;
    let directory = std::fs::canonicalize(directory).map_err(|e| e.to_string())?;
    if std::fs::canonicalize(normal).is_ok_and(|path| path == directory) {
        Ok("com.githubsp.desktop".into())
    } else {
        use sha2::{Digest, Sha256};
        Ok(format!(
            "com.githubsp.native.{:x}",
            Sha256::digest(directory.to_string_lossy().to_lowercase().as_bytes())
        ))
    }
}

fn data_directory_default() -> Result<PathBuf, String> {
    known_folder(&FOLDERID_LocalAppData).map(|path| path.join("com.githubsp.desktop"))
}

pub(crate) fn known_folder(id: &windows_sys::core::GUID) -> Result<PathBuf, String> {
    let mut buffer = null_mut();
    // 系统目录通过 Known Folder API 取得，不依赖可能被重写的环境变量。
    let result = unsafe { SHGetKnownFolderPath(id, 0, null_mut(), &mut buffer) };
    if result < 0 || buffer.is_null() {
        if !buffer.is_null() {
            unsafe {
                CoTaskMemFree(buffer.cast());
            }
        }
        return Err("无法读取应用目录".into());
    }
    let path = unsafe {
        let mut length = 0;
        while *buffer.add(length) != 0 {
            length += 1;
        }
        let path = PathBuf::from(String::from_utf16_lossy(std::slice::from_raw_parts(
            buffer, length,
        )));
        CoTaskMemFree(buffer.cast());
        path
    };
    Ok(path)
}

pub struct Instance {
    mutex: HANDLE,
    window: HWND,
    class: Vec<u16>,
    registered: bool,
}

impl Instance {
    pub fn acquire(
        id: &str,
        activate: impl Fn() + Send + Sync + 'static,
    ) -> Result<Option<Self>, String> {
        let name = wide(&format!("{id}-sim"));
        let class = wide(&format!("{id}-sic"));
        let title = wide(&format!("{id}-siw"));
        let mutex = unsafe { CreateMutexW(std::ptr::null(), 1, name.as_ptr()) };
        if mutex.is_null() {
            return Err(format!(
                "无法建立单实例锁：{}",
                std::io::Error::last_os_error()
            ));
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            let existing = unsafe { FindWindowW(class.as_ptr(), title.as_ptr()) };
            if !existing.is_null() {
                let mut process = 0;
                unsafe {
                    GetWindowThreadProcessId(existing, &mut process);
                    AllowSetForegroundWindow(process);
                }
                // 与旧 Tauri 单实例协议兼容；只请求显示窗口，不传递文件或执行指令。
                let data = b"|githubsp-native\0";
                let payload = COPYDATASTRUCT {
                    dwData: 1542,
                    cbData: data.len() as u32,
                    lpData: data.as_ptr() as _,
                };
                let mut result = 0;
                unsafe {
                    SendMessageTimeoutW(
                        existing,
                        WM_COPYDATA,
                        0,
                        &payload as *const _ as _,
                        SMTO_ABORTIFHUNG,
                        2000,
                        &mut result,
                    );
                }
            }
            unsafe {
                CloseHandle(mutex);
            }
            if existing.is_null() {
                return Err("另一个 GitHubSP 正在启动或退出，请稍后重试".into());
            }
            return Ok(None);
        }
        let mut guard = Self {
            mutex,
            window: null_mut(),
            class,
            registered: false,
        };
        ACTIVATE
            .set(Box::new(activate))
            .map_err(|_| "单实例激活处理器已注册")?;
        let module = unsafe { GetModuleHandleW(std::ptr::null()) };
        let definition = WNDCLASSW {
            lpfnWndProc: Some(instance_proc),
            hInstance: module,
            lpszClassName: guard.class.as_ptr(),
            ..Default::default()
        };
        if unsafe { RegisterClassW(&definition) } == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        guard.registered = true;
        guard.window = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                guard.class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                module,
                std::ptr::null(),
            )
        };
        if guard.window.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(Some(guard))
    }
}

unsafe extern "system" fn instance_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_COPYDATA {
        if lparam != 0 && unsafe { (*(lparam as *const COPYDATASTRUCT)).dwData } == 1542 {
            if let Some(activate) = ACTIVATE.get() {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(activate));
            }
        }
        return 1;
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            if !self.window.is_null() {
                DestroyWindow(self.window);
            }
            if self.registered {
                UnregisterClassW(self.class.as_ptr(), GetModuleHandleW(std::ptr::null()));
            }
            ReleaseMutex(self.mutex);
            CloseHandle(self.mutex);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum WindowControlAction {
    Minimize,
    ToggleMaximize,
}

impl WindowControlAction {
    pub fn parse(action: &str) -> Option<Self> {
        match action {
            "minimize" => Some(Self::Minimize),
            "toggle_maximize" => Some(Self::ToggleMaximize),
            _ => None,
        }
    }
}

pub fn window_control(hwnd: HWND, action: WindowControlAction) -> bool {
    // 句柄来自 Tauri 主窗口，异步消息只携带系统命令值，不传递指针。
    unsafe {
        let command = match action {
            WindowControlAction::Minimize => SC_MINIMIZE,
            WindowControlAction::ToggleMaximize if IsZoomed(hwnd) != 0 => SC_RESTORE,
            WindowControlAction::ToggleMaximize => SC_MAXIMIZE,
        };
        PostMessageW(hwnd, WM_SYSCOMMAND, command as WPARAM, 0) != 0
    }
}

pub const fn canvas_rgb(dark: bool) -> (u8, u8, u8) {
    if dark {
        (23, 24, 27)
    } else {
        (244, 246, 249)
    }
}

const fn canvas_colorref(dark: bool) -> u32 {
    let (r, g, b) = canvas_rgb(dark);
    u32::from_le_bytes([r, g, b, 0])
}

fn exposed_strips((old_w, old_h): (i32, i32), (w, h): (i32, i32)) -> [Option<RECT>; 2] {
    if old_w <= 0 || old_h <= 0 || w <= 0 || h <= 0 {
        return [None, None];
    }
    [
        (w > old_w).then_some(RECT {
            left: old_w,
            top: 0,
            right: w,
            bottom: h,
        }),
        (h > old_h).then_some(RECT {
            left: 0,
            top: old_h,
            right: old_w.min(w),
            bottom: h,
        }),
    ]
}

const SURFACE_ID: usize = 0x4753_5001;
const WM_CANVAS: u32 = WM_APP + 0x51;

struct Surface {
    webview: HWND,
    size: (i32, i32),
    color: u32,
    brush: HBRUSH,
}

impl Surface {
    fn set_color(&mut self, hwnd: HWND, dark: bool) {
        let color = canvas_colorref(dark);
        if !self.brush.is_null() && self.color == color {
            return;
        }
        // 只在窗口线程替换画刷，两个窗口类都解除旧引用后才释放自建画刷。
        unsafe {
            let next = CreateSolidBrush(color);
            if next.is_null() {
                return;
            }
            for target in [hwnd, self.webview] {
                if target.is_null() {
                    continue;
                }
                SetClassLongPtrW(target, GCLP_HBRBACKGROUND, next as _);
                if GetClassLongPtrW(target, GCLP_HBRBACKGROUND) != next as usize {
                    if replace_class_brush(hwnd, next, self.brush) {
                        DeleteObject(next);
                    }
                    return;
                }
            }
            self.color = color;
            let old = std::mem::replace(&mut self.brush, next);
            if !old.is_null() {
                DeleteObject(old);
            }
        }
    }
}

fn replace_class_brush(hwnd: HWND, owned: HBRUSH, replacement: HBRUSH) -> bool {
    // 类可能与提醒窗口共享，只有确认类不再引用自建画刷后才能释放。
    unsafe {
        if hwnd.is_null()
            || owned.is_null()
            || GetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND) != owned as usize
        {
            return true;
        }
        SetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND, replacement as _);
        GetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND) != owned as usize
    }
}

pub fn configure_window_surface(hwnd: HWND, dark: bool) {
    // setup 位于主窗口线程，子类安装成功后由 WM_NCDESTROY 接管释放。
    unsafe {
        let mut data = 0;
        if GetWindowSubclass(hwnd, Some(surface_proc), SURFACE_ID, &mut data) != 0 {
            return;
        }
        let webview = FindWindowExW(
            hwnd,
            null_mut(),
            wide("WRY_WEBVIEW").as_ptr(),
            std::ptr::null(),
        );
        let mut rect = RECT::default();
        GetClientRect(hwnd, &mut rect);
        let surface = Box::into_raw(Box::new(Surface {
            webview,
            size: (rect.right, rect.bottom),
            color: 0,
            brush: null_mut(),
        }));
        if SetWindowSubclass(hwnd, Some(surface_proc), SURFACE_ID, surface as usize) == 0 {
            drop(Box::from_raw(surface));
            return;
        }
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        SetWindowLongPtrW(hwnd, GWL_STYLE, style | WS_CLIPCHILDREN as isize);
        for target in [hwnd, webview] {
            if !target.is_null() {
                let style = GetClassLongPtrW(target, GCL_STYLE) as u32;
                SetClassLongPtrW(target, GCL_STYLE, (style & !(CS_HREDRAW | CS_VREDRAW)) as _);
            }
        }
        sync_window_background(hwnd, dark);
    }
}

pub fn sync_window_background(hwnd: HWND, dark: bool) {
    // 仅传递布尔值，跨线程调用也由主窗口串行更新画刷。
    unsafe {
        SendMessageW(hwnd, WM_CANVAS, dark as WPARAM, 0);
    }
}

unsafe extern "system" fn surface_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    let surface = data as *mut Surface;
    // data 由本子类独占，调用下游过程时不保留借用，防止重入销毁。
    unsafe {
        match msg {
            WM_CANVAS => {
                (*surface).set_color(hwnd, wparam != 0);
                return 0;
            }
            WM_ERASEBKGND if !(*surface).brush.is_null() => {
                let mut rect = RECT::default();
                if GetClientRect(hwnd, &mut rect) != 0
                    && FillRect(wparam as HDC, &rect, (*surface).brush) != 0
                {
                    return 1;
                }
            }
            WM_SIZE if wparam != SIZE_MINIMIZED as usize => {
                let previous = (*surface).size;
                let result = DefSubclassProc(hwnd, msg, wparam, lparam);
                let mut current = 0;
                let mut rect = RECT::default();
                if GetWindowSubclass(hwnd, Some(surface_proc), id, &mut current) == 0
                    || current != data
                    || GetClientRect(hwnd, &mut rect) == 0
                {
                    return result;
                }
                let size = (rect.right, rect.bottom);
                (*surface).size = size;
                let strips = exposed_strips(previous, size);
                if (*surface).brush.is_null() || strips.iter().all(Option::is_none) {
                    return result;
                }
                for target in [hwnd, (*surface).webview] {
                    if target.is_null() {
                        continue;
                    }
                    let dc = GetDC(target);
                    if !dc.is_null() {
                        for strip in strips.iter().flatten() {
                            FillRect(dc, strip, (*surface).brush);
                        }
                        ReleaseDC(target, dc);
                    }
                }
                return result;
            }
            WM_DESTROY | WM_PARENTNOTIFY
                if msg == WM_DESTROY
                    || (wparam as u16 == WM_DESTROY as u16
                        && lparam as HWND == (*surface).webview) =>
            {
                // 父窗口收到 WM_NCDESTROY 时，子窗口句柄已失效。
                if !replace_class_brush((*surface).webview, (*surface).brush, null_mut()) {
                    // 若系统拒绝解除引用，画刷留给窗口类注销时回收。
                    replace_class_brush(hwnd, (*surface).brush, null_mut());
                    (*surface).brush = null_mut();
                }
                (*surface).webview = null_mut();
            }
            WM_NCDESTROY => {
                RemoveWindowSubclass(hwnd, Some(surface_proc), id);
                let surface = Box::from_raw(surface);
                let detached = replace_class_brush(surface.webview, surface.brush, null_mut());
                if replace_class_brush(hwnd, surface.brush, null_mut())
                    && detached
                    && !surface.brush.is_null()
                {
                    DeleteObject(surface.brush);
                }
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }
}

pub fn enable_rounded_frame(hwnd: HWND) -> bool {
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    };
    let value = DWMWCP_ROUND;
    // DWM 同步读取圆角偏好，Win10 不支持该属性时保留系统默认边框。
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            std::ptr::from_ref(&value).cast(),
            std::mem::size_of_val(&value) as u32,
        ) == 0
    }
}

/// 系统“显示动画”关闭时返回 true；结果在进程内缓存。
pub fn system_reduce_motion() -> bool {
    static REDUCED: OnceLock<bool> = OnceLock::new();
    *REDUCED.get_or_init(|| unsafe {
        let mut enabled: i32 = 0;
        let ok = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            &mut enabled as *mut i32 as *mut std::ffi::c_void,
            0,
        );
        ok != 0 && enabled == 0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_control_accepts_only_known_actions() {
        use WindowControlAction::*;
        assert_eq!(WindowControlAction::parse("minimize"), Some(Minimize));
        assert_eq!(
            WindowControlAction::parse("toggle_maximize"),
            Some(ToggleMaximize)
        );
        for action in ["", "maximize", "close", "Minimize", "minimize "] {
            assert_eq!(WindowControlAction::parse(action), None);
        }
    }

    #[test]
    fn canvas_matches_css_and_win32_byte_order() {
        assert_eq!(canvas_rgb(false), (244, 246, 249));
        assert_eq!(canvas_colorref(false), 0x00F9F6F4);
        assert_eq!(canvas_rgb(true), (23, 24, 27));
        assert_eq!(canvas_colorref(true), 0x001B1817);
    }

    #[test]
    fn exposed_strips_cover_only_new_client_area() {
        let strips = |old, new| {
            exposed_strips(old, new).map(|rect| rect.map(|r| (r.left, r.top, r.right, r.bottom)))
        };
        let old = (100, 80);
        let right = Some((100, 0, 120, 80));
        let bottom = Some((0, 80, 100, 90));
        assert_eq!(strips(old, (120, 80)), [right, None]);
        assert_eq!(strips(old, (100, 90)), [None, bottom]);
        assert_eq!(strips(old, (120, 90)), [Some((100, 0, 120, 90)), bottom]);
        assert_eq!(strips(old, (90, 70)), [None, None]);
        assert_eq!(strips((0, 0), old), [None, None]);
        assert_eq!(strips(old, (90, 90)), [None, Some((0, 80, 90, 90))]);
    }

    #[test]
    fn startup_resolution_prefers_explicit_then_saved_then_default_without_fallback_on_bad_config()
    {
        let root = tempfile::tempdir().unwrap();
        let locations = githubsp_lib::relocation::Locations {
            default_directory: root.path().join("默认"),
            config_file: root.path().join("位置.json"),
        };
        let configured = || Ok(locations.clone());
        assert_eq!(
            resolve_directory(None, configured).unwrap().directory,
            locations.default_directory
        );
        let mut state = locations.load().unwrap();
        state.active = Some(root.path().join("自定义"));
        locations.save(&state).unwrap();
        assert_eq!(
            resolve_directory(None, configured).unwrap().directory,
            state.active.unwrap()
        );
        std::fs::write(&locations.config_file, b"broken").unwrap();
        assert!(resolve_directory(None, configured).is_err());
        let explicit = root.path().join("隔离");
        let result = resolve_directory(Some(explicit.clone()), || {
            panic!("显式参数不得读取正式配置")
        })
        .unwrap();
        assert_eq!(result.directory, explicit);
        assert!(result.locations.is_none());
        assert!(!explicit.exists());
    }

    #[test]
    fn migration_reservation_blocks_other_instances_and_missing_restart_program_is_reported() {
        let root = tempfile::tempdir().unwrap();
        let guard = DirectoryLock::acquire(root.path()).unwrap();
        assert!(DirectoryLock::acquire(root.path()).is_err());
        assert!(Instance::acquire(&instance_id(root.path()).unwrap(), || {}).is_err());
        drop(guard);
        let _again = DirectoryLock::acquire(root.path()).unwrap();
        assert!(restart_executable(&root.path().join("missing.exe"), None).is_err());
        assert!(wait_for_exit(std::process::id()).is_err());
    }

    #[test]
    fn restart_preserves_portable_and_explicit_data_directories() {
        let root = tempfile::tempdir().unwrap();
        let mut args = vec!["--restart-after".into(), "123".into()];
        assert_eq!(
            startup_arguments(&args, root.path()).unwrap(),
            (Some(123), None)
        );
        std::fs::write(root.path().join("portable-mode.flag"), []).unwrap();
        assert_eq!(
            startup_arguments(&args, root.path()).unwrap(),
            (Some(123), Some(root.path().join("data")))
        );
        let isolated = root.path().join("独立目录");
        args.extend(["--data-dir".into(), isolated.clone().into_os_string()]);
        assert_eq!(
            startup_arguments(&args, root.path()).unwrap(),
            (Some(123), Some(isolated))
        );
        args.push("extra".into());
        assert!(startup_arguments(&args, root.path()).is_err());
    }

    #[test]
    fn isolated_directory_requires_an_absolute_path_and_no_extra_arguments() {
        let parse = |args: &[&str]| parse_arguments(args.iter().map(std::ffi::OsString::from));
        assert_eq!(parse(&[]).unwrap(), None);
        assert_eq!(
            parse(&["--data-dir", "C:\\中文测试"]).unwrap(),
            Some(PathBuf::from("C:\\中文测试"))
        );
        for args in [
            vec!["--data-dir"],
            vec!["--data-dir", "relative"],
            vec!["--data-dir", "C:\\test", "extra"],
            vec!["--unknown"],
        ] {
            assert!(parse(&args).is_err());
        }
    }

    #[test]
    fn isolated_instance_identity_uses_the_canonical_directory() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        assert_eq!(
            instance_id(first.path()).unwrap(),
            instance_id(&first.path().join(".")).unwrap()
        );
        assert_ne!(
            instance_id(first.path()).unwrap(),
            instance_id(second.path()).unwrap()
        );
        assert_ne!(instance_id(first.path()).unwrap(), "com.githubsp.desktop");
    }

    #[test]
    fn second_instance_activates_first_without_acquiring_its_data_lock() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = calls.clone();
        let id = format!("com.githubsp.native.test.{}", std::process::id());
        let first = Instance::acquire(&id, move || {
            observed.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap()
        .unwrap();
        assert!(Instance::acquire(&id, || {}).unwrap().is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        drop(first);
        // 重复注册失败也必须释放新建互斥锁，不能阻止后续进程启动。
        assert!(Instance::acquire(&id, || {}).is_err());
        let name = wide(&format!("{id}-sim"));
        let mutex = unsafe { CreateMutexW(std::ptr::null(), 1, name.as_ptr()) };
        assert!(!mutex.is_null());
        assert_ne!(unsafe { GetLastError() }, ERROR_ALREADY_EXISTS);
        unsafe {
            ReleaseMutex(mutex);
            CloseHandle(mutex);
        }
    }
}
