#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod engine;
mod filebutler;
mod hook;
mod launcher;
mod modules;
mod polar;
mod quick_search;
mod recommendations;
mod search_overlay;
mod settings;
mod stacky;
mod tray;
mod update_window;
mod updater;
mod win32;

use crate::config::{
    default_config_path, load_or_init_config, normalize_root_path, save_config_atomic, AppConfig,
    SlotSourceMode, TriggerMode,
};
use crate::launcher::expand_env_vars;
use std::io::Write;
use tempfile::NamedTempFile;
use crate::engine::window::{
    create_overlay_window, destroy_overlay_window, handle_escape_submodal,
    handle_outside_click_from_hook, handle_wheel_from_hook, hide_overlay_animated,
    hide_overlay_immediately, is_overlay_created, is_overlay_visible, release_hold_and_close,
    show_overlay_at, show_overlay_with_toast, sync_overlay_from_config, toggle_overlay_at,
    AppSharedContext,
};
use crate::hook::{HookController, HookEvent};
use crate::search_overlay::{
    destroy_search_overlay, hide_search_overlay, init_search_overlay_host, open_search_overlay,
    SearchOverlayContext,
};
use crate::settings::{
    cancel_settings_recording_if_active, destroy_settings_window, init_settings_host,
    open_settings_window, refresh_settings_window, SettingsContext,
};
use crate::tray::{
    is_autostart_enabled, set_autostart_enabled, show_tray_context_menu, TrayController,
    TRAY_CMD_AUTOSTART, TRAY_CMD_CHECK_UPDATE, TRAY_CMD_OPEN_SETTINGS, TRAY_CMD_QUIT,
    TRAY_CMD_TOGGLE_OVERLAY, TRAY_CMD_TOGGLE_PAUSE, TRAY_CMD_TOGGLE_STACKY, WM_ONERING_TRAY,
};
use crate::update_window::{
    destroy_update_window, init_update_window_host, open_update_window_and_check,
    refresh_update_window_theme, UpdateWindowContext,
};
use crate::win32::dwm_preview;
use crate::win32::windows::get_cursor_pos;
use parking_lot::Mutex;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use windows::core::w;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, KillTimer,
    LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW, SetCursor, SetTimer,
    TranslateMessage, HTCLIENT, IDC_ARROW, MSG, WM_APP, WM_CLOSE, WM_DESTROY, WM_ENDSESSION,
    WM_LBUTTONUP, WM_QUIT, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW,
    WS_POPUP,
};

const WM_ONERING_HOOK_WAKE: u32 = WM_APP + 12;
const TIMER_DEFERRED_INIT_ID: usize = 101;
const TIMER_DEFERRED_INIT_MS: u32 = 25;

struct AppRuntime {
    msg_hwnd: HWND,
    config: Arc<Mutex<AppConfig>>,
    config_path: PathBuf,
    hook: Arc<HookController>,
    hook_rx: Receiver<HookEvent>,
    tray: Option<TrayController>,
    first_run_welcome: bool,
    shutting_down: bool,
}

thread_local! {
    static APP_RUNTIME: RefCell<Option<AppRuntime>> = const { RefCell::new(None) };
}

/// 幂等惰性创建轮盘分层窗口（在主消息循环进入空闲后再触发，或首次呼出时按需补建），
/// 确保程序启动后毫秒级进入 `GetMessageW` 立即撤销系统 `IDC_APPSTARTING` 等待光圈。
fn ensure_overlay_initialized() {
    if is_overlay_created() {
        return;
    }
    let init_args = APP_RUNTIME.with(|cell| {
        cell.try_borrow().ok().and_then(|g| {
            g.as_ref().and_then(|rt| {
                if rt.shutting_down {
                    None
                } else {
                    Some((
                        Arc::clone(&rt.config),
                        rt.config_path.clone(),
                        Arc::clone(&rt.hook),
                    ))
                }
            })
        })
    });
    if let Some((config, config_path, hook)) = init_args {
        if let Err(e) = create_overlay_window(AppSharedContext {
            config,
            config_path,
            hook,
            on_open_settings: Box::new(open_settings_safely),
            on_open_search: Box::new(open_search_safely),
        }) {
            eprintln!("[OneRing] {e}");
        }
    }
}

/// 退出前第一时间零死锁停止钩子，再停定时器并清理托盘图标，绝不被 `Shell_NotifyIconW` 拖慢钩子卸载。
fn begin_graceful_shutdown() {
    let (hook_to_stop, msg_hwnd) = APP_RUNTIME.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(rt) = guard.as_mut() {
                rt.shutting_down = true;
                return (Some(Arc::clone(&rt.hook)), Some(rt.msg_hwnd));
            }
        }
        (None, None)
    });
    if let Some(hook) = hook_to_stop {
        hook.stop();
    }
    if let Some(hwnd) = msg_hwnd {
        unsafe {
            let _ = KillTimer(hwnd, TIMER_DEFERRED_INIT_ID);
        }
    }
    APP_RUNTIME.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(rt) = guard.as_mut() {
                if let Some(mut tray) = rt.tray.take() {
                    tray.remove_icon();
                }
            }
        }
    });
}

fn open_settings_safely() {
    hide_overlay_immediately();
    hide_search_overlay();
    open_settings_window();
}

fn open_search_safely(initial_char: Option<char>) {
    hide_overlay_immediately();
    open_search_overlay(initial_char);
}

fn open_update_safely() {
    hide_overlay_immediately();
    hide_search_overlay();
    open_update_window_and_check();
}

fn drain_hook_events() {
    let mut events = Vec::new();
    let mut mode = TriggerMode::Toggle;
    let mut is_shutting_down = false;
    APP_RUNTIME.with(|cell| {
        if let Ok(guard) = cell.try_borrow() {
            if let Some(rt) = guard.as_ref() {
                is_shutting_down = rt.shutting_down;
                if !is_shutting_down {
                    mode = rt.config.lock().trigger.mode.clone();
                    while let Ok(ev) = rt.hook_rx.try_recv() {
                        events.push(ev);
                    }
                }
            }
        }
    });
    if is_shutting_down || events.is_empty() {
        return;
    }

    ensure_overlay_initialized();

    for ev in events {
        match ev {
            HookEvent::TriggerDown { x, y } => match mode {
                TriggerMode::Hold => show_overlay_at(x, y),
                TriggerMode::Toggle => toggle_overlay_at(x, y),
            },
            HookEvent::TriggerUp => {
                if mode == TriggerMode::Hold && is_overlay_visible() {
                    release_hold_and_close();
                }
            }
            HookEvent::Wheel { delta } => {
                handle_wheel_from_hook(delta);
            }
            HookEvent::OutsideClick { x, y } => {
                handle_outside_click_from_hook(x, y);
            }
            HookEvent::EscapeSubmodal => {
                handle_escape_submodal();
            }
            HookEvent::Cancel => {
                hide_overlay_animated();
            }
            HookEvent::BeginTypeToSearch { ch } => {
                open_search_safely(Some(ch));
            }
        }
    }
}

fn handle_tray_message(lparam: LPARAM) {
    let event = (lparam.0 & 0xFFFF) as u32;
    if event == WM_LBUTTONUP {
        open_settings_safely();
        return;
    }
    if event == WM_RBUTTONUP {
        // 先取消设置窗可能残留的热键录制临时暂停态，确保托盘菜单读到的是用户的真实持久暂停态
        cancel_settings_recording_if_active();
        // 先取出 HWND 与当前暂停态并立即释放 APP_RUNTIME 借用，防止 TrackPopupMenuEx 模态循环期间重入触发 RefCell panic
        let tray_info = APP_RUNTIME.with(|cell| {
            cell.try_borrow().ok().and_then(|g| {
                g.as_ref().and_then(|rt| {
                    let (stacky_mode, stacky_available) = {
                        let cfg = rt.config.lock();
                        let mode = cfg.slot_source == SlotSourceMode::Stacky;
                        let avail = crate::stacky::probe_stacky_status(&cfg.stacky)
                            .error
                            .is_none();
                        (mode, avail)
                    };
                    rt.tray
                        .as_ref()
                        .map(|t| (t.hwnd(), rt.hook.is_paused(), stacky_mode, stacky_available))
                })
            })
        });
        let Some((hwnd, paused, stacky_mode, stacky_available)) = tray_info else {
            return;
        };
        let cmd = show_tray_context_menu(hwnd, paused, stacky_mode, stacky_available);
        match cmd {
            TRAY_CMD_OPEN_SETTINGS => open_settings_safely(),
            TRAY_CMD_TOGGLE_OVERLAY => {
                ensure_overlay_initialized();
                let (x, y) = get_cursor_pos();
                toggle_overlay_at(x, y);
            }
            TRAY_CMD_TOGGLE_STACKY => {
                let save_info = APP_RUNTIME.with(|cell| {
                    cell.try_borrow().ok().and_then(|g| {
                        g.as_ref().and_then(|rt| {
                            let mut cfg = rt.config.lock();
                            let next_mode = match cfg.slot_source {
                                SlotSourceMode::Standalone => SlotSourceMode::Stacky,
                                SlotSourceMode::Stacky => SlotSourceMode::Standalone,
                            };
                            if next_mode == SlotSourceMode::Stacky
                                && crate::stacky::probe_stacky_status(&cfg.stacky)
                                    .error
                                    .is_some()
                            {
                                return None;
                            }
                            cfg.slot_source = next_mode;
                            cfg.normalize();
                            Some((rt.config_path.clone(), cfg.clone()))
                        })
                    })
                });
                if let Some((path, snapshot)) = save_info {
                    let _ = save_config_atomic(&path, &snapshot);
                    sync_overlay_from_config();
                    refresh_settings_window();
                }
            }
            TRAY_CMD_TOGGLE_PAUSE => {
                let next_paused = APP_RUNTIME.with(|cell| {
                    cell.try_borrow().ok().and_then(|g| {
                        g.as_ref().map(|rt| {
                            let next = !rt.hook.is_paused();
                            rt.hook.set_paused(next);
                            if let Some(tray) = rt.tray.as_ref() {
                                tray.set_paused_tip(next);
                            }
                            next
                        })
                    })
                });
                if next_paused == Some(true) && is_overlay_visible() {
                    hide_overlay_animated();
                }
                refresh_settings_window();
            }
            TRAY_CMD_AUTOSTART => {
                let target = !is_autostart_enabled();
                let _ = set_autostart_enabled(target);
            }
            TRAY_CMD_CHECK_UPDATE => {
                open_update_safely();
            }
            TRAY_CMD_QUIT => {
                begin_graceful_shutdown();
                unsafe {
                    PostQuitMessage(0);
                }
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn msg_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_SETCURSOR {
        if ((lparam.0 & 0xFFFF) as u16 as u32) == HTCLIENT {
            if let Ok(cur) = LoadCursorW(None, IDC_ARROW) {
                SetCursor(cur);
            }
            return LRESULT(1);
        }
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    if msg == WM_TIMER && wparam.0 == TIMER_DEFERRED_INIT_ID {
        let _ = KillTimer(hwnd, TIMER_DEFERRED_INIT_ID);
        ensure_overlay_initialized();
        let should_welcome = APP_RUNTIME.with(|cell| {
            cell.try_borrow_mut()
                .ok()
                .and_then(|mut g| {
                    g.as_mut().map(|rt| {
                        let flag = rt.first_run_welcome;
                        rt.first_run_welcome = false;
                        flag
                    })
                })
                .unwrap_or(false)
        });
        if should_welcome {
            let (x, y) = get_cursor_pos();
            show_overlay_with_toast(
                x,
                y,
                "已就绪 · 鼠标侧键 X1 呼出 · 拖入应用添加 · 右键圆心进设置".to_string(),
            );
        }
        return LRESULT(0);
    }
    if msg == WM_ONERING_HOOK_WAKE {
        drain_hook_events();
        return LRESULT(0);
    }
    if msg == WM_ONERING_TRAY {
        handle_tray_message(lparam);
        return LRESULT(0);
    }
    if msg == WM_CLOSE {
        begin_graceful_shutdown();
        PostQuitMessage(0);
        return LRESULT(0);
    }
    if msg == WM_ENDSESSION {
        if wparam.0 != 0 {
            begin_graceful_shutdown();
        }
        return LRESULT(0);
    }
    if msg == WM_DESTROY {
        begin_graceful_shutdown();
        return LRESULT(0);
    }

    let is_taskbar_created = APP_RUNTIME.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|g| {
                g.as_ref()
                    .and_then(|rt| rt.tray.as_ref())
                    .map(|t| t.taskbar_created_msg != 0 && msg == t.taskbar_created_msg)
            })
            .unwrap_or(false)
    });
    if is_taskbar_created {
        APP_RUNTIME.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(rt) = guard.as_mut() {
                    let paused = rt.hook.is_paused();
                    if let Some(tray) = rt.tray.as_mut() {
                        let _ = tray.add_icon();
                        tray.set_paused_tip(paused);
                    }
                }
            }
        });
        return LRESULT(0);
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn handle_installer_cli_with(
    args: &[String],
    appdata_dir: &std::path::Path,
    config_path_override: Option<&std::path::Path>,
) -> Option<i32> {
    if args.is_empty() {
        return None;
    }
    match args[0].as_str() {
        "--set-data-dir" => {
            let Some(raw) = args.get(1) else {
                return Some(1);
            };
            Some(apply_installer_data_dir(raw, appdata_dir).map(|_| 0).unwrap_or(1))
        }
        "--set-install-search" => {
            let mut include_default: Option<bool> = None;
            let mut extra_root: Option<String> = None;
            let mut i = 1;
            while i < args.len() {
                let arg = &args[i];
                if let Some(v) = arg.strip_prefix("--include-default=") {
                    include_default = match v.trim() {
                        "1" | "true" | "TRUE" => Some(true),
                        "0" | "false" | "FALSE" => Some(false),
                        _ => return Some(1),
                    };
                } else if let Some(v) = arg.strip_prefix("--extra-root=") {
                    extra_root = Some(v.to_string());
                } else if arg == "--extra-root" {
                    let Some(next) = args.get(i + 1) else {
                        return Some(1);
                    };
                    extra_root = Some(next.clone());
                    i += 1;
                } else {
                    return Some(1);
                }
                i += 1;
            }
            let Some(inc) = include_default else {
                return Some(1);
            };
            let cfg_path = config_path_override
                .map(PathBuf::from)
                .unwrap_or_else(default_config_path);
            Some(
                apply_installer_search_preset(&cfg_path, inc, extra_root.as_deref())
                    .map(|_| 0)
                    .unwrap_or(1),
            )
        }
        _ => None,
    }
}

fn apply_installer_data_dir(raw: &str, appdata_dir: &std::path::Path) -> Result<(), String> {
    let expanded = expand_env_vars(raw.trim().trim_matches('"'));
    let normalized = normalize_root_path(&expanded);
    if normalized.is_empty() {
        return Err("数据目录为空".to_string());
    }
    let default_dir = appdata_dir.join("OneRing");
    let pointer_file = default_dir.join("datadir.txt");
    let default_norm = normalize_root_path(&default_dir.to_string_lossy());

    if normalized.eq_ignore_ascii_case(&default_norm)
        || normalized.to_lowercase() == default_norm.to_lowercase()
    {
        if pointer_file.exists() {
            std::fs::remove_file(&pointer_file)
                .map_err(|e| format!("移除 datadir.txt 失败: {e}"))?;
        }
        return Ok(());
    }

    let target = PathBuf::from(&normalized);
    std::fs::create_dir_all(&target)
        .map_err(|e| format!("无法创建数据目录 {}: {e}", target.display()))?;
    // 探测真实可写权限，防止写入无效重定向指针
    NamedTempFile::new_in(&target)
        .map_err(|e| format!("数据目录不可写 {}: {e}", target.display()))?;

    std::fs::create_dir_all(&default_dir)
        .map_err(|e| format!("无法创建配置元目录 {}: {e}", default_dir.display()))?;
    let mut tmp = NamedTempFile::new_in(&default_dir)
        .map_err(|e| format!("创建 datadir.txt 临时文件失败: {e}"))?;
    tmp.write_all(normalized.as_bytes())
        .and_then(|_| tmp.flush())
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|e| format!("写入 datadir.txt 失败: {e}"))?;
    tmp.persist(&pointer_file)
        .map_err(|e| format!("原子落盘 datadir.txt 失败: {}", e.error))?;
    Ok(())
}

fn apply_installer_search_preset(
    config_path: &std::path::Path,
    include_default_roots: bool,
    extra_root: Option<&str>,
) -> Result<(), String> {
    let mut cfg = load_or_init_config(config_path);
    cfg.quick_search.include_default_roots = include_default_roots;
    if let Some(raw) = extra_root {
        let norm = normalize_root_path(&expand_env_vars(raw.trim().trim_matches('"')));
        if !norm.is_empty() {
            cfg.quick_search.extra_roots.push(norm);
        }
    }
    cfg.normalize();
    save_config_atomic(config_path, &cfg)
}

fn try_handle_installer_cli_args() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        return None;
    }
    let appdata = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(|p| PathBuf::from(p).join("AppData").join("Roaming"))
        })
        .unwrap_or_else(|| PathBuf::from("."));
    handle_installer_cli_with(&args, &appdata, None)
}

fn main() {
    if let Some(exit_code) = try_handle_installer_cli_args() {
        std::process::exit(exit_code);
    }

    unsafe {
        // Per-Monitor V2 DPI Awareness（与 manifest 双重保障）
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        // 单实例互斥锁保护
        let mutex = CreateMutexW(None, false, w!("Local\\OneRingSingleInstanceMutex"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(h) = mutex {
                let _ = CloseHandle(h);
            }
            return;
        }
        let mutex_handle = mutex.ok();

        // 主线程 STA OLE 初始化（支持原生 OLE IDropTarget 与 ShellExecute/COM 快捷方式解析）
        let ole_ok = OleInitialize(None).is_ok();

        let config_path = default_config_path();
        let is_first_run = !config_path.exists();
        let loaded_cfg = load_or_init_config(&config_path);
        let initial_trigger = loaded_cfg.trigger.clone();
        let initial_type_to_search = loaded_cfg.filebutler.type_to_search;
        let shared_cfg = Arc::new(Mutex::new(loaded_cfg));

        let Ok(hinstance) = GetModuleHandleW(None) else {
            if ole_ok {
                OleUninitialize();
            }
            if let Some(h) = mutex_handle {
                let _ = CloseHandle(h);
            }
            return;
        };

        let msg_cls = w!("OneRingMsgHostWnd");
        let hcursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(msg_wnd_proc),
            hInstance: hinstance.into(),
            hCursor: hcursor,
            lpszClassName: msg_cls,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        // 使用隐藏顶层工具窗口（而非 HWND_MESSAGE），确保 explorer.exe 重启后仍能收到 TaskbarCreated 广播
        let Ok(msg_hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            msg_cls,
            w!("OneRing Host"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            hinstance,
            None,
        ) else {
            if ole_ok {
                OleUninitialize();
            }
            if let Some(h) = mutex_handle {
                let _ = CloseHandle(h);
            }
            return;
        };

        // 启动低级钩子线程并绑定零延迟唤醒消息
        let hook_pair = HookController::start(initial_trigger);
        let (hook_ctrl, hook_rx) = match hook_pair {
            Ok((h, rx)) => (Arc::new(h), rx),
            Err(e) => {
                eprintln!("[OneRing] {e}");
                let _ = DestroyWindow(msg_hwnd);
                if ole_ok {
                    OleUninitialize();
                }
                if let Some(h) = mutex_handle {
                    let _ = CloseHandle(h);
                }
                return;
            }
        };
        hook_ctrl.set_notify_window(msg_hwnd.0 as isize, WM_ONERING_HOOK_WAKE);
        hook_ctrl.set_type_to_search(initial_type_to_search);

        // 仅注册检索浮层上下文（惰性初始化 D2D/DWrite 与后台线程，零启动开销）
        init_search_overlay_host(SearchOverlayContext {
            config: Arc::clone(&shared_cfg),
        });

        // 仅注册更新弹窗上下文（惰性初始化 D2D/DWrite，零启动开销与零后台轮询）
        let quit_hwnd_raw = msg_hwnd.0 as isize;
        init_update_window_host(UpdateWindowContext {
            config: Arc::clone(&shared_cfg),
            config_path: config_path.clone(),
            on_request_quit: Box::new(move || {
                let _ = PostMessageW(
                    HWND(quit_hwnd_raw as *mut std::ffi::c_void),
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }),
        });

        // 仅注册设置窗口上下文（零 D2D/DWrite 启动开销）
        let cfg_for_settings_cb = Arc::clone(&shared_cfg);
        let hook_for_settings_cb = Arc::clone(&hook_ctrl);
        let _ = init_settings_host(SettingsContext {
            config: Arc::clone(&shared_cfg),
            config_path: config_path.clone(),
            hook: Arc::clone(&hook_ctrl),
            on_config_changed: Box::new(move || {
                let tts = cfg_for_settings_cb.lock().filebutler.type_to_search;
                hook_for_settings_cb.set_type_to_search(tts);
                sync_overlay_from_config();
                refresh_update_window_theme();
                crate::search_overlay::notify_search_engine_config_changed();
            }),
            on_pause_changed: Box::new(|paused| {
                APP_RUNTIME.with(|cell| {
                    if let Ok(guard) = cell.try_borrow() {
                        if let Some(rt) = guard.as_ref() {
                            if let Some(tray) = rt.tray.as_ref() {
                                tray.set_paused_tip(paused);
                            }
                        }
                    }
                });
                if paused && is_overlay_visible() {
                    hide_overlay_animated();
                }
            }),
            on_open_search: Arc::new(|| {
                open_search_safely(None);
            }),
            on_check_update: Arc::new(open_update_safely),
        });

        // 注册原生 Win32 系统托盘
        let tray = match TrayController::create(msg_hwnd) {
            Ok(t) => Some(t),
            Err(e) => {
                eprintln!("[OneRing] {e}");
                None
            }
        };

        APP_RUNTIME.with(|cell| {
            *cell.borrow_mut() = Some(AppRuntime {
                msg_hwnd,
                config: Arc::clone(&shared_cfg),
                config_path,
                hook: Arc::clone(&hook_ctrl),
                hook_rx,
                tray,
                first_run_welcome: is_first_run,
                shutting_down: false,
            });
        });

        // 轮盘 D2D/DWrite 窗口与后台图标预热延迟到消息循环首次进入空闲后执行，
        // 使主线程在启动后毫秒级进入 GetMessageW，立即消除 Windows 启动转圈光标。
        let _ = SetTimer(msg_hwnd, TIMER_DEFERRED_INIT_ID, TIMER_DEFERRED_INIT_MS, None);

        // 主消息循环（事件驱动阻塞，待机 0% CPU）
        let mut msg = MSG::default();
        loop {
            let gm = GetMessageW(&mut msg, None, 0, 0);
            if gm.0 <= 0 {
                break;
            }
            if msg.message == WM_QUIT {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // 严格有序清理：第一优先立即停止并卸载低级钩子，再关托盘、DWM 预览与各窗口
        hook_ctrl.stop();
        begin_graceful_shutdown();
        APP_RUNTIME.with(|cell| {
            let _ = cell.borrow_mut().take();
        });
        dwm_preview::shutdown();
        destroy_search_overlay();
        destroy_update_window();
        destroy_settings_window();
        destroy_overlay_window();
        drop(hook_ctrl);
        let _ = DestroyWindow(msg_hwnd);
        if ole_ok {
            OleUninitialize();
        }
        if let Some(h) = mutex_handle {
            let _ = CloseHandle(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn installer_cli_set_data_dir_and_search_preset_work() {
        let dir = tempdir().unwrap();
        let appdata = dir.path().join("AppData");
        let custom_data = dir.path().join("CustomData");
        let custom_data_str = custom_data.to_string_lossy().to_string();

        // 1. 设置自定义数据目录 -> 创建 UTF-8 datadir.txt 指针
        let args = vec!["--set-data-dir".to_string(), custom_data_str.clone()];
        assert_eq!(handle_installer_cli_with(&args, &appdata, None), Some(0));
        let pointer = appdata.join("OneRing").join("datadir.txt");
        assert!(pointer.is_file());
        let saved = std::fs::read_to_string(&pointer).unwrap();
        assert_eq!(saved, normalize_root_path(&custom_data_str));

        // 2. 切回默认 %APPDATA%\OneRing -> 删除指针
        let default_dir_str = appdata.join("OneRing").to_string_lossy().to_string();
        let reset_args = vec!["--set-data-dir".to_string(), default_dir_str];
        assert_eq!(handle_installer_cli_with(&reset_args, &appdata, None), Some(0));
        assert!(!pointer.exists());

        // 3. 设置安装期检索范围 -> 保留原有槽位并正确写入 include_default_roots 与 extra_root
        let cfg_path = custom_data.join("config.json");
        let mut init_cfg = AppConfig::default();
        let orig_slots_len = init_cfg.slots.len();
        init_cfg.normalize();
        save_config_atomic(&cfg_path, &init_cfg).unwrap();

        let work_dir = dir.path().join("Work");
        std::fs::create_dir_all(&work_dir).unwrap();
        let search_args = vec![
            "--set-install-search".to_string(),
            "--include-default=0".to_string(),
            format!("--extra-root={}", work_dir.display()),
        ];
        assert_eq!(
            handle_installer_cli_with(&search_args, &appdata, Some(&cfg_path)),
            Some(0)
        );
        let reloaded = load_or_init_config(&cfg_path);
        assert!(!reloaded.quick_search.include_default_roots);
        assert_eq!(reloaded.quick_search.extra_roots.len(), 1);
        assert_eq!(
            reloaded.quick_search.extra_roots[0],
            normalize_root_path(&work_dir.to_string_lossy())
        );
        assert_eq!(reloaded.slots.len(), orig_slots_len);

        // 4. 非安装参数不拦截
        assert_eq!(
            handle_installer_cli_with(&["--unknown".to_string()], &appdata, None),
            None
        );
        // 5. 无效布尔值返回退出码 1
        let bad_args = vec![
            "--set-install-search".to_string(),
            "--include-default=maybe".to_string(),
        ];
        assert_eq!(
            handle_installer_cli_with(&bad_args, &appdata, Some(&cfg_path)),
            Some(1)
        );
    }
}
