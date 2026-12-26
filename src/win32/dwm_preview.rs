use crate::polar::{compute_preview_rect, ScreenRect};
use crate::win32::windows::get_monitor_info_at_point;
use parking_lot::Mutex;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::mpsc::{channel, Sender};
use std::sync::OnceLock;
use std::thread::{self, JoinHandle};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmSetWindowAttribute,
    DwmUnregisterThumbnail, DwmUpdateThumbnailProperties, DWMWINDOWATTRIBUTE,
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION,
    DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreatePen, CreateSolidBrush, DeleteObject, EndPaint, FillRect, Rectangle,
    SelectObject, PAINTSTRUCT, PS_SOLID,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    IsWindow, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW, SetCursor, SetWindowPos,
    ShowWindow, TranslateMessage, HTCLIENT, HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW, MSG,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WM_DESTROY, WM_ERASEBKGND, WM_NCHITTEST, WM_PAINT,
    WM_SETCURSOR, WM_USER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

const WM_ONERING_PREVIEW_CMD: u32 = WM_USER + 41;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWCP_ROUND: u32 = 2;
const PREVIEW_BORDER_LOGICAL: f64 = 6.0;
const PREVIEW_GAP_LOGICAL: f64 = 12.0;

#[derive(Debug, Clone)]
pub struct PreviewShowRequest {
    pub target_hwnd: isize,
    pub anchor_rect: ScreenRect,
    pub max_width_logical: u32,
    pub max_height_logical: u32,
    pub is_dark: bool,
}

#[derive(Debug, Clone)]
enum PreviewCommand {
    Show(PreviewShowRequest),
    Hide,
    Shutdown,
}

struct PreviewManagerInner {
    tx: Sender<PreviewCommand>,
    hwnd: isize,
    join_handle: Option<JoinHandle<()>>,
}

#[derive(Clone, Default)]
struct PreviewThreadState {
    thumb: isize,
    target_hwnd: isize,
    is_dark: bool,
    width: i32,
    height: i32,
}

static PREVIEW_THREAD_STATE: OnceLock<Mutex<PreviewThreadState>> = OnceLock::new();
static PREVIEW_MANAGER: OnceLock<Mutex<Option<PreviewManagerInner>>> = OnceLock::new();

fn thread_state() -> &'static Mutex<PreviewThreadState> {
    PREVIEW_THREAD_STATE.get_or_init(|| Mutex::new(PreviewThreadState::default()))
}

fn manager_slot() -> &'static Mutex<Option<PreviewManagerInner>> {
    PREVIEW_MANAGER.get_or_init(|| Mutex::new(None))
}

unsafe extern "system" fn preview_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_SETCURSOR => {
            if ((lparam.0 & 0xFFFF) as u16 as u32) == HTCLIENT {
                if let Ok(cur) = LoadCursorW(None, IDC_ARROW) {
                    SetCursor(cur);
                }
                LRESULT(1)
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if hdc.0 != std::ptr::null_mut() {
                let is_dark = thread_state().lock().is_dark;
                let (bg_color, border_color) = if is_dark {
                    // COLORREF is 0x00BBGGRR
                    (COLORREF(0x00211B16), COLORREF(0x0052483E))
                } else {
                    (COLORREF(0x00F6F8FA), COLORREF(0x00CFD6DE))
                };

                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                if rc.right <= 0 {
                    rc.right = 1;
                }
                if rc.bottom <= 0 {
                    rc.bottom = 1;
                }
                let brush = CreateSolidBrush(bg_color);
                FillRect(hdc, &rc, brush);
                let pen = CreatePen(PS_SOLID, 1, border_color);
                let old_pen = SelectObject(hdc, pen);
                let old_brush = SelectObject(hdc, brush);
                let _ = Rectangle(hdc, 0, 0, rc.right, rc.bottom);
                SelectObject(hdc, old_brush);
                SelectObject(hdc, old_pen);
                let _ = DeleteObject(pen);
                let _ = DeleteObject(brush);
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ONERING_PREVIEW_CMD => {
            // 事件驱动取队首命令由主消息循环之外的专用队列消费；此处仅触发重绘/关闭
            LRESULT(0)
        }
        WM_DESTROY => {
            unregister_current_thumbnail();
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn unregister_current_thumbnail() {
    let thumb = {
        let mut st = thread_state().lock();
        let t = st.thumb;
        st.thumb = 0;
        st.target_hwnd = 0;
        t
    };
    if thumb != 0 {
        unsafe {
            let _ = DwmUnregisterThumbnail(thumb);
        }
    }
}

fn handle_show(preview_hwnd: HWND, req: PreviewShowRequest) {
    if req.target_hwnd == 0 || req.target_hwnd == preview_hwnd.0 as isize {
        handle_hide(preview_hwnd);
        return;
    }

    let target = HWND(req.target_hwnd as *mut c_void);
    if unsafe { !IsWindow(target).as_bool() } {
        handle_hide(preview_hwnd);
        return;
    }

    let (current_target, current_thumb) = {
        let st = thread_state().lock();
        (st.target_hwnd, st.thumb)
    };

    let thumb = if current_target == req.target_hwnd && current_thumb != 0 {
        current_thumb
    } else {
        unregister_current_thumbnail();
        match unsafe { DwmRegisterThumbnail(preview_hwnd, target) } {
            Ok(t) if t != 0 => {
                let mut st = thread_state().lock();
                st.thumb = t;
                st.target_hwnd = req.target_hwnd;
                t
            }
            _ => {
                handle_hide(preview_hwnd);
                return;
            }
        }
    };

    let (src_w, src_h) = match unsafe { DwmQueryThumbnailSourceSize(thumb) } {
        Ok(sz) if sz.cx > 0 && sz.cy > 0 => (sz.cx as u32, sz.cy as u32),
        _ => {
            handle_hide(preview_hwnd);
            return;
        }
    };

    let anchor_cx = (req.anchor_rect.left + req.anchor_rect.right) / 2;
    let anchor_cy = (req.anchor_rect.top + req.anchor_rect.bottom) / 2;
    let (work_area, scale) = get_monitor_info_at_point(anchor_cx, anchor_cy);

    let max_w_px = (req.max_width_logical as f64 * scale).round() as i32;
    let max_h_px = (req.max_height_logical as f64 * scale).round() as i32;
    let border_px = (PREVIEW_BORDER_LOGICAL * scale).round().max(4.0) as i32;
    let gap_px = (PREVIEW_GAP_LOGICAL * scale).round().max(8.0) as i32;

    let rect = compute_preview_rect(
        req.anchor_rect,
        work_area,
        src_w,
        src_h,
        max_w_px,
        max_h_px,
        gap_px,
        border_px,
    );
    let w = (rect.right - rect.left).max(1);
    let h = (rect.bottom - rect.top).max(1);

    {
        let mut st = thread_state().lock();
        st.is_dark = req.is_dark;
        st.width = w;
        st.height = h;
    }

    let props = DWM_THUMBNAIL_PROPERTIES {
        dwFlags: DWM_TNP_RECTDESTINATION
            | DWM_TNP_VISIBLE
            | DWM_TNP_OPACITY
            | DWM_TNP_SOURCECLIENTAREAONLY,
        rcDestination: RECT {
            left: border_px,
            top: border_px,
            right: (w - border_px).max(border_px + 1),
            bottom: (h - border_px).max(border_px + 1),
        },
        opacity: 255,
        fVisible: true.into(),
        fSourceClientAreaOnly: false.into(),
        ..Default::default()
    };

    unsafe {
        if DwmUpdateThumbnailProperties(thumb, &props).is_err() {
            handle_hide(preview_hwnd);
            return;
        }
        let _ = SetWindowPos(
            preview_hwnd,
            HWND_TOPMOST,
            rect.left,
            rect.top,
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(preview_hwnd, None, true);
    }
}

fn handle_hide(preview_hwnd: HWND) {
    unregister_current_thumbnail();
    unsafe {
        let _ = ShowWindow(preview_hwnd, SW_HIDE);
    }
}

/// 启动独立 Win32 DWM 预览浮窗线程（幂等）。
pub fn ensure_started() -> Result<(), String> {
    let mut guard = manager_slot().lock();
    if guard.is_some() {
        return Ok(());
    }

    let (cmd_tx, cmd_rx) = channel::<PreviewCommand>();
    let (ready_tx, ready_rx) = channel::<Result<isize, String>>();

    let join_handle = thread::Builder::new()
        .name("onering-dwm-preview".to_string())
        .spawn(move || unsafe {
            let Ok(hinstance) = GetModuleHandleW(None) else {
                let _ = ready_tx.send(Err("GetModuleHandleW 失败".to_string()));
                return;
            };
            let class_name: PCWSTR = w!("OneRingDwmPreviewWnd");
            let hcursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(preview_wnd_proc),
                hInstance: hinstance.into(),
                hCursor: hcursor,
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let ex_style = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TRANSPARENT;
            let hwnd = match CreateWindowExW(
                ex_style,
                class_name,
                w!("OneRing Preview"),
                WS_POPUP,
                0,
                0,
                160,
                100,
                None,
                None,
                hinstance,
                None,
            ) {
                Ok(h) => h,
                Err(e) => {
                    let _ = ready_tx.send(Err(format!("创建 DWM 预览窗口失败: {e}")));
                    return;
                }
            };

            // Windows 11 原生圆角（旧系统静默忽略）
            let corner_pref = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWINDOWATTRIBUTE(DWMWA_WINDOW_CORNER_PREFERENCE as i32),
                &corner_pref as *const u32 as *const c_void,
                size_of::<u32>() as u32,
            );

            let _ = ready_tx.send(Ok(hwnd.0 as isize));

            let mut msg = MSG::default();
            loop {
                // 清空队列并合并连续的 Show/Hide，仅应用最后一条有效状态以消除闪烁
                let mut should_exit = false;
                let mut pending_cmd: Option<PreviewCommand> = None;
                while let Ok(cmd) = cmd_rx.try_recv() {
                    if matches!(cmd, PreviewCommand::Shutdown) {
                        should_exit = true;
                        break;
                    }
                    pending_cmd = Some(cmd);
                }
                if should_exit {
                    handle_hide(hwnd);
                    let _ = DestroyWindow(hwnd);
                    break;
                }
                if let Some(cmd) = pending_cmd {
                    match cmd {
                        PreviewCommand::Show(req) => handle_show(hwnd, req),
                        PreviewCommand::Hide => handle_hide(hwnd),
                        PreviewCommand::Shutdown => {}
                    }
                }

                let gm = GetMessageW(&mut msg, None, 0, 0);
                if gm.0 <= 0 {
                    unregister_current_thumbnail();
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        })
        .map_err(|e| format!("启动 DWM 预览线程失败: {e}"))?;

    match ready_rx.recv() {
        Ok(Ok(hwnd)) => {
            *guard = Some(PreviewManagerInner {
                tx: cmd_tx,
                hwnd,
                join_handle: Some(join_handle),
            });
            Ok(())
        }
        Ok(Err(e)) => {
            let _ = join_handle.join();
            Err(e)
        }
        Err(e) => {
            let _ = join_handle.join();
            Err(format!("等待 DWM 预览线程就绪失败: {e}"))
        }
    }
}

fn wake_preview_window(hwnd: isize) {
    if hwnd != 0 {
        unsafe {
            let _ = PostMessageW(
                HWND(hwnd as *mut c_void),
                WM_ONERING_PREVIEW_CMD,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

pub fn show_preview(req: PreviewShowRequest) -> Result<(), String> {
    ensure_started()?;
    let guard = manager_slot().lock();
    if let Some(inner) = guard.as_ref() {
        let _ = inner.tx.send(PreviewCommand::Show(req));
        wake_preview_window(inner.hwnd);
    }
    Ok(())
}

pub fn hide_preview() {
    let guard = manager_slot().lock();
    if let Some(inner) = guard.as_ref() {
        let _ = inner.tx.send(PreviewCommand::Hide);
        wake_preview_window(inner.hwnd);
    }
}

/// 退出前注销 DWM 缩略图并销毁原生预览窗口线程。
pub fn shutdown() {
    let taken = manager_slot().lock().take();
    if let Some(mut inner) = taken {
        let _ = inner.tx.send(PreviewCommand::Shutdown);
        wake_preview_window(inner.hwnd);
        if let Some(handle) = inner.join_handle.take() {
            let _ = handle.join();
        }
    }
}
