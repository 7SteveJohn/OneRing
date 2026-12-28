use crate::config::{find_slot, save_config_atomic, AppConfig, SlotSourceMode, ThemeMode};
use crate::engine::layout::WheelMetrics;
use crate::engine::renderer::WheelRenderer;
use crate::engine::state::{StateEffect, WheelState};
use crate::hook::HookController;
use crate::modules::dispatch_action;
use crate::polar::{compute_overlay_placement, compute_overlay_size_logical, ScreenRect};
use crate::stacky::{read_stacky_file_stamp, resolve_effective_slots, StackyFileStamp};
use crate::win32::backdrop::capture_desktop_blurred;
use crate::win32::dwm_preview::{hide_preview, show_preview, PreviewShowRequest};
use crate::win32::icons::prewarm_icons;
use crate::win32::windows::{
    activate_window, enumerate_user_windows, find_hidden_tray_window, find_remembered_tray_window,
    get_monitor_info_at_point, has_any_process_window_for_target, map_windows_to_slots,
    resolve_effective_wake_hotkey, send_wake_hotkey, try_invoke_tray_icon,
};
use parking_lot::Mutex;
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use windows::core::{implement, w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, POINTL, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{
    IDataObject, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, TYMED_HGLOBAL,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{
    SetProcessWorkingSetSizeEx, SETPROCESSWORKINGSETSIZEEX_FLAGS,
};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
    REG_VALUE_TYPE,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::Input::Ime::{
    ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, ImmSetCandidateWindow,
    ImmSetCompositionWindow, CANDIDATEFORM, CFS_CANDIDATEPOS, CFS_POINT, COMPOSITIONFORM,
    GCS_COMPSTR, GCS_RESULTSTR,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetKeyState, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE,
    TRACKMOUSEEVENT, VK_BACK, VK_CONTROL, VK_DELETE, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT,
    VK_RETURN, VK_RIGHT,
};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    EndMenu, GetWindowLongPtrW, KillTimer, LoadCursorW, LoadIconW, PostMessageW, RegisterClassW,
    SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    TrackPopupMenuEx, GWL_EXSTYLE, HTCLIENT, HWND_TOPMOST, IDC_ARROW, IDC_HAND, IDC_IBEAM,
    IDI_APPLICATION, MF_SEPARATOR, MF_STRING, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, TPM_RETURNCMD, TPM_RIGHTBUTTON, WA_INACTIVE,
    WM_ACTIVATE, WM_CANCELMODE, WM_CAPTURECHANGED, WM_CHAR, WM_DESTROY, WM_IME_COMPOSITION,
    WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_NULL, WM_RBUTTONDOWN, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayCursorKind {
    Arrow,
    Hand,
    IBeam,
}

/// 纯函数：依据轮盘当前交互状态决定客户区应显示的 Win32 光标形态，
/// 保证命中客户区时总是显式设置明确光标而绝不残留系统启动等待光圈。
pub fn select_overlay_cursor_kind(
    is_editing: bool,
    is_dragging: bool,
    hovered_interactive: bool,
) -> OverlayCursorKind {
    if is_dragging {
        return OverlayCursorKind::Arrow;
    }
    if is_editing {
        return OverlayCursorKind::IBeam;
    }
    if hovered_interactive {
        OverlayCursorKind::Hand
    } else {
        OverlayCursorKind::Arrow
    }
}

unsafe fn apply_overlay_cursor(kind: OverlayCursorKind) {
    let cursor_id = match kind {
        OverlayCursorKind::Arrow => IDC_ARROW,
        OverlayCursorKind::Hand => IDC_HAND,
        OverlayCursorKind::IBeam => IDC_IBEAM,
    };
    if let Ok(cur) = LoadCursorW(None, cursor_id).or_else(|_| LoadCursorW(None, IDC_ARROW)) {
        SetCursor(cur);
    }
}

const TIMER_ANIM_ID: usize = 1;
const TIMER_ANIM_INTERVAL_MS: u32 = 16;
const CF_HDROP_ID: u16 = 15;

const CMD_LAUNCH: usize = 1001;
const CMD_RENAME: usize = 1002;
const CMD_UNGROUP: usize = 1003;
const CMD_OPEN_FOLDER: usize = 1004;
const CMD_REMOVE: usize = 1005;
const CMD_DISMISS_RECOMMENDATION: usize = 1006;

/// 计算清澈液态玻璃的 DPI 自适应散焦参数 `(blur_radius, passes)`：
/// 全分辨率轻度 2-pass 散焦（100% DPI 约 7px，125% 约 9px，150% 约 11px，钳位 5..=12px），
/// 兼顾 2~4ms 极速呼出与清澈流动的光学玻璃层次，避免糊成死灰泥。
pub fn crystal_glass_blur_params(scale_factor: f64) -> (usize, usize) {
    let scale = if scale_factor.is_finite() && scale_factor > 0.25 {
        scale_factor
    } else {
        1.0
    };
    let radius = (7.0 * scale).round().clamp(5.0, 12.0) as usize;
    (radius, 2)
}

pub struct AppSharedContext {
    pub config: Arc<Mutex<AppConfig>>,
    pub config_path: PathBuf,
    pub hook: Arc<HookController>,
    pub on_open_settings: Box<dyn Fn() + 'static>,
    pub on_open_search: Box<dyn Fn(Option<char>) + 'static>,
}

/// 读取 Windows 系统应用主题（AppsUseLightTheme == 0 视为深色）。
pub fn resolve_is_dark(mode: &ThemeMode) -> bool {
    match mode {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => unsafe {
            let mut hkey = HKEY::default();
            let subkey = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
            if RegOpenKeyExW(HKEY_CURRENT_USER, subkey, 0, KEY_READ, &mut hkey).is_err() {
                return true;
            }
            let val_name = w!("AppsUseLightTheme");
            let mut val_type = REG_VALUE_TYPE::default();
            let mut data: u32 = 0;
            let mut size = std::mem::size_of::<u32>() as u32;
            let ok = RegQueryValueExW(
                hkey,
                val_name,
                None,
                Some(&mut val_type),
                Some(&mut data as *mut u32 as *mut u8),
                Some(&mut size),
            )
            .is_ok();
            let _ = RegCloseKey(hkey);
            if ok && val_type == REG_DWORD {
                data == 0
            } else {
                true
            }
        },
    }
}

pub struct OverlayHost {
    pub hwnd: HWND,
    state: WheelState,
    renderer: WheelRenderer,
    ctx: AppSharedContext,
    timer_running: bool,
    tracking_leave: bool,
    last_tick: Instant,
    ime_anchor_logical: (f32, f32),
    drop_registered: bool,
    stacky_stamp: Option<StackyFileStamp>,
    loaded_source: SlotSourceMode,
    prewarmed_parent_ids: std::collections::HashSet<String>,
}

thread_local! {
    static OVERLAY_HOST: RefCell<Option<OverlayHost>> = const { RefCell::new(None) };
}

#[implement(IDropTarget)]
struct WheelDropTarget {
    hwnd: HWND,
    accept_drop: Cell<bool>,
}

fn hdrop_formatetc() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP_ID,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

impl WheelDropTarget {
    fn screen_to_logical(&self, pt: &POINTL) -> (f32, f32) {
        let mut cpt = POINT { x: pt.x, y: pt.y };
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut cpt);
        }
        OVERLAY_HOST.with(|cell| {
            if let Ok(guard) = cell.try_borrow() {
                if let Some(host) = guard.as_ref() {
                    let s = host.state.scale_factor.max(0.5) as f32;
                    return (cpt.x as f32 / s, cpt.y as f32 / s);
                }
            }
            (cpt.x as f32, cpt.y as f32)
        })
    }
}

impl IDropTarget_Impl for WheelDropTarget_Impl {
    fn DragEnter(
        &self,
        pdataobj: Option<&IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let fmt = hdrop_formatetc();
        let is_read_only = OVERLAY_HOST.with(|cell| {
            cell.try_borrow()
                .ok()
                .and_then(|g| g.as_ref().map(|h| h.state.slots_read_only))
                .unwrap_or(false)
        });
        let can_accept =
            !is_read_only && pdataobj.is_some_and(|obj| unsafe { obj.QueryGetData(&fmt).is_ok() });
        self.accept_drop.set(can_accept);
        if can_accept {
            let (mx, my) = self.screen_to_logical(pt);
            OVERLAY_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.handle_ole_drag_over(mx, my);
                    }
                }
            });
        }
        unsafe {
            if !pdweffect.is_null() {
                *pdweffect = if can_accept {
                    DROPEFFECT_COPY
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let can_accept = self.accept_drop.get();
        if can_accept {
            let (mx, my) = self.screen_to_logical(pt);
            OVERLAY_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.handle_ole_drag_over(mx, my);
                    }
                }
            });
        }
        unsafe {
            if !pdweffect.is_null() {
                *pdweffect = if can_accept {
                    DROPEFFECT_COPY
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        self.accept_drop.set(false);
        OVERLAY_HOST.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(host) = guard.as_mut() {
                    host.handle_ole_drag_leave();
                }
            }
        });
        Ok(())
    }

    fn Drop(
        &self,
        pdataobj: Option<&IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let can_accept = self.accept_drop.replace(false);
        let paths = if can_accept {
            pdataobj.map(extract_hdrop_paths).unwrap_or_default()
        } else {
            Vec::new()
        };
        if !paths.is_empty() {
            let (mx, my) = self.screen_to_logical(pt);
            let deferred = OVERLAY_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        return host.handle_ole_drop(mx, my, &paths);
                    }
                }
                None
            });
            run_pending_context_menu(deferred);
        } else {
            OVERLAY_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.handle_ole_drag_leave();
                    }
                }
            });
        }
        unsafe {
            if !pdweffect.is_null() {
                *pdweffect = if paths.is_empty() {
                    DROPEFFECT_NONE
                } else {
                    DROPEFFECT_COPY
                };
            }
        }
        Ok(())
    }
}

fn extract_hdrop_paths(data_obj: &IDataObject) -> Vec<String> {
    let mut paths = Vec::new();
    let fmt = hdrop_formatetc();
    unsafe {
        let Ok(mut medium): windows::core::Result<STGMEDIUM> = data_obj.GetData(&fmt) else {
            return paths;
        };
        if medium.tymed == TYMED_HGLOBAL.0 as u32 {
            let hdrop = HDROP(medium.u.hGlobal.0);
            if !hdrop.0.is_null() {
                let count = DragQueryFileW(hdrop, u32::MAX, None);
                for i in 0..count {
                    let len = DragQueryFileW(hdrop, i, None);
                    if len == 0 {
                        continue;
                    }
                    let mut buf = vec![0u16; len as usize + 1];
                    let copied = DragQueryFileW(hdrop, i, Some(&mut buf));
                    if copied > 0 {
                        paths.push(String::from_utf16_lossy(&buf[..copied as usize]));
                    }
                }
            }
        }
        ReleaseStgMedium(&mut medium);
    }
    paths
}

/// 提示操作系统回收本进程当前闲置的工作集页（轮盘或设置窗隐藏时调用，不影响热路径性能）。
pub fn trim_process_working_set() {
    unsafe {
        let _ = SetProcessWorkingSetSizeEx(
            GetCurrentProcess(),
            usize::MAX,
            usize::MAX,
            SETPROCESSWORKINGSETSIZEEX_FLAGS(0),
        );
    }
}

pub fn create_overlay_window(ctx: AppSharedContext) -> Result<HWND, String> {
    unsafe {
        let hinstance = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW 失败: {e}"))?;
        let class_name: PCWSTR = w!("OneRingOverlayWnd");
        let hicon = LoadIconW(hinstance, PCWSTR(1 as *const u16))
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .unwrap_or_default();
        let hcursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();

        let wc = WNDCLASSW {
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: hinstance.into(),
            hIcon: hicon,
            hCursor: hcursor,
            lpszClassName: class_name,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let ex_style = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let hwnd = CreateWindowExW(
            ex_style,
            class_name,
            w!("OneRing"),
            WS_POPUP,
            0,
            0,
            640,
            640,
            None,
            None,
            hinstance,
            None,
        )
        .map_err(|e| format!("创建轮盘分层窗口失败: {e}"))?;

        let cfg_snapshot = ctx.config.lock().clone();
        let effective = resolve_effective_slots(&cfg_snapshot);
        let mut state = WheelState::new(&cfg_snapshot);
        let is_dark = resolve_is_dark(&cfg_snapshot.appearance.theme);
        state.sync_from_config_with_slots(
            &cfg_snapshot,
            is_dark,
            Some((effective.slots, effective.read_only)),
        );
        let renderer = WheelRenderer::new()?;

        // 注册原生 OLE IDropTarget
        let target: IDropTarget = WheelDropTarget {
            hwnd,
            accept_drop: Cell::new(false),
        }
        .into();
        let drop_registered = RegisterDragDrop(hwnd, &target).is_ok();

        let host = OverlayHost {
            hwnd,
            state,
            renderer,
            ctx,
            timer_running: false,
            tracking_leave: false,
            last_tick: Instant::now(),
            ime_anchor_logical: (320.0, 320.0),
            drop_registered,
            stacky_stamp: effective.stacky_stamp,
            loaded_source: cfg_snapshot.slot_source,
            prewarmed_parent_ids: std::collections::HashSet::new(),
        };

        // 后台异步预热图标内存缓存
        prewarm_icons(host.state.all_icon_paths());

        OVERLAY_HOST.with(|cell| {
            *cell.borrow_mut() = Some(host);
        });

        Ok(hwnd)
    }
}

pub fn is_overlay_created() -> bool {
    OVERLAY_HOST.with(|cell| cell.try_borrow().is_ok_and(|g| g.is_some()))
}

pub fn destroy_overlay_window() {
    OVERLAY_HOST.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(mut host) = guard.take() {
                hide_preview();
                host.stop_timer();
                host.ctx.hook.set_overlay_visible(false);
                host.ctx.hook.set_overlay_bounds(None);
                host.ctx.hook.set_overlay_modal_open(false);
                unsafe {
                    if host.drop_registered {
                        let _ = RevokeDragDrop(host.hwnd);
                    }
                    let _ = DestroyWindow(host.hwnd);
                }
            }
        }
    });
}

pub fn show_overlay_at(cursor_x: i32, cursor_y: i32) {
    OVERLAY_HOST.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(host) = guard.as_mut() {
                host.show_at(cursor_x, cursor_y);
            }
        }
    });
}

/// 首次运行引导专用：呼出轮盘并显示一条轻量上手提示 Toast。
pub fn show_overlay_with_toast(cursor_x: i32, cursor_y: i32, message: String) {
    OVERLAY_HOST.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(host) = guard.as_mut() {
                host.show_at(cursor_x, cursor_y);
                host.state.push_toast(message);
                host.render_now();
            }
        }
    });
}

pub fn hide_overlay_animated() {
    let deferred = OVERLAY_HOST.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(host) = guard.as_mut() {
                return host.begin_close();
            }
        }
        None
    });
    run_pending_context_menu(deferred);
}

pub fn hide_overlay_immediately() {
    OVERLAY_HOST.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(host) = guard.as_mut() {
                host.hide_immediately();
            }
        }
    });
}

pub fn toggle_overlay_at(cursor_x: i32, cursor_y: i32) {
    let deferred = OVERLAY_HOST.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(host) = guard.as_mut() {
                if host.state.visible && !host.state.closing {
                    return host.begin_close();
                } else {
                    host.show_at(cursor_x, cursor_y);
                }
            }
        }
        None
    });
    run_pending_context_menu(deferred);
}

pub fn release_hold_and_close() {
    let deferred = OVERLAY_HOST.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(host) = guard.as_mut() {
                if host.state.visible && !host.state.closing {
                    let eff = host.state.on_hold_release();
                    let pending = host.apply_effects(eff);
                    host.ensure_timer();
                    host.render_now();
                    return pending;
                }
            }
        }
        None
    });
    run_pending_context_menu(deferred);
}

pub fn handle_wheel_from_hook(delta: i32) {
    let deferred = OVERLAY_HOST.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(host) = guard.as_mut() {
                let (changed, eff) = host.state.on_wheel(delta);
                let pending = host.apply_effects(eff);
                if changed {
                    host.ensure_timer();
                    host.render_now();
                }
                return pending;
            }
        }
        None
    });
    run_pending_context_menu(deferred);
}

pub fn handle_outside_click_from_hook(screen_x: i32, screen_y: i32) {
    let deferred = OVERLAY_HOST.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(host) = guard.as_mut() {
                let was_closing = host.state.closing;
                let (ox, oy) = host.state.window_origin_px;
                let s = host.state.scale_factor.max(0.5) as f32;
                let mx = (screen_x as f32 - ox as f32) / s;
                let my = (screen_y as f32 - oy as f32) / s;
                let eff = host.state.on_outside_click(mx, my);
                let started_closing = !was_closing && host.state.closing;
                let pending = host.apply_effects(eff);
                if started_closing {
                    host.ctx.hook.set_overlay_modal_open(false);
                    host.ensure_timer();
                    host.render_now();
                }
                return pending;
            }
        }
        None
    });
    run_pending_context_menu(deferred);
}

pub fn handle_escape_submodal() {
    let mut should_end_menu = false;
    let deferred = OVERLAY_HOST.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(host) = guard.as_mut() {
                if host.state.context_menu_open {
                    should_end_menu = true;
                    return None;
                }
                let effects = host.state.cancel_inline_edit();
                let pending = host.apply_effects(effects);
                host.render_now();
                return pending;
            }
        }
        None
    });
    if should_end_menu {
        unsafe {
            let _ = EndMenu();
        }
        return;
    }
    run_pending_context_menu(deferred);
}

pub fn sync_overlay_from_config() {
    OVERLAY_HOST.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(host) = guard.as_mut() {
                let cfg = host.ctx.config.lock().clone();
                let is_dark = resolve_is_dark(&cfg.appearance.theme);
                let effective = resolve_effective_slots(&cfg);
                host.stacky_stamp = effective.stacky_stamp;
                host.loaded_source = cfg.slot_source;
                host.prewarmed_parent_ids.clear();
                host.renderer.clear_icon_cache();
                if !cfg.appearance.glass_mode {
                    host.renderer.set_backdrop(None);
                }
                host.state.sync_from_config_with_slots(
                    &cfg,
                    is_dark,
                    Some((effective.slots, effective.read_only)),
                );
                if !cfg.recommendation.enabled {
                    host.state.recommendations.clear();
                    if host.state.expanded_parent_id.as_deref()
                        == Some(crate::engine::state::HUB_RECOMMEND_PARENT_ID)
                    {
                        host.state.outer_open_progress = 0.0;
                        host.state.hovered_hub = false;
                        let mut eff = Vec::new();
                        host.state.exit_drilldown(&mut eff);
                        let _ = host.apply_effects(eff);
                    }
                }
                prewarm_icons(host.state.all_icon_paths());
                if host.state.visible {
                    host.ensure_timer();
                    host.render_now();
                }
            }
        }
    });
}

pub fn is_overlay_visible() -> bool {
    OVERLAY_HOST.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().map(|h| h.state.visible && !h.state.closing))
            .unwrap_or(false)
    })
}

impl OverlayHost {
    fn show_at(&mut self, cursor_x: i32, cursor_y: i32) {
        hide_preview();

        // 若此前仍在显示或动画收起中，先隐藏避免把自身截进毛玻璃背景
        if self.state.visible {
            self.hide_immediately();
        }

        let cfg = self.ctx.config.lock().clone();
        let is_dark = resolve_is_dark(&cfg.appearance.theme);
        match cfg.slot_source {
            SlotSourceMode::Standalone => {
                self.stacky_stamp = None;
                self.loaded_source = SlotSourceMode::Standalone;
                self.state
                    .sync_from_config_with_slots(&cfg, is_dark, Some((cfg.slots.clone(), false)));
            }
            SlotSourceMode::Stacky => {
                let cur_stamp = read_stacky_file_stamp(&cfg.stacky);
                let need_reload = self.loaded_source != SlotSourceMode::Stacky
                    || cur_stamp != self.stacky_stamp;
                if need_reload {
                    let effective = resolve_effective_slots(&cfg);
                    self.stacky_stamp = effective.stacky_stamp;
                    self.loaded_source = SlotSourceMode::Stacky;
                    self.prewarmed_parent_ids.clear();
                    self.renderer.clear_icon_cache();
                    self.state.sync_from_config_with_slots(
                        &cfg,
                        is_dark,
                        Some((effective.slots, true)),
                    );
                    prewarm_icons(self.state.all_icon_paths());
                } else {
                    self.state.sync_from_config_with_slots(&cfg, is_dark, None);
                }
            }
        }

        let (work_area, scale) = get_monitor_info_at_point(cursor_x, cursor_y);
        let overlay_size_logical =
            compute_overlay_size_logical(cfg.appearance.inner_radius, cfg.appearance.outer_gap);
        let safe_margin = cfg.appearance.inner_radius as f64 + 48.0;
        let placement = compute_overlay_placement(
            cursor_x,
            cursor_y,
            work_area,
            scale,
            overlay_size_logical,
            safe_margin,
        );

        let logical_w = placement.window_width_px as f32 / placement.scale_factor as f32;
        let logical_h = placement.window_height_px as f32 / placement.scale_factor as f32;
        let metrics = WheelMetrics::new(
            placement.wheel_center_x as f32,
            placement.wheel_center_y as f32,
            logical_w,
            logical_h,
            cfg.appearance.inner_radius,
            cfg.appearance.outer_gap,
            cfg.appearance.slots_per_page,
        );

        // 仅在液态玻璃模式下抓取呼出瞬间桌面像素并执行清澈细腻散焦；纸面模式零抓屏开销
        let captured = if cfg.appearance.glass_mode {
            let (blur_radius, blur_passes) = crystal_glass_blur_params(placement.scale_factor);
            capture_desktop_blurred(
                placement.window_x,
                placement.window_y,
                placement.window_width_px,
                placement.window_height_px,
                blur_radius,
                blur_passes,
            )
        } else {
            None
        };

        let wins = enumerate_user_windows();
        let recommendations = crate::recommendations::load_recommendations(
            &self.ctx.config_path,
            &cfg,
            &self.state.slots,
            &wins,
            8,
        );
        let mut all_for_map = self.state.slots.clone();
        all_for_map.extend(recommendations.iter().cloned());
        let window_map = map_windows_to_slots(&all_for_map, &wins);
        self.state.recommendations = recommendations;

        self.state.open_at(
            metrics,
            (placement.window_x, placement.window_y),
            placement.scale_factor,
            is_dark,
            window_map,
        );

        if self
            .renderer
            .ensure_surface(
                placement.window_width_px,
                placement.window_height_px,
                placement.scale_factor,
            )
            .is_err()
        {
            self.state.force_hidden();
            return;
        }
        self.renderer.set_backdrop(captured.as_ref());

        // 直接提交完整首帧后再显示，达成零首帧残影（UpdateLayeredWindow 已确定位置与尺寸）
        let _ = self.renderer.render_and_present(self.hwnd, &self.state);
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            // 显式立即刷新光标为标准箭头，防止呼出瞬间沿用系统启动或下层窗口等待光圈
            apply_overlay_cursor(self.current_cursor_kind());
        }

        let bounds = ScreenRect {
            left: placement.window_x,
            top: placement.window_y,
            right: placement.window_x + placement.window_width_px,
            bottom: placement.window_y + placement.window_height_px,
        };
        self.ctx.hook.set_overlay_visible(true);
        self.ctx.hook.set_overlay_bounds(Some(bounds));
        self.ensure_timer();
    }

    fn begin_close(&mut self) -> Option<PendingSlotMenu> {
        let effects = self.state.begin_close();
        let pending = self.apply_effects(effects);
        self.ctx.hook.set_overlay_modal_open(false);
        self.ensure_timer();
        pending
    }

    fn hide_immediately(&mut self) {
        hide_preview();
        self.stop_timer();
        self.tracking_leave = false;
        self.set_no_activate(true);
        self.state.force_hidden();
        self.renderer.set_backdrop(None);
        self.renderer.release_surface();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.ctx.hook.set_overlay_visible(false);
        self.ctx.hook.set_overlay_bounds(None);
        self.ctx.hook.set_overlay_modal_open(false);
        trim_process_working_set();
    }

    fn ensure_timer(&mut self) {
        if !self.state.visible {
            return;
        }
        if !self.timer_running {
            self.last_tick = Instant::now();
            unsafe {
                let _ = SetTimer(self.hwnd, TIMER_ANIM_ID, TIMER_ANIM_INTERVAL_MS, None);
            }
            self.timer_running = true;
        }
    }

    fn stop_timer(&mut self) {
        if self.timer_running {
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_ANIM_ID);
            }
            self.timer_running = false;
        }
    }

    fn render_now(&mut self) {
        if self.state.visible {
            if self.state.slots_read_only {
                if let Some(pid) = self.state.expanded_parent_id.clone() {
                    if self.prewarmed_parent_ids.insert(pid.clone()) {
                        let paths = self.state.children_icon_paths(&pid);
                        if !paths.is_empty() {
                            prewarm_icons(paths);
                        }
                    }
                }
            }
            let _ = self.renderer.render_and_present(self.hwnd, &self.state);
        }
    }

    fn current_cursor_kind(&self) -> OverlayCursorKind {
        let is_editing = self.state.edit.is_some();
        let is_dragging = self.state.drag.as_ref().is_some_and(|d| d.active);
        let hovered_interactive = self.state.hovered_inner_idx.is_some()
            || self.state.hovered_outer_idx.is_some()
            || (self.state.hovered_hub && !self.state.recommendations.is_empty())
            || self.state.hovered_drilldown_back
            || self.state.hovered_drilldown_anchor
            || self.state.undo.as_ref().is_some_and(|u| u.hovered);
        select_overlay_cursor_kind(is_editing, is_dragging, hovered_interactive)
    }

    fn set_no_activate(&self, no_activate: bool) {
        unsafe {
            let cur = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let target = if no_activate {
                cur | (WS_EX_NOACTIVATE.0 as isize)
            } else {
                cur & !(WS_EX_NOACTIVATE.0 as isize)
            };
            if target != cur {
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, target);
                let _ = SetWindowPos(
                    self.hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE,
                );
            }
        }
    }

    fn position_ime_window(&self) {
        let s = self.state.scale_factor;
        let x = (self.ime_anchor_logical.0 as f64 * s).round() as i32;
        let y = (self.ime_anchor_logical.1 as f64 * s).round() as i32;
        unsafe {
            let himc = ImmGetContext(self.hwnd);
            if !himc.0.is_null() {
                let form = COMPOSITIONFORM {
                    dwStyle: CFS_POINT,
                    ptCurrentPos: POINT { x, y },
                    ..Default::default()
                };
                let _ = ImmSetCompositionWindow(himc, &form);
                let cand = CANDIDATEFORM {
                    dwIndex: 0,
                    dwStyle: CFS_CANDIDATEPOS,
                    ptCurrentPos: POINT { x, y },
                    ..Default::default()
                };
                let _ = ImmSetCandidateWindow(himc, &cand);
                let _ = ImmReleaseContext(self.hwnd, himc);
            }
        }
    }

    fn read_ime_string(&self, kind: windows::Win32::UI::Input::Ime::IME_COMPOSITION_STRING) -> String {
        unsafe {
            let himc = ImmGetContext(self.hwnd);
            if himc.0.is_null() {
                return String::new();
            }
            let bytes = ImmGetCompositionStringW(himc, kind, None, 0);
            let res = if bytes > 0 {
                let mut buf = vec![0u16; (bytes as usize + 1) / 2];
                let got = ImmGetCompositionStringW(
                    himc,
                    kind,
                    Some(buf.as_mut_ptr() as *mut c_void),
                    bytes as u32,
                );
                if got > 0 {
                    let chars = (got as usize) / 2;
                    String::from_utf16_lossy(&buf[..chars])
                } else {
                    String::new()
                }
            } else {
                String::new()
            };
            let _ = ImmReleaseContext(self.hwnd, himc);
            res
        }
    }

    fn on_timer(&mut self) -> Option<PendingSlotMenu> {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f32().clamp(0.001, 0.05);
        self.last_tick = now;

        let (dirty, effects) = self.state.tick(dt);
        let pending = self.apply_effects(effects);
        if self.state.visible {
            self.render_now();
        }
        // 所有动画收敛后立即停帧，静止 0% CPU
        if !dirty {
            self.stop_timer();
        }
        pending
    }

    fn handle_ole_drag_over(&mut self, mx: f32, my: f32) {
        if !self.state.visible || self.state.closing {
            return;
        }
        self.state.on_ole_drag_over(mx, my);
        self.ensure_timer();
        self.render_now();
    }

    fn handle_ole_drag_leave(&mut self) {
        self.state.on_ole_drag_leave();
        self.ensure_timer();
        self.render_now();
    }

    fn handle_ole_drop(&mut self, mx: f32, my: f32, paths: &[String]) -> Option<PendingSlotMenu> {
        let effects = self.state.on_ole_drop(mx, my, paths);
        let pending = self.apply_effects(effects);
        self.ensure_timer();
        self.render_now();
        pending
    }

    fn record_launch_target_usage(&self, target: &str) {
        let enabled = self.ctx.config.lock().recommendation.enabled;
        if !enabled {
            return;
        }
        let stats_path =
            crate::recommendations::resolve_local_usage_stats_path(&self.ctx.config_path);
        crate::recommendations::record_app_usage(&stats_path, target);
    }

    fn find_launch_target_for_hwnd(&self, hwnd_val: isize) -> Option<String> {
        let slot_matches = |slot_id: &str| {
            self.state
                .window_map
                .get(slot_id)
                .is_some_and(|wins| wins.iter().any(|w| w.hwnd == hwnd_val))
        };
        // 按槽位稳定顺序查找，避免直接遍历 HashMap 导致多槽位共享进程时记录目标随机漂移
        for slot in self.state.slots.iter().filter(|s| s.enabled) {
            if let crate::config::SlotAction::LaunchApp { target, .. } = &slot.action {
                if slot_matches(&slot.id) {
                    return Some(target.clone());
                }
            }
            for child in slot.children.iter().filter(|c| c.enabled) {
                if let crate::config::SlotAction::LaunchApp { target, .. } = &child.action {
                    if slot_matches(&child.id) {
                        return Some(target.clone());
                    }
                }
            }
        }
        for rec in &self.state.recommendations {
            if let crate::config::SlotAction::LaunchApp { target, .. } = &rec.action {
                if slot_matches(&rec.id) {
                    return Some(target.clone());
                }
            }
        }
        None
    }

    /// 在持有 `OVERLAY_HOST` 借用期间仅准备菜单元数据，不进入模态 `TrackPopupMenuEx`，
    /// 彻底避免右键菜单打开时按 Esc / 滚轮 / 热键重入触发 `RefCell` `BorrowMutError`。
    fn prepare_slot_context_menu(
        &mut self,
        slot_id: &str,
        parent_id: Option<&str>,
        screen_pos: (i32, i32),
    ) -> Option<PendingSlotMenu> {
        let is_recommendation = parent_id == Some(crate::engine::state::HUB_RECOMMEND_PARENT_ID);
        let slot_opt = if is_recommendation {
            self.state
                .recommendations
                .iter()
                .find(|r| r.id == slot_id)
                .cloned()
        } else {
            find_slot(&self.state.slots, slot_id).cloned()
        };
        let Some(slot) = slot_opt else {
            self.state.context_menu_open = false;
            return None;
        };
        self.ctx.hook.set_overlay_modal_open(true);
        Some(PendingSlotMenu {
            hwnd: self.hwnd,
            slot_id: slot_id.to_string(),
            parent_id: parent_id.map(str::to_string),
            slot,
            screen_pos,
            read_only: self.state.slots_read_only,
            is_recommendation,
        })
    }

    fn finish_slot_context_menu(
        &mut self,
        menu: &PendingSlotMenu,
        cmd: usize,
    ) -> Option<PendingSlotMenu> {
        self.state.context_menu_open = false;
        self.ctx.hook.set_overlay_modal_open(self.state.edit.is_some());

        let pending = match cmd {
            CMD_LAUNCH => {
                let mut effects = vec![StateEffect::LaunchAction(menu.slot.action.clone())];
                effects.extend(self.state.begin_close());
                self.apply_effects(effects)
            }
            CMD_RENAME => {
                if !menu.is_recommendation && menu.parent_id.is_some() {
                    let eff = self.state.begin_inline_edit(&menu.slot_id);
                    self.apply_effects(eff)
                } else {
                    None
                }
            }
            CMD_UNGROUP => {
                if !menu.is_recommendation {
                    if let Some(pid) = menu.parent_id.as_deref() {
                        let eff = self.state.ungroup_slot_action(pid, &menu.slot_id);
                        self.apply_effects(eff)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            CMD_OPEN_FOLDER => {
                let raw_target = match &menu.slot.action {
                    crate::config::SlotAction::LaunchApp { target, .. } => Some(target.as_str()),
                    crate::config::SlotAction::OpenPath { path } => Some(path.as_str()),
                    _ => None,
                };
                if let Some(t) = raw_target {
                    let expanded = crate::launcher::expand_env_vars(t.trim().trim_matches('"'));
                    let parent_dir = std::path::Path::new(&expanded)
                        .parent()
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or(expanded);
                    let _ = crate::launcher::shell_open(&parent_dir, None, None);
                }
                let eff = self.state.begin_close();
                self.apply_effects(eff)
            }
            CMD_REMOVE => {
                if !menu.is_recommendation {
                    let eff = self.state.remove_slot_with_undo(&menu.slot_id);
                    self.apply_effects(eff)
                } else {
                    None
                }
            }
            CMD_DISMISS_RECOMMENDATION => {
                if let crate::config::SlotAction::LaunchApp { target, .. } = &menu.slot.action {
                    let stats_path = crate::recommendations::resolve_local_usage_stats_path(
                        &self.ctx.config_path,
                    );
                    if let Err(e) =
                        crate::recommendations::dismiss_recommendation(&stats_path, target)
                    {
                        self.state.push_toast(format!("保存屏蔽状态失败: {e}"));
                    } else {
                        let target_key = crate::launcher::normalize_path_key(
                            &crate::launcher::expand_env_vars(target),
                        );
                        self.state.recommendations.retain(|r| match &r.action {
                            crate::config::SlotAction::LaunchApp { target: t, .. } => {
                                crate::launcher::normalize_path_key(
                                    &crate::launcher::expand_env_vars(t),
                                ) != target_key
                            }
                            _ => true,
                        });
                        // 无条件重置悬停索引，避免删除推荐项后残留越界或错位悬停态
                        self.state.hovered_outer_idx = None;
                        let mut collapse_effects = Vec::new();
                        if self.state.recommendations.is_empty()
                            && self.state.expanded_parent_id.as_deref()
                                == Some(crate::engine::state::HUB_RECOMMEND_PARENT_ID)
                        {
                            self.state.outer_open_progress = 0.0;
                            self.state.hovered_hub = false;
                            self.state.exit_drilldown(&mut collapse_effects);
                        } else {
                            self.state.rebuild_outer_layout();
                        }
                        let _ = self.apply_effects(collapse_effects);
                        self.state
                            .push_toast(format!("已不再推荐「{}」", menu.slot.label));
                    }
                }
                None
            }
            _ => None,
        };
        self.ensure_timer();
        self.render_now();
        pending
    }

    fn apply_effects(&mut self, effects: Vec<StateEffect>) -> Option<PendingSlotMenu> {
        let mut pending_menu: Option<PendingSlotMenu> = None;
        for eff in effects {
            match eff {
                StateEffect::SaveConfig => {
                    let mut cfg = self.ctx.config.lock();
                    self.state.apply_to_config(&mut cfg);
                    let snapshot = cfg.clone();
                    drop(cfg);
                    if let Err(e) = save_config_atomic(&self.ctx.config_path, &snapshot) {
                        self.state.push_toast(format!("保存失败: {e}"));
                    }
                }
                StateEffect::PrewarmIcons(paths) => {
                    prewarm_icons(paths);
                }
                StateEffect::LaunchAction(action) => {
                    // 若目标应用当前无可见窗口（可能收在系统托盘里），按四级静默唤醒链执行（零弹窗、不假死、不多开）：
                    // 1. 方案 A：官方后台托盘唤醒热键（如 QQ 默认 Ctrl+Alt+Z，支持每槽位自定义 wakeHotkey）；
                    // 2. 外露系统托盘区静默 UIA 触发（绝不弹 `^` 折叠区）；
                    // 3. 方案 B：精准唤醒进托盘前记住的真实可见主窗 HWND（绝不盲猜空壳窗）；
                    // 4. 传统非 Chromium 隐藏主窗兜底；
                    // 5. 以上均未命中（进程未启动或单实例应用自带唤醒）则常规启动。
                    if let crate::config::SlotAction::LaunchApp {
                        target,
                        match_exe,
                        wake_hotkey,
                        ..
                    } = &action
                    {
                        let slot_label = self
                            .state
                            .slots
                            .iter()
                            .flat_map(|s| std::iter::once(s).chain(s.children.iter()))
                            .find(|s| match &s.action {
                                crate::config::SlotAction::LaunchApp { target: t, .. } => {
                                    t == target
                                }
                                _ => false,
                            })
                            .map(|s| s.label.clone())
                            .unwrap_or_default();

                        let has_visible_win = self.state.window_map.values().flatten().any(|w| {
                            let resolved =
                                crate::launcher::resolve_match_target(target, match_exe.as_deref());
                            let p_norm = crate::launcher::normalize_path_key(&resolved);
                            let p_name = crate::launcher::extract_file_name_lower(&resolved);
                            let w_norm = crate::launcher::normalize_path_key(&w.exe_path);
                            crate::win32::windows::window_matches_target(
                                &p_norm,
                                p_name.as_deref(),
                                &w_norm,
                                &w.exe_name,
                                &w.title,
                            )
                        });

                        if !has_visible_win {
                            // 方案 A：后台热键唤醒前先立刻收起轮盘，避免透明窗干扰焦点与热键送达
                            if let Some(hk) = resolve_effective_wake_hotkey(
                                target,
                                match_exe.as_deref(),
                                wake_hotkey.as_ref(),
                            ) {
                                if has_any_process_window_for_target(target, match_exe.as_deref()) {
                                    self.hide_immediately();
                                    if send_wake_hotkey(&hk) {
                                        self.record_launch_target_usage(target);
                                        continue;
                                    }
                                }
                            }

                            if try_invoke_tray_icon(
                                &slot_label,
                                target,
                                match_exe.as_deref(),
                            ) {
                                self.record_launch_target_usage(target);
                                continue;
                            }

                            if let Some(remembered_hwnd) =
                                find_remembered_tray_window(target, match_exe.as_deref())
                            {
                                if activate_window(remembered_hwnd).is_ok() {
                                    self.record_launch_target_usage(target);
                                    continue;
                                }
                            }

                            if let Some(hidden_hwnd) =
                                find_hidden_tray_window(target, match_exe.as_deref())
                            {
                                if activate_window(hidden_hwnd).is_ok() {
                                    self.record_launch_target_usage(target);
                                    continue;
                                }
                            }
                        }
                    }

                    if matches!(
                        &action,
                        crate::config::SlotAction::ModuleAction {
                            module_id,
                            action: act,
                            ..
                        } if module_id.eq_ignore_ascii_case("filebutler")
                            && act.eq_ignore_ascii_case("search")
                    ) {
                        self.hide_immediately();
                        (self.ctx.on_open_search)(None);
                        continue;
                    }

                    let mut open_settings = false;
                    let mut open_search = false;
                    let res = dispatch_action(&action, |module_id, act| {
                        if module_id == "onering" && act == "open-settings" {
                            open_settings = true;
                            crate::modules::ActionResult::ok("open_settings", "正在打开设置")
                        } else if module_id.eq_ignore_ascii_case("filebutler")
                            && act.eq_ignore_ascii_case("search")
                        {
                            open_search = true;
                            crate::modules::ActionResult::ok("open_search", "正在打开文件检索")
                        } else {
                            crate::modules::ActionResult::err("unsupported", "未实现的内置动作")
                        }
                    });
                    if open_settings {
                        self.hide_immediately();
                        (self.ctx.on_open_settings)();
                    } else if open_search {
                        self.hide_immediately();
                        (self.ctx.on_open_search)(None);
                    } else if !res.ok {
                        self.state.push_toast(res.message);
                    } else if let crate::config::SlotAction::LaunchApp { target, .. } = &action {
                        self.record_launch_target_usage(target);
                    }
                }
                StateEffect::ActivateWindow(hwnd_val) => {
                    if activate_window(hwnd_val).is_ok() {
                        if let Some(target) = self.find_launch_target_for_hwnd(hwnd_val) {
                            self.record_launch_target_usage(&target);
                        }
                    }
                }
                StateEffect::ShowPreview {
                    target_hwnd,
                    capsule_rect,
                } => {
                    let cfg = self.ctx.config.lock();
                    let req = PreviewShowRequest {
                        target_hwnd,
                        anchor_rect: capsule_rect,
                        max_width_logical: cfg.appearance.preview_width,
                        max_height_logical: cfg.appearance.preview_height,
                        is_dark: self.state.is_dark,
                    };
                    drop(cfg);
                    let _ = show_preview(req);
                }
                StateEffect::HidePreview => {
                    hide_preview();
                }
                StateEffect::HideOverlay => {
                    self.hide_immediately();
                }
                StateEffect::BeginImeEdit { anchor_logical, .. } => {
                    self.ime_anchor_logical = anchor_logical;
                    self.ctx.hook.set_overlay_modal_open(true);
                    self.set_no_activate(false);
                    unsafe {
                        let _ = SetForegroundWindow(self.hwnd);
                        let _ = SetFocus(self.hwnd);
                        apply_overlay_cursor(self.current_cursor_kind());
                    }
                    self.position_ime_window();
                    self.ensure_timer();
                }
                StateEffect::UpdateImeAnchor { anchor_logical } => {
                    self.ime_anchor_logical = anchor_logical;
                    self.position_ime_window();
                }
                StateEffect::EndImeEdit => {
                    self.set_no_activate(true);
                    self.ctx.hook.set_overlay_modal_open(false);
                    unsafe {
                        apply_overlay_cursor(self.current_cursor_kind());
                    }
                }
                StateEffect::OpenContextMenu {
                    slot_id,
                    parent_id,
                    screen_pos,
                } => {
                    if let Some(menu) =
                        self.prepare_slot_context_menu(&slot_id, parent_id.as_deref(), screen_pos)
                    {
                        pending_menu = Some(menu);
                    }
                }
                StateEffect::OpenSettings => {
                    self.hide_immediately();
                    crate::settings::open_settings_window();
                }
            }
        }
        pending_menu
    }
}

struct PendingSlotMenu {
    hwnd: HWND,
    slot_id: String,
    parent_id: Option<String>,
    slot: crate::config::RingSlot,
    screen_pos: (i32, i32),
    read_only: bool,
    is_recommendation: bool,
}

fn popup_slot_context_menu(req: &PendingSlotMenu) -> usize {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return 0;
        };
        let _ = AppendMenuW(menu, MF_STRING, CMD_LAUNCH, w!("启动 / 打开"));
        if req.is_recommendation {
            if matches!(
                req.slot.action,
                crate::config::SlotAction::LaunchApp { .. }
                    | crate::config::SlotAction::OpenPath { .. }
            ) {
                let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_FOLDER, w!("打开所在位置"));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_DISMISS_RECOMMENDATION,
                w!("不再推荐此应用"),
            );
        } else {
            if !req.read_only && req.parent_id.is_some() {
                let _ = AppendMenuW(menu, MF_STRING, CMD_RENAME, w!("原地重命名"));
                let _ = AppendMenuW(menu, MF_STRING, CMD_UNGROUP, w!("移出至内环"));
            }
            if matches!(
                req.slot.action,
                crate::config::SlotAction::LaunchApp { .. }
                    | crate::config::SlotAction::OpenPath { .. }
            ) {
                let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_FOLDER, w!("打开所在位置"));
            }
            if !req.read_only {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                let _ = AppendMenuW(menu, MF_STRING, CMD_REMOVE, w!("移除槽位（可撤销）"));
            }
        }

        let _ = SetForegroundWindow(req.hwnd);
        let selected = TrackPopupMenuEx(
            menu,
            (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
            req.screen_pos.0,
            req.screen_pos.1,
            req.hwnd,
            None,
        );
        let _ = PostMessageW(req.hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        selected.0 as usize
    }
}

/// 必须在完全释放 `OVERLAY_HOST` `RefCell` 借用后调用，保证模态菜单循环期间
/// `Esc`（`handle_escape_submodal`）、滚轮、热键及定时器重入零 panic。
fn run_pending_context_menu(mut pending: Option<PendingSlotMenu>) {
    while let Some(menu) = pending.take() {
        let cmd = popup_slot_context_menu(&menu);
        pending = OVERLAY_HOST.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(host) = guard.as_mut() {
                    return host.finish_slot_context_menu(&menu, cmd);
                }
            }
            None
        });
    }
}

fn lparam_to_logical(lparam: LPARAM, scale: f64) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    let s = scale.max(0.5) as f32;
    (x / s, y / s)
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_SETCURSOR => {
            if ((lparam.0 & 0xFFFF) as u16 as u32) == HTCLIENT {
                let kind = OVERLAY_HOST.with(|cell| {
                    cell.try_borrow()
                        .ok()
                        .and_then(|g| g.as_ref().map(|host| host.current_cursor_kind()))
                        .unwrap_or(OverlayCursorKind::Arrow)
                });
                apply_overlay_cursor(kind);
                LRESULT(1)
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_TIMER => {
            if wparam.0 == TIMER_ANIM_ID {
                let deferred = OVERLAY_HOST.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(host) = guard.as_mut() {
                            return host.on_timer();
                        }
                    }
                    None
                });
                run_pending_context_menu(deferred);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let deferred = OVERLAY_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        if !host.tracking_leave {
                            let mut tme = TRACKMOUSEEVENT {
                                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                                dwFlags: TME_LEAVE,
                                hwndTrack: hwnd,
                                dwHoverTime: 0,
                            };
                            if TrackMouseEvent(&mut tme).is_ok() {
                                host.tracking_leave = true;
                            }
                        }
                        let prev_cursor = host.current_cursor_kind();
                        let (mx, my) = lparam_to_logical(lparam, host.state.scale_factor);
                        let eff = host.state.on_pointer_move(mx, my);
                        let pending = host.apply_effects(eff);
                        let next_cursor = host.current_cursor_kind();
                        if next_cursor != prev_cursor {
                            apply_overlay_cursor(next_cursor);
                        }
                        host.ensure_timer();
                        return pending;
                    }
                }
                None
            });
            run_pending_context_menu(deferred);
            LRESULT(0)
        }
        WM_MOUSELEAVE_MSG => {
            let deferred = OVERLAY_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.tracking_leave = false;
                        let eff = host.state.on_pointer_leave();
                        let pending = host.apply_effects(eff);
                        host.ensure_timer();
                        return pending;
                    }
                }
                None
            });
            run_pending_context_menu(deferred);
            LRESULT(0)
        }
        WM_CANCELMODE | WM_CAPTURECHANGED => {
            OVERLAY_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        if host.state.drag.is_some() {
                            host.state.cancel_drag();
                            host.ensure_timer();
                            host.render_now();
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let act_state = (wparam.0 & 0xFFFF) as u32;
            if act_state == WA_INACTIVE {
                let deferred = OVERLAY_HOST.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(host) = guard.as_mut() {
                            if !host.state.context_menu_open && host.state.edit.is_some() {
                                let eff = host.state.commit_inline_edit();
                                let pending = host.apply_effects(eff);
                                host.ensure_timer();
                                host.render_now();
                                return pending;
                            }
                        }
                    }
                    None
                });
                run_pending_context_menu(deferred);
            }
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            let deferred = OVERLAY_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        if !host.state.context_menu_open && host.state.edit.is_some() {
                            let eff = host.state.commit_inline_edit();
                            let pending = host.apply_effects(eff);
                            host.ensure_timer();
                            host.render_now();
                            return pending;
                        }
                    }
                }
                None
            });
            run_pending_context_menu(deferred);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (need_capture, deferred) = OVERLAY_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        let (mx, my) = lparam_to_logical(lparam, host.state.scale_factor);
                        let eff = host.state.on_left_down(mx, my);
                        let pending = host.apply_effects(eff);
                        let drag_pending = host.state.drag.is_some();
                        host.ensure_timer();
                        host.render_now();
                        return (drag_pending, pending);
                    }
                }
                (false, None)
            });
            if need_capture {
                SetCapture(hwnd);
            }
            run_pending_context_menu(deferred);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            // 必须先处理 on_left_up 消费 self.drag，再释放鼠标捕获：
            // ReleaseCapture() 会同步派发 WM_CAPTURECHANGED 触发 cancel_drag()，
            // 若提前释放会导致点击启动、双击改名与拖拽全部静默失效。
            let deferred = OVERLAY_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        let (mx, my) = lparam_to_logical(lparam, host.state.scale_factor);
                        let eff = host.state.on_left_up(mx, my);
                        let pending = host.apply_effects(eff);
                        host.ensure_timer();
                        host.render_now();
                        return pending;
                    }
                }
                None
            });
            if GetCapture() == hwnd {
                let _ = ReleaseCapture();
            }
            run_pending_context_menu(deferred);
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let deferred = OVERLAY_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        let (mx, my) = lparam_to_logical(lparam, host.state.scale_factor);
                        let cx = (lparam.0 & 0xFFFF) as i16 as i32;
                        let cy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                        let sx = host.state.window_origin_px.0 + cx;
                        let sy = host.state.window_origin_px.1 + cy;
                        let eff = host.state.on_right_down(mx, my, (sx, sy));
                        return host.apply_effects(eff);
                    }
                }
                None
            });
            run_pending_context_menu(deferred);
            LRESULT(0)
        }
        WM_IME_STARTCOMPOSITION => {
            OVERLAY_HOST.with(|cell| {
                if let Ok(guard) = cell.try_borrow() {
                    if let Some(host) = guard.as_ref() {
                        host.position_ime_window();
                    }
                }
            });
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_IME_COMPOSITION => {
            let flags = lparam.0 as u32;
            let mut handled_result = false;
            let deferred = OVERLAY_HOST.with(|cell| {
                let mut pending = None;
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        if host.state.edit.is_some() {
                            if (flags & GCS_RESULTSTR.0) != 0 {
                                let committed = host.read_ime_string(GCS_RESULTSTR);
                                if !committed.is_empty() {
                                    host.state.edit_insert_text(&committed);
                                }
                                if let Some(eff) = host.state.edit_set_ime_comp(String::new()) {
                                    pending = host.apply_effects(vec![eff]).or(pending);
                                }
                                handled_result = true;
                            }
                            if (flags & GCS_COMPSTR.0) != 0 {
                                let comp = host.read_ime_string(GCS_COMPSTR);
                                if let Some(eff) = host.state.edit_set_ime_comp(comp) {
                                    pending = host.apply_effects(vec![eff]).or(pending);
                                }
                            }
                            host.ensure_timer();
                            host.render_now();
                        }
                    }
                }
                pending
            });
            run_pending_context_menu(deferred);
            // 屏蔽已手动消费的 GCS_RESULTSTR，防止 DefWindowProcW 再次派发 WM_CHAR 导致中文输入双倍重复
            let forward_flags = if handled_result {
                flags & !GCS_RESULTSTR.0
            } else {
                flags
            };
            if handled_result && forward_flags == 0 {
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wparam, LPARAM(forward_flags as isize))
            }
        }
        WM_CHAR => {
            let ch_code = wparam.0 as u16;
            OVERLAY_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        if host.state.edit.is_some() && ch_code >= 0x20 && ch_code != 0x7F {
                            if let Some(ch) = char::from_u32(ch_code as u32) {
                                let mut buf = [0u8; 4];
                                host.state.edit_insert_text(ch.encode_utf8(&mut buf));
                                host.ensure_timer();
                                host.render_now();
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let deferred = OVERLAY_HOST.with(|cell| {
                let mut pending = None;
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        if host.state.edit.is_some() {
                            let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                            match vk {
                                x if x == VK_RETURN.0 => {
                                    let eff = host.state.commit_inline_edit();
                                    pending = host.apply_effects(eff);
                                }
                                x if x == VK_ESCAPE.0 => {
                                    let eff = host.state.cancel_inline_edit();
                                    pending = host.apply_effects(eff);
                                }
                                x if x == VK_BACK.0 => host.state.edit_backspace(),
                                x if x == VK_DELETE.0 => host.state.edit_delete(),
                                x if x == VK_LEFT.0 => host.state.edit_move_cursor(-1),
                                x if x == VK_RIGHT.0 => host.state.edit_move_cursor(1),
                                x if x == VK_HOME.0 => host.state.edit_set_cursor_edge(false),
                                x if x == VK_END.0 => host.state.edit_set_cursor_edge(true),
                                0x41 if ctrl => host.state.edit_select_all(),
                                _ => {}
                            }
                            host.ensure_timer();
                            host.render_now();
                        }
                    }
                }
                pending
            });
            run_pending_context_menu(deferred);
            LRESULT(0)
        }
        WM_DESTROY => {
            OVERLAY_HOST.with(|cell| {
                if let Ok(guard) = cell.try_borrow() {
                    if let Some(host) = guard.as_ref() {
                        host.ctx.hook.set_overlay_visible(false);
                        host.ctx.hook.set_overlay_bounds(None);
                        host.ctx.hook.set_overlay_modal_open(false);
                    }
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_cursor_selection_always_returns_explicit_cursor() {
        assert_eq!(
            select_overlay_cursor_kind(false, false, false),
            OverlayCursorKind::Arrow
        );
        assert_eq!(
            select_overlay_cursor_kind(false, false, true),
            OverlayCursorKind::Hand
        );
        assert_eq!(
            select_overlay_cursor_kind(true, false, false),
            OverlayCursorKind::IBeam
        );
        assert_eq!(
            select_overlay_cursor_kind(true, false, true),
            OverlayCursorKind::IBeam
        );
        assert_eq!(
            select_overlay_cursor_kind(false, true, true),
            OverlayCursorKind::Arrow
        );
    }

    #[test]
    fn crystal_glass_blur_params_scale_with_dpi_and_stay_crisp() {
        assert_eq!(crystal_glass_blur_params(1.0), (7, 2));
        assert_eq!(crystal_glass_blur_params(1.25), (9, 2));
        assert_eq!(crystal_glass_blur_params(1.5), (11, 2));
        assert_eq!(crystal_glass_blur_params(2.0), (12, 2));
        assert_eq!(crystal_glass_blur_params(0.5), (5, 2));
        assert_eq!(crystal_glass_blur_params(f64::NAN), (7, 2));
    }

    #[test]
    fn overlay_reentrant_entrypoints_never_panic_when_host_is_borrowed() {
        OVERLAY_HOST.with(|cell| {
            let _held = cell.borrow_mut();
            // 模拟模态菜单或消息回调期间发生重入：所有公开入口必须安全降级而不触发 BorrowMutError
            assert!(!is_overlay_created());
            assert!(!is_overlay_visible());
            handle_escape_submodal();
            handle_wheel_from_hook(120);
            toggle_overlay_at(100, 100);
            show_overlay_at(100, 100);
            hide_overlay_animated();
            hide_overlay_immediately();
            sync_overlay_from_config();
        });
    }
}
