use crate::config::{HotkeyBinding, RingSlot, SlotAction};
use crate::launcher::{extract_file_name_lower, normalize_path_key, resolve_match_target};
use crate::polar::ScreenRect;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::OnceLock;
use windows::core::{BSTR, PWSTR, VARIANT};
use windows::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM, POINT, RECT, RPC_E_CHANGED_MODE, TRUE};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId, OpenProcess,
    QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationInvokePattern, TreeScope_Descendants,
    UIA_ButtonControlTypeId, UIA_ControlTypePropertyId, UIA_InvokePatternId,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    IsWindowEnabled, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, EnumWindows, FindWindowW, GetClassNameW,
    GetCursorPos, GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, SetForegroundWindow, ShowWindow, GWL_EXSTYLE, GWL_STYLE, GW_OWNER, SW_RESTORE,
    SW_SHOW, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MINIMIZEBOX,
    WS_THICKFRAME,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WindowInfo {
    /// HWND 原始值（64 位 Windows 指针整数表示，跨 JSON 传给前端再回传）。
    pub hwnd: isize,
    pub pid: u32,
    pub title: String,
    pub exe_path: String,
    pub exe_name: String,
    pub is_minimized: bool,
    pub is_foreground: bool,
}

/// 获取当前光标所在的显示器工作区与 DPI 缩放比。
pub fn get_monitor_info_at_point(x: i32, y: i32) -> (ScreenRect, f64) {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            ScreenRect {
                left: mi.rcWork.left,
                top: mi.rcWork.top,
                right: mi.rcWork.right,
                bottom: mi.rcWork.bottom,
            }
        } else {
            ScreenRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            }
        };

        let mut dpi_x: u32 = 96;
        let mut dpi_y: u32 = 96;
        let scale = if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok()
            && dpi_x > 0
        {
            dpi_x as f64 / 96.0
        } else {
            1.0
        };

        (work, scale)
    }
}

pub fn get_cursor_pos() -> (i32, i32) {
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            (pt.x, pt.y)
        } else {
            (640, 360)
        }
    }
}

/// 判断进程可执行文件名是否属于通用宿主（不可仅靠文件名模糊归类）。
pub fn is_generic_host_exe(exe_name_lower: &str) -> bool {
    matches!(
        exe_name_lower,
        "explorer.exe"
            | "rundll32.exe"
            | "applicationframehost.exe"
            | "svchost.exe"
            | "dllhost.exe"
            | "conhost.exe"
            | "werfault.exe"
    )
}

/// 纯函数：判断某个顶层窗口是否应归类到指定的槽位目标路径。
pub fn window_matches_target(
    target_path_norm: &str,
    target_exe_name: Option<&str>,
    window_exe_path_norm: &str,
    window_exe_name: &str,
    window_title: &str,
) -> bool {
    if !target_path_norm.is_empty() && window_exe_path_norm == target_path_norm {
        return true;
    }

    if let Some(t_name) = target_exe_name {
        if !t_name.is_empty()
            && t_name == window_exe_name
            && !is_generic_host_exe(t_name)
        {
            return true;
        }
    }

    // 针对 UWP 计算器等常见壳（calc.exe 启动后实际由 ApplicationFrameHost 承载，标题含计算器）
    if target_exe_name == Some("calc.exe") {
        let lower_title = window_title.to_lowercase();
        if window_exe_name == "calculatorapp.exe"
            || (window_exe_name == "applicationframehost.exe"
                && (lower_title.contains("计算器") || lower_title.contains("calculator")))
        {
            return true;
        }
    }

    false
}

/// 枚举当前桌面所有有效可见的用户顶层窗口（过滤系统壳、隐形 cloaked 与自身进程窗口）。
pub fn enumerate_user_windows() -> Vec<WindowInfo> {
    let self_pid = unsafe { GetCurrentProcessId() };
    let fg_hwnd = unsafe { GetForegroundWindow() }.0 as isize;
    let mut results: Vec<WindowInfo> = Vec::new();
    let mut pid_exe_cache: HashMap<u32, String> = HashMap::new();

    struct EnumCtx<'a> {
        self_pid: u32,
        fg_hwnd: isize,
        results: &'a mut Vec<WindowInfo>,
        pid_exe_cache: &'a mut HashMap<u32, String>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut EnumCtx<'_>);
        if !IsWindowVisible(hwnd).as_bool() {
            return TRUE;
        }

        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == ctx.self_pid {
            return TRUE;
        }

        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let is_tool = (ex_style & WS_EX_TOOLWINDOW.0) != 0;
        let is_app = (ex_style & WS_EX_APPWINDOW.0) != 0;
        if is_tool && !is_app {
            return TRUE;
        }

        if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
            if owner.0 != std::ptr::null_mut() && !is_app {
                return TRUE;
            }
        }

        // 过滤 DWM cloaked 的隐藏 UWP / 其他虚拟桌面窗口
        let mut cloaked: u32 = 0;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return TRUE;
        }

        let title_len = GetWindowTextLengthW(hwnd);
        if title_len <= 0 {
            return TRUE;
        }
        let mut title_buf = vec![0u16; (title_len + 1) as usize];
        let copied = GetWindowTextW(hwnd, &mut title_buf);
        if copied <= 0 {
            return TRUE;
        }
        let title = String::from_utf16_lossy(&title_buf[..copied as usize]);
        if title.trim().is_empty() {
            return TRUE;
        }

        let mut class_buf = [0u16; 128];
        let class_len = GetClassNameW(hwnd, &mut class_buf);
        let class_name = if class_len > 0 {
            String::from_utf16_lossy(&class_buf[..class_len as usize])
        } else {
            String::new()
        };
        if matches!(
            class_name.as_str(),
            "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "Progman"
                | "WorkerW"
                | "Windows.UI.Core.CoreWindow"
                | "NotifyIconOverflowWindow"
        ) {
            return TRUE;
        }

        let exe_path = ctx
            .pid_exe_cache
            .entry(pid)
            .or_insert_with(|| query_process_exe_path(pid))
            .clone();
        let exe_name = extract_file_name_lower(&exe_path).unwrap_or_default();
        let is_minimized = IsIconic(hwnd).as_bool();
        if !is_minimized {
            let mut wr = RECT::default();
            if GetWindowRect(hwnd, &mut wr).is_ok()
                && ((wr.right - wr.left) <= 0 || (wr.bottom - wr.top) <= 0)
            {
                return TRUE;
            }
        }
        let hwnd_val = hwnd.0 as isize;

        ctx.results.push(WindowInfo {
            hwnd: hwnd_val,
            pid,
            title,
            exe_path,
            exe_name,
            is_minimized,
            is_foreground: hwnd_val == ctx.fg_hwnd,
        });

        TRUE
    }

    let mut ctx = EnumCtx {
        self_pid,
        fg_hwnd,
        results: &mut results,
        pid_exe_cache: &mut pid_exe_cache,
    };

    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut _ as isize));
    }

    // 顺手记录本次可见的真实主窗口 HWND，供程序收进系统托盘后精准唤醒（绝不盲猜空壳窗）
    record_visible_main_windows(&results);
    results
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RememberedWindow {
    hwnd: isize,
    pid: u32,
}

fn last_visible_main_windows() -> &'static Mutex<HashMap<String, RememberedWindow>> {
    static MAP: OnceLock<Mutex<HashMap<String, RememberedWindow>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 纯函数：依据可见窗口状态（前台优先、非最小化次之）更新「最后已知真主窗」缓存表。
fn record_visible_main_windows_into(
    map: &mut HashMap<String, RememberedWindow>,
    windows: &[WindowInfo],
) {
    let mut best_by_key: HashMap<String, (u8, RememberedWindow)> = HashMap::new();
    for win in windows {
        if win.hwnd == 0 || win.pid == 0 || is_generic_host_exe(&win.exe_name) {
            continue;
        }
        let rank: u8 = if win.is_foreground {
            3
        } else if !win.is_minimized {
            2
        } else {
            1
        };
        let entry = RememberedWindow {
            hwnd: win.hwnd,
            pid: win.pid,
        };
        let keys = [
            normalize_path_key(&win.exe_path),
            win.exe_name.to_ascii_lowercase(),
        ];
        for key in keys.into_iter().filter(|k| !k.is_empty()) {
            let replace = best_by_key
                .get(&key)
                .map_or(true, |(old_rank, _)| rank > *old_rank);
            if replace {
                best_by_key.insert(key, (rank, entry));
            }
        }
    }
    for (k, (_, val)) in best_by_key {
        map.insert(k, val);
    }
}

pub fn record_visible_main_windows(windows: &[WindowInfo]) {
    let mut guard = last_visible_main_windows().lock();
    record_visible_main_windows_into(&mut guard, windows);
}

/// 内置常见多开/托盘应用的官方全局唤醒热键（仅当用户未在槽位中自定义 `wakeHotkey` 时兜底使用）。
pub fn default_wake_hotkey_for_exe(exe_name_lower: &str) -> Option<HotkeyBinding> {
    match exe_name_lower {
        // QQNT 官方默认“提取消息 / 打开主面板”快捷键，走 QQ 自身托盘逻辑零假死、不多开
        "qq.exe" => Some(HotkeyBinding {
            ctrl: true,
            alt: true,
            shift: false,
            win: false,
            key_code: 0x5A, // 'Z'
            display: "Ctrl+Alt+Z".to_string(),
        }),
        _ => None,
    }
}

/// 解析目标槽位最终生效的后台托盘唤醒热键：显式配置优先，其次查内置默认映射。
pub fn resolve_effective_wake_hotkey(
    target: &str,
    explicit_match_exe: Option<&str>,
    explicit_hotkey: Option<&HotkeyBinding>,
) -> Option<HotkeyBinding> {
    if let Some(hk) = explicit_hotkey {
        if hk.key_code > 0 {
            return Some(hk.clone());
        }
    }
    let resolved = resolve_match_target(target, explicit_match_exe);
    let exe_name = extract_file_name_lower(&resolved)?;
    default_wake_hotkey_for_exe(&exe_name)
}

/// 检测目标应用进程当前是否存在任意顶层窗口（含托盘隐藏窗），用于判断程序是否已在后台运行。
pub fn has_any_process_window_for_target(target: &str, explicit_match_exe: Option<&str>) -> bool {
    let resolved_primary = resolve_match_target(target, None);
    let primary_norm = normalize_path_key(&resolved_primary);
    let primary_name = extract_file_name_lower(&resolved_primary);
    if primary_name.as_deref().is_some_and(is_generic_host_exe) {
        return false;
    }

    let extra_norm = explicit_match_exe
        .filter(|m| !m.trim().is_empty())
        .map(normalize_path_key);
    let extra_name = explicit_match_exe
        .filter(|m| !m.trim().is_empty())
        .and_then(extract_file_name_lower);

    let self_pid = unsafe { GetCurrentProcessId() };
    let mut pid_exe_cache: HashMap<u32, String> = HashMap::new();

    struct RunningCtx<'a> {
        self_pid: u32,
        primary_norm: &'a str,
        primary_name: Option<&'a str>,
        extra_norm: Option<&'a str>,
        extra_name: Option<&'a str>,
        pid_exe_cache: &'a mut HashMap<u32, String>,
        found: bool,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut RunningCtx<'_>);
        if ctx.found {
            return BOOL(0);
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == ctx.self_pid {
            return TRUE;
        }
        let exe_path = ctx
            .pid_exe_cache
            .entry(pid)
            .or_insert_with(|| query_process_exe_path(pid))
            .clone();
        let exe_name = extract_file_name_lower(&exe_path).unwrap_or_default();
        if exe_name.is_empty() || is_generic_host_exe(&exe_name) {
            return TRUE;
        }
        let win_norm = normalize_path_key(&exe_path);
        let matched = window_matches_target(
            ctx.primary_norm,
            ctx.primary_name,
            &win_norm,
            &exe_name,
            "",
        ) || ctx.extra_norm.map_or(false, |e_norm| {
            window_matches_target(e_norm, ctx.extra_name, &win_norm, &exe_name, "")
        });
        if matched {
            ctx.found = true;
            return BOOL(0);
        }
        TRUE
    }

    let mut ctx = RunningCtx {
        self_pid,
        primary_norm: &primary_norm,
        primary_name: primary_name.as_deref(),
        extra_norm: extra_norm.as_deref(),
        extra_name: extra_name.as_deref(),
        pid_exe_cache: &mut pid_exe_cache,
        found: false,
    };

    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut _ as isize));
    }
    ctx.found
}

fn make_key_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if key_up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                ..Default::default()
            },
        },
    }
}

/// 静默向系统发送一组组合快捷键（用于触发应用自带的官方托盘呼出热键，如 QQ `Ctrl+Alt+Z`）。
pub fn send_wake_hotkey(hk: &HotkeyBinding) -> bool {
    if hk.key_code == 0 || hk.key_code > u16::MAX as u32 {
        return false;
    }
    let mut mods: Vec<VIRTUAL_KEY> = Vec::with_capacity(4);
    if hk.ctrl {
        mods.push(VK_CONTROL);
    }
    if hk.alt {
        mods.push(VK_MENU);
    }
    if hk.shift {
        mods.push(VK_SHIFT);
    }
    if hk.win {
        mods.push(VK_LWIN);
    }

    let mut inputs: Vec<INPUT> = Vec::with_capacity(mods.len() * 2 + 2);
    for &m in &mods {
        inputs.push(make_key_input(m, false));
    }
    let main_vk = VIRTUAL_KEY(hk.key_code as u16);
    inputs.push(make_key_input(main_vk, false));
    inputs.push(make_key_input(main_vk, true));
    for &m in mods.iter().rev() {
        inputs.push(make_key_input(m, true));
    }

    unsafe {
        let sent = SendInput(&inputs, size_of::<INPUT>() as i32);
        sent as usize == inputs.len()
    }
}

/// 方案 B：查找之前真实可见过、现已隐藏到托盘的「记忆真主窗口」HWND。
/// 严格校验窗口句柄存活、PID 未复用、当前处于隐藏启用态且非 Electron 易假死壳窗。
pub fn find_remembered_tray_window(
    target: &str,
    explicit_match_exe: Option<&str>,
) -> Option<isize> {
    let resolved = resolve_match_target(target, explicit_match_exe);
    let keys = [
        normalize_path_key(&resolved),
        extract_file_name_lower(&resolved).unwrap_or_default(),
    ];

    let remembered = {
        let guard = last_visible_main_windows().lock();
        keys.iter()
            .filter(|k| !k.is_empty())
            .find_map(|k| guard.get(k).copied())
    }?;

    let hwnd = HWND(remembered.hwnd as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            let mut guard = last_visible_main_windows().lock();
            for k in keys.iter().filter(|k| !k.is_empty()) {
                if guard.get(k).is_some_and(|v| v.hwnd == remembered.hwnd) {
                    guard.remove(k);
                }
            }
            return None;
        }

        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != remembered.pid {
            return None;
        }

        if IsWindowVisible(hwnd).as_bool() || !IsWindowEnabled(hwnd).as_bool() {
            return None;
        }

        let mut class_buf = [0u16; 128];
        let class_len = GetClassNameW(hwnd, &mut class_buf);
        let class_name = if class_len > 0 {
            String::from_utf16_lossy(&class_buf[..class_len as usize])
        } else {
            String::new()
        };
        if is_unsafe_force_show_class(&class_name) {
            return None;
        }
    }

    Some(remembered.hwnd)
}

fn query_process_exe_path(pid: u32) -> String {
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let path = if QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok()
            && len > 0
        {
            String::from_utf16_lossy(&buf[..len as usize])
        } else {
            String::new()
        };
        let _ = CloseHandle(handle);
        path
    }
}

fn is_shell_desktop_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "Progman"
            | "WorkerW"
            | "Windows.UI.Core.CoreWindow"
            | "NotifyIconOverflowWindow"
    )
}

/// 纯函数：判定窗口矩形是否覆盖目标显示器的整个 `rcMonitor`（容许 1px DPI 取整误差）。
pub fn is_rect_covering_monitor(win_rect: ScreenRect, monitor_rect: ScreenRect) -> bool {
    if win_rect.width() <= 0 || win_rect.height() <= 0 {
        return false;
    }
    if monitor_rect.width() <= 0 || monitor_rect.height() <= 0 {
        return false;
    }
    win_rect.left <= monitor_rect.left + 1
        && win_rect.top <= monitor_rect.top + 1
        && win_rect.right >= monitor_rect.right - 1
        && win_rect.bottom >= monitor_rect.bottom - 1
}

/// 纯函数：依据全屏状态和进程黑/白名单判定是否应豁免（放行按键不呼出轮盘）。
/// - `"black"` 模式：名单内进程直接放行不呼出；
/// - `"white"` 模式：名单非空时仅名单内进程允许呼出，其余进程放行。
pub fn evaluate_exempt_rule(
    mode: &str,
    list: &[String],
    is_fullscreen: bool,
    exempt_fullscreen: bool,
    exe_name_lower: &str,
) -> bool {
    if exempt_fullscreen && is_fullscreen {
        return true;
    }
    let in_list = !exe_name_lower.is_empty()
        && list
            .iter()
            .any(|item| item.eq_ignore_ascii_case(exe_name_lower));
    if mode.eq_ignore_ascii_case("white") {
        if list.is_empty() {
            false
        } else {
            !in_list
        }
    } else {
        in_list
    }
}

/// 判断当前前台窗口是否属于全屏应用或命中黑/白名单豁免规则。
/// 排除桌面壳 (`Progman`/`WorkerW`/`Shell_TrayWnd` 等) 与 OneRing 自身进程。
pub fn is_foreground_exempt(mode: &str, list: &[String], exempt_fullscreen: bool) -> bool {
    if !exempt_fullscreen && list.is_empty() && !mode.eq_ignore_ascii_case("white") {
        return false;
    }

    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || IsIconic(fg).as_bool() {
            return false;
        }

        let mut pid: u32 = 0;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid == 0 || pid == GetCurrentProcessId() {
            return false;
        }

        let mut class_buf = [0u16; 128];
        let class_len = GetClassNameW(fg, &mut class_buf);
        let class_name = if class_len > 0 {
            String::from_utf16_lossy(&class_buf[..class_len as usize])
        } else {
            String::new()
        };
        if is_shell_desktop_class(&class_name) {
            return false;
        }

        let is_fullscreen = if exempt_fullscreen {
            let mut wr = RECT::default();
            // 优先读取 DWM 可见边框，剔除 Win10/11 约 8px 的隐形缩放边框，
            // 避免任务栏自动隐藏或无任务栏副屏上的普通最大化窗口被误判为全屏。
            let got_bounds = DwmGetWindowAttribute(
                fg,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut wr as *mut RECT as *mut c_void,
                size_of::<RECT>() as u32,
            )
            .is_ok()
                || GetWindowRect(fg, &mut wr).is_ok();
            let hmon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if got_bounds && GetMonitorInfoW(hmon, &mut mi).as_bool() {
                let win_rect = ScreenRect {
                    left: wr.left,
                    top: wr.top,
                    right: wr.right,
                    bottom: wr.bottom,
                };
                let mon_rect = ScreenRect {
                    left: mi.rcMonitor.left,
                    top: mi.rcMonitor.top,
                    right: mi.rcMonitor.right,
                    bottom: mi.rcMonitor.bottom,
                };
                is_rect_covering_monitor(win_rect, mon_rect)
            } else {
                false
            }
        } else {
            false
        };

        let exe_name = if !list.is_empty() {
            let exe_path = query_process_exe_path(pid);
            extract_file_name_lower(&exe_path).unwrap_or_default()
        } else {
            String::new()
        };

        evaluate_exempt_rule(mode, list, is_fullscreen, exempt_fullscreen, &exe_name)
    }
}

fn insert_matched_windows_for_slot(
    map: &mut HashMap<String, Vec<WindowInfo>>,
    slot: &RingSlot,
    windows: &[WindowInfo],
) {
    if !slot.enabled {
        return;
    }
    let SlotAction::LaunchApp {
        target, match_exe, ..
    } = &slot.action
    else {
        return;
    };

    let resolved_primary = resolve_match_target(target, None);
    let primary_norm = normalize_path_key(&resolved_primary);
    let primary_name = extract_file_name_lower(&resolved_primary);

    let extra_norm = match_exe
        .as_deref()
        .filter(|m| !m.trim().is_empty())
        .map(normalize_path_key);
    let extra_name = match_exe
        .as_deref()
        .filter(|m| !m.trim().is_empty())
        .and_then(extract_file_name_lower);

    let matched: Vec<WindowInfo> = windows
        .iter()
        .filter(|win| {
            let win_norm = normalize_path_key(&win.exe_path);
            window_matches_target(
                &primary_norm,
                primary_name.as_deref(),
                &win_norm,
                &win.exe_name,
                &win.title,
            ) || extra_norm.as_deref().map_or(false, |e_norm| {
                window_matches_target(
                    e_norm,
                    extra_name.as_deref(),
                    &win_norm,
                    &win.exe_name,
                    &win.title,
                )
            })
        })
        .cloned()
        .collect();

    if !matched.is_empty() {
        map.insert(slot.id.clone(), matched);
    }
}

/// 为每个启用中的主槽位及其 `children` 子槽位构建匹配的窗口列表映射（key 为 slot ID 或 child ID）。
pub fn map_windows_to_slots(
    slots: &[RingSlot],
    windows: &[WindowInfo],
) -> HashMap<String, Vec<WindowInfo>> {
    let mut map: HashMap<String, Vec<WindowInfo>> = HashMap::new();

    for slot in slots {
        if !slot.enabled {
            continue;
        }
        insert_matched_windows_for_slot(&mut map, slot, windows);
        for child in &slot.children {
            insert_matched_windows_for_slot(&mut map, child, windows);
        }
    }

    map
}

/// 判断窗口类是否属于禁止外部强行 `ShowWindow(SW_SHOW)` 唤醒的类型。
/// Electron / Chromium（如 QQNT、WorkBuddy、Edge、Chrome）的隐藏 `Chrome_WidgetWin_*` 窗口
/// 可能是未激活或暂停渲染的内部壳窗，外部强显会导致窗口无响应假死。
pub fn is_unsafe_force_show_class(class_name: &str) -> bool {
    class_name.starts_with("Chrome_WidgetWin")
        || class_name == "Intermediate D3D Window"
        || is_shell_desktop_class(class_name)
}

/// 纯函数：判断字符是否属于词边界分隔符（避免 "qq" 误匹配 "qq音乐"）。
fn is_tray_token_boundary(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            ':' | '：' | '(' | '（' | ')' | '）' | '-' | '_' | '|' | '/' | '\\' | ',' | '，' | '.' | '·'
        )
}

/// 纯函数：计算系统托盘按钮名称与目标应用的匹配分（None 表示不匹配）。
/// 严格过滤 Windows 任务栏系统按钮，并通过词边界防止 "QQ" 误匹配 "QQ音乐"。
pub fn score_tray_button_match(
    button_name: &str,
    slot_label: &str,
    exe_stem_lower: &str,
) -> Option<i32> {
    let trimmed = button_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_lowercase();
    // 排除 Windows 任务栏系统内置按钮
    if lower.contains("显示隐藏的图标")
        || lower.contains("show hidden icons")
        || lower.contains("任务栏输入指示")
        || lower.contains("输入法")
        || lower.contains("显示桌面")
        || lower.starts_with("网络 ")
        || lower.starts_with("音量 ")
        || lower.starts_with("时钟 ")
    {
        return None;
    }

    let first_line = lower.lines().next().unwrap_or(&lower).trim();
    let candidates = [slot_label.trim().to_lowercase(), exe_stem_lower.trim().to_lowercase()];
    let mut best: Option<i32> = None;

    for cand in candidates.iter().filter(|c| !c.is_empty()) {
        let mut score: Option<i32> = None;
        if lower == *cand || first_line == *cand {
            score = Some(100);
        } else if let Some(rest) = first_line.strip_prefix(cand.as_str()) {
            // 仅当后缀以分隔符开头（如 "QQ: 昵称"、"QQ (12345)"、"FlClash - ..."）才算前缀命中，
            // 防止 "qq" 误匹配 "qq音乐"
            if rest.chars().next().is_some_and(is_tray_token_boundary) {
                score = Some(85);
            }
        } else if cand.chars().count() >= 3 && lower.contains(cand.as_str()) {
            score = Some(50);
        } else if first_line.chars().count() >= 2
            && cand
                .strip_prefix(first_line)
                .is_some_and(|rest| rest.chars().next().is_some_and(is_tray_token_boundary))
        {
            // 兼容槽位重命名带后缀的情况（如槽位叫 "QQ音乐 2"，托盘图标叫 "QQ音乐"）
            score = Some(70);
        }

        if let Some(s) = score {
            if best.map_or(true, |b| s > b) {
                best = Some(s);
            }
        }
    }

    best
}

/// 纯函数：判断系统托盘按钮名称是否匹配目标应用（过滤任务栏自带系统图标）。
#[cfg(test)]
pub fn tray_button_matches_app(
    button_name: &str,
    slot_label: &str,
    exe_stem_lower: &str,
) -> bool {
    score_tray_button_match(button_name, slot_label, exe_stem_lower).is_some()
}

unsafe fn find_best_tray_button_in_hwnd(
    uia: &IUIAutomation,
    hwnd: HWND,
    slot_label: &str,
    exe_stem: &str,
) -> Option<windows::Win32::UI::Accessibility::IUIAutomationElement> {
    let root_elem = uia.ElementFromHandle(hwnd).ok()?;
    let cond = uia
        .CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(UIA_ButtonControlTypeId.0 as i32),
        )
        .ok()?;
    let buttons = root_elem.FindAll(TreeScope_Descendants, &cond).ok()?;
    let count = buttons.Length().unwrap_or(0);
    let mut best: Option<(i32, windows::Win32::UI::Accessibility::IUIAutomationElement)> = None;

    for i in 0..count {
        let Ok(btn) = buttons.GetElement(i) else {
            continue;
        };
        let auto_id = btn
            .CurrentAutomationId()
            .map(|b: BSTR| b.to_string())
            .unwrap_or_default();
        let cls = btn
            .CurrentClassName()
            .map(|b: BSTR| b.to_string())
            .unwrap_or_default();
        if auto_id != "SystemTrayIcon" && !cls.starts_with("SystemTray.") {
            continue;
        }
        let name = btn
            .CurrentName()
            .map(|b: BSTR| b.to_string())
            .unwrap_or_default();
        if let Some(score) = score_tray_button_match(&name, slot_label, exe_stem) {
            if best.as_ref().map_or(true, |(b_score, _)| score > *b_score) {
                best = Some((score, btn));
            }
        }
    }

    best.map(|(_, elem)| elem)
}

/// 通过 Windows 官方 UI Automation 静默触发任务栏**外露**系统托盘区中匹配的图标。
/// 绝不主动展开 `^` 折叠溢出托盘（避免突然弹出系统托盘界面吓到用户），也绝不强显 Chromium 隐形壳窗。
pub fn try_invoke_tray_icon(
    slot_label: &str,
    target: &str,
    explicit_match_exe: Option<&str>,
) -> bool {
    let resolved = resolve_match_target(target, explicit_match_exe);
    let exe_stem = extract_file_name_lower(&resolved)
        .map(|n| n.strip_suffix(".exe").unwrap_or(&n).to_string())
        .unwrap_or_default();

    unsafe {
        let tray_hwnd = match FindWindowW(windows::core::w!("Shell_TrayWnd"), None) {
            Ok(h) if !h.0.is_null() => h,
            _ => return false,
        };

        let init_hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let should_uninit = init_hr.is_ok();
        if init_hr.is_err() && init_hr != RPC_E_CHANGED_MODE {
            return false;
        }

        let invoked = (|| -> bool {
            let Ok(uia): Result<IUIAutomation, _> =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            else {
                return false;
            };

            // 仅静默检查任务栏外露系统托盘区（零弹窗、零闪烁直接触发）
            if let Some(btn) =
                find_best_tray_button_in_hwnd(&uia, tray_hwnd, slot_label, &exe_stem)
            {
                if let Ok(pat) =
                    btn.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                {
                    if pat.Invoke().is_ok() {
                        return true;
                    }
                }
            }
            false
        })();

        if should_uninit {
            CoUninitialize();
        }
        invoked
    }
}

/// 纯函数：对隐藏态顶层窗口进行主窗口可信度评分（用于唤醒最小化到系统托盘的传统 Win32 程序）。
/// 排除过小辅助窗（< 260x180）与无标题隐藏消息窗；优先非置顶、大面积、带标准主窗样式的窗口。
pub fn score_hidden_tray_window_candidate(
    width: i32,
    height: i32,
    style: u32,
    ex_style: u32,
    has_title: bool,
) -> Option<i64> {
    if !has_title || width < 260 || height < 180 {
        return None;
    }
    let is_tool = (ex_style & WS_EX_TOOLWINDOW.0) != 0;
    let is_app = (ex_style & WS_EX_APPWINDOW.0) != 0;
    if is_tool && !is_app {
        return None;
    }

    let area = (width as i64).saturating_mul(height as i64).min(4_000_000);
    let mut score = area;
    if (ex_style & WS_EX_TOPMOST.0) == 0 {
        score += 500_000;
    }
    let has_main_chrome = (style & (WS_THICKFRAME.0 | WS_MINIMIZEBOX.0 | WS_CAPTION.0)) != 0;
    if has_main_chrome {
        score += 300_000;
    }
    Some(score)
}

/// 查找目标应用隐藏在系统托盘中的主窗口（仅当目标应用当前没有任何可见用户窗口时返回，
/// 避免影响浏览器/编辑器等已有可见窗口时的多开行为）。
pub fn find_hidden_tray_window(target: &str, explicit_match_exe: Option<&str>) -> Option<isize> {
    let resolved_primary = resolve_match_target(target, None);
    let primary_norm = normalize_path_key(&resolved_primary);
    let primary_name = extract_file_name_lower(&resolved_primary);
    if primary_name.as_deref().is_some_and(is_generic_host_exe) {
        return None;
    }

    let extra_norm = explicit_match_exe
        .filter(|m| !m.trim().is_empty())
        .map(normalize_path_key);
    let extra_name = explicit_match_exe
        .filter(|m| !m.trim().is_empty())
        .and_then(extract_file_name_lower);

    let self_pid = unsafe { GetCurrentProcessId() };
    let mut pid_exe_cache: HashMap<u32, String> = HashMap::new();

    struct TraySearchCtx<'a> {
        self_pid: u32,
        primary_norm: &'a str,
        primary_name: Option<&'a str>,
        extra_norm: Option<&'a str>,
        extra_name: Option<&'a str>,
        pid_exe_cache: &'a mut HashMap<u32, String>,
        has_visible_match: bool,
        best_hidden: Option<(i64, isize)>,
    }

    unsafe extern "system" fn enum_tray_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut TraySearchCtx<'_>);
        if ctx.has_visible_match {
            return BOOL(0);
        }

        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == ctx.self_pid {
            return TRUE;
        }

        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let is_tool = (ex_style & WS_EX_TOOLWINDOW.0) != 0;
        let is_app = (ex_style & WS_EX_APPWINDOW.0) != 0;
        if is_tool && !is_app {
            return TRUE;
        }
        if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
            if !owner.0.is_null() && !is_app {
                return TRUE;
            }
        }

        let title_len = GetWindowTextLengthW(hwnd);
        if title_len <= 0 {
            return TRUE;
        }

        let exe_path = ctx
            .pid_exe_cache
            .entry(pid)
            .or_insert_with(|| query_process_exe_path(pid))
            .clone();
        let exe_name = extract_file_name_lower(&exe_path).unwrap_or_default();
        if exe_name.is_empty() || is_generic_host_exe(&exe_name) {
            return TRUE;
        }

        let mut title_buf = vec![0u16; (title_len + 1) as usize];
        let copied = GetWindowTextW(hwnd, &mut title_buf);
        if copied <= 0 {
            return TRUE;
        }
        let title = String::from_utf16_lossy(&title_buf[..copied as usize]);
        if title.trim().is_empty() {
            return TRUE;
        }

        let win_norm = normalize_path_key(&exe_path);
        let matched = window_matches_target(
            ctx.primary_norm,
            ctx.primary_name,
            &win_norm,
            &exe_name,
            &title,
        ) || ctx.extra_norm.map_or(false, |e_norm| {
            window_matches_target(e_norm, ctx.extra_name, &win_norm, &exe_name, &title)
        });
        if !matched {
            return TRUE;
        }

        let mut class_buf = [0u16; 128];
        let class_len = GetClassNameW(hwnd, &mut class_buf);
        let class_name = if class_len > 0 {
            String::from_utf16_lossy(&class_buf[..class_len as usize])
        } else {
            String::new()
        };
        if is_unsafe_force_show_class(&class_name) {
            return TRUE;
        }

        // 禁止唤醒被禁用的隐藏窗（避免唤出假死无响应壳窗）
        if !IsWindowEnabled(hwnd).as_bool() {
            return TRUE;
        }

        // 若该目标已有可见用户窗口，不拦截多开逻辑
        if IsWindowVisible(hwnd).as_bool() {
            let mut cloaked: u32 = 0;
            let is_cloaked = DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut c_void,
                size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked != 0;
            if !is_cloaked {
                ctx.has_visible_match = true;
                return BOOL(0);
            }
        }

        let mut rc = RECT::default();
        if GetWindowRect(hwnd, &mut rc).is_err() {
            return TRUE;
        }
        let w = rc.right - rc.left;
        let h = rc.bottom - rc.top;
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;

        if let Some(score) = score_hidden_tray_window_candidate(w, h, style, ex_style, true) {
            if ctx.best_hidden.map_or(true, |(best, _)| score > best) {
                ctx.best_hidden = Some((score, hwnd.0 as isize));
            }
        }
        TRUE
    }

    let mut ctx = TraySearchCtx {
        self_pid,
        primary_norm: &primary_norm,
        primary_name: primary_name.as_deref(),
        extra_norm: extra_norm.as_deref(),
        extra_name: extra_name.as_deref(),
        pid_exe_cache: &mut pid_exe_cache,
        has_visible_match: false,
        best_hidden: None,
    };

    unsafe {
        let _ = EnumWindows(Some(enum_tray_proc), LPARAM(&mut ctx as *mut _ as isize));
    }

    if ctx.has_visible_match {
        None
    } else {
        ctx.best_hidden.map(|(_, h)| h)
    }
}

/// 可靠的跨进程窗口激活与置顶（自动处理系统托盘隐藏窗显现、最小化还原与前台焦点限制）。
pub fn activate_window(hwnd_val: isize) -> Result<(), String> {
    if hwnd_val == 0 {
        return Err("无效的窗口句柄".to_string());
    }
    let hwnd = HWND(hwnd_val as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return Err("目标窗口已关闭".to_string());
        }

        if !IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }

        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }

        if SetForegroundWindow(hwnd).as_bool() && GetForegroundWindow() == hwnd {
            let _ = BringWindowToTop(hwnd);
            return Ok(());
        }

        // 回退 1：临时附着线程输入队列以获得前台切换许可
        let fg_hwnd = GetForegroundWindow();
        let my_tid = GetCurrentThreadId();
        let mut fg_pid: u32 = 0;
        let fg_tid = if fg_hwnd.0 != std::ptr::null_mut() {
            GetWindowThreadProcessId(fg_hwnd, Some(&mut fg_pid))
        } else {
            0
        };
        let mut target_pid: u32 = 0;
        let target_tid = GetWindowThreadProcessId(hwnd, Some(&mut target_pid));

        let attached_fg = fg_tid != 0 && fg_tid != my_tid && AttachThreadInput(my_tid, fg_tid, true).as_bool();
        let attached_target =
            target_tid != 0 && target_tid != my_tid && target_tid != fg_tid && AttachThreadInput(my_tid, target_tid, true).as_bool();

        if target_pid != 0 {
            let _ = AllowSetForegroundWindow(target_pid);
        }
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);

        if attached_target {
            let _ = AttachThreadInput(my_tid, target_tid, false);
        }
        if attached_fg {
            let _ = AttachThreadInput(my_tid, fg_tid, false);
        }

        if GetForegroundWindow() == hwnd {
            return Ok(());
        }

        // 回退 2：轻量释放一次虚拟 Alt 触发 Windows 解除前台锁，再尝试 SetForegroundWindow
        // VK_MENU (左 Alt) 不是扩展键，不附加 KEYEVENTF_EXTENDEDKEY
        let inputs = [
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_MENU,
                        dwFlags: KEYBD_EVENT_FLAGS(0),
                        ..Default::default()
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_MENU,
                        dwFlags: KEYEVENTF_KEYUP,
                        ..Default::default()
                    },
                },
            },
        ];
        SendInput(&inputs, size_of::<INPUT>() as i32);
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_matching_handles_exact_and_generic_hosts() {
        assert!(window_matches_target(
            r"c:\windows\system32\notepad.exe",
            Some("notepad.exe"),
            r"c:\windows\system32\notepad.exe",
            "notepad.exe",
            "Untitled - Notepad",
        ));

        // 同名非通用宿主（例如便携版更新路径差异）应允许匹配
        assert!(window_matches_target(
            r"d:\apps\code-old\code.exe",
            Some("code.exe"),
            r"d:\apps\code-new\code.exe",
            "code.exe",
            "main.rs - Visual Studio Code",
        ));

        // 通用宿主 explorer.exe 不可因不同路径误匹配
        assert!(!window_matches_target(
            r"c:\custom\explorer.exe",
            Some("explorer.exe"),
            r"c:\windows\explorer.exe",
            "explorer.exe",
            "Downloads",
        ));

        // UWP 计算器特殊兼容
        assert!(window_matches_target(
            r"c:\windows\system32\calc.exe",
            Some("calc.exe"),
            r"c:\windows\system32\applicationframehost.exe",
            "applicationframehost.exe",
            "计算器",
        ));
    }

    #[test]
    fn monitor_info_and_window_enumeration_smoke() {
        let (work, scale) = get_monitor_info_at_point(0, 0);
        assert!(work.width() > 0 && work.height() > 0);
        assert!(scale.is_finite() && scale >= 0.5 && scale <= 4.0);

        let self_pid = unsafe { GetCurrentProcessId() };
        let wins = enumerate_user_windows();
        assert!(wins.iter().all(|w| w.pid != self_pid));
    }

    #[test]
    fn fullscreen_and_exempt_list_rules_work() {
        let mon = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        assert!(is_rect_covering_monitor(mon, mon));
        assert!(is_rect_covering_monitor(
            ScreenRect { left: -1, top: 0, right: 1921, bottom: 1080 },
            mon
        ));
        assert!(!is_rect_covering_monitor(
            ScreenRect { left: 0, top: 0, right: 1920, bottom: 1032 },
            mon
        ));
        assert!(is_shell_desktop_class("Progman"));
        assert!(is_shell_desktop_class("WorkerW"));
        assert!(is_shell_desktop_class("Shell_TrayWnd"));
        assert!(!is_shell_desktop_class("UnrealWindow"));

        let black_list = vec!["game.exe".to_string(), "obs64.exe".to_string()];
        assert!(evaluate_exempt_rule("black", &black_list, true, true, "vlc.exe"));
        assert!(!evaluate_exempt_rule("black", &black_list, true, false, "vlc.exe"));
        assert!(evaluate_exempt_rule("black", &black_list, false, true, "GAME.exe"));
        assert!(!evaluate_exempt_rule("black", &black_list, false, true, "notepad.exe"));

        // 白名单模式：名单非空时仅名单内不豁免；名单为空时不锁死
        assert!(!evaluate_exempt_rule("white", &black_list, false, true, "game.exe"));
        assert!(evaluate_exempt_rule("white", &black_list, false, true, "notepad.exe"));
        assert!(!evaluate_exempt_rule("white", &[], false, true, "notepad.exe"));
    }

    #[test]
    fn map_windows_to_slots_includes_children() {
        let slots = vec![RingSlot {
            id: "parent-1".to_string(),
            label: "Parent".to_string(),
            action: SlotAction::LaunchApp {
                target: r"C:\Apps\parent.exe".to_string(),
                args: None,
                working_dir: None,
                match_exe: None,
                wake_hotkey: None,
            },
            enabled: true,
            icon_path: None,
            children: vec![RingSlot {
                id: "child-1".to_string(),
                label: "Child".to_string(),
                action: SlotAction::LaunchApp {
                    target: r"C:\Apps\child.exe".to_string(),
                    args: None,
                    working_dir: None,
                    match_exe: None,
                    wake_hotkey: None,
                },
                enabled: true,
                icon_path: None,
                children: Vec::new(),
            }],
        }];
        let wins = vec![
            WindowInfo {
                hwnd: 1,
                pid: 100,
                title: "Parent Win".to_string(),
                exe_path: r"C:\Apps\parent.exe".to_string(),
                exe_name: "parent.exe".to_string(),
                is_minimized: false,
                is_foreground: true,
            },
            WindowInfo {
                hwnd: 2,
                pid: 200,
                title: "Child Win".to_string(),
                exe_path: r"C:\Apps\child.exe".to_string(),
                exe_name: "child.exe".to_string(),
                is_minimized: false,
                is_foreground: false,
            },
        ];
        let map = map_windows_to_slots(&slots, &wins);
        assert_eq!(map.get("parent-1").map(|v| v.len()), Some(1));
        assert_eq!(map.get("child-1").map(|v| v.len()), Some(1));
    }

    #[test]
    fn hidden_tray_window_scoring_filters_helpers_and_prefers_main_window() {
        // 364x100 托盘通知小条应被过滤
        assert_eq!(
            score_hidden_tray_window_candidate(364, 100, 0x04C2_0000, 0x0020_0108, true),
            None
        );
        // 无标题隐藏窗应被过滤
        assert_eq!(
            score_hidden_tray_window_candidate(1440, 753, 0x06CF_0000, 0x0000_0100, false),
            None
        );
        // 工具窗应被过滤
        assert_eq!(
            score_hidden_tray_window_candidate(800, 600, 0x04C7_0000, WS_EX_TOOLWINDOW.0, true),
            None
        );
        // 800x600 非置顶主窗得分应高于同尺寸置顶浮窗与较小辅窗
        let main_score =
            score_hidden_tray_window_candidate(800, 600, 0x04C7_0000, 0x0020_0100, true).unwrap();
        let smaller_score =
            score_hidden_tray_window_candidate(716, 640, 0x04C7_0000, 0x0020_0100, true).unwrap();
        let topmost_score = score_hidden_tray_window_candidate(
            800,
            600,
            0x04C7_0000,
            0x0020_0100 | WS_EX_TOPMOST.0,
            true,
        )
        .unwrap();
        assert!(main_score > smaller_score);
        assert!(main_score > topmost_score);

        // Electron/Chromium 隐藏窗必须被拒绝强显，避免 QQNT 假死僵尸窗
        assert!(is_unsafe_force_show_class("Chrome_WidgetWin_1"));
        assert!(is_unsafe_force_show_class("Chrome_WidgetWin_0"));
        assert!(!is_unsafe_force_show_class("TXGuiFoundation"));
        assert!(!is_unsafe_force_show_class("FLUTTER_RUNNER_WIN32_WINDOW"));

        // 托盘按钮名称匹配、词边界防误匹配与系统内置按钮过滤
        assert!(tray_button_matches_app("QQ", "QQ", "qq"));
        assert!(tray_button_matches_app("QQ: DemoUser(12345)", "QQ", "qq"));
        assert!(!tray_button_matches_app("QQ音乐", "QQ", "qq"));
        assert!(tray_button_matches_app("QQ音乐", "QQ音乐 2", "qqmusic"));
        assert!(tray_button_matches_app("FlClash (Running)", "FlClash", "flclash"));
        assert!(!tray_button_matches_app("显示隐藏的图标", "QQ", "qq"));
        assert!(!tray_button_matches_app("音量 扬声器: 32%", "QQ", "qq"));
    }

    #[test]
    fn wake_hotkey_resolution_and_remembered_window_cache_work() {
        // QQ 默认解析为官方 Ctrl+Alt+Z 唤醒热键
        let qq_hk = resolve_effective_wake_hotkey(r"C:\Program Files\Tencent\QQNT\QQ.exe", None, None)
            .expect("qq.exe should resolve default Ctrl+Alt+Z");
        assert!(qq_hk.ctrl && qq_hk.alt && !qq_hk.shift && !qq_hk.win);
        assert_eq!(qq_hk.key_code, 0x5A);

        // 用户显式配置的 wake_hotkey 覆盖默认映射
        let custom = HotkeyBinding {
            ctrl: true,
            alt: false,
            shift: true,
            win: false,
            key_code: 0x51,
            display: "Ctrl+Shift+Q".to_string(),
        };
        let resolved =
            resolve_effective_wake_hotkey(r"C:\Apps\Demo\demo.exe", None, Some(&custom)).unwrap();
        assert_eq!(resolved, custom);

        // 记忆真主窗优先记录前台/非最小化主窗
        let mut cache = HashMap::new();
        record_visible_main_windows_into(
            &mut cache,
            &[
                WindowInfo {
                    hwnd: 10,
                    pid: 500,
                    title: "QQMusic Min".to_string(),
                    exe_path: r"C:\Apps\QQMusic.exe".to_string(),
                    exe_name: "qqmusic.exe".to_string(),
                    is_minimized: true,
                    is_foreground: false,
                },
                WindowInfo {
                    hwnd: 20,
                    pid: 500,
                    title: "QQMusic Main".to_string(),
                    exe_path: r"C:\Apps\QQMusic.exe".to_string(),
                    exe_name: "qqmusic.exe".to_string(),
                    is_minimized: false,
                    is_foreground: true,
                },
            ],
        );
        assert_eq!(
            cache.get("qqmusic.exe"),
            Some(&RememberedWindow { hwnd: 20, pid: 500 })
        );
    }
}
