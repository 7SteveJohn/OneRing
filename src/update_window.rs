use crate::config::{normalize_mirror_prefix, save_config_atomic, AppConfig};
use crate::engine::window::{resolve_is_dark, trim_process_working_set};
use crate::launcher;
use crate::settings::prompt_text_dialog;
use crate::updater::{
    check_latest_release, current_version_str, detect_install_mode,
    download_and_verify_installer, format_release_notes_plain, launch_installer, InstallMode,
    ReleaseInfo, UpdateCheckOutcome, GITHUB_RELEASES_LATEST_PAGE,
};
use parking_lot::Mutex;
use std::cell::RefCell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Arc;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, LoadCursorW, LoadIconW,
    PostMessageW, RegisterClassW, SetCursor, SetForegroundWindow, SetWindowPos, ShowWindow,
    SystemParametersInfoW, HTCLIENT, IDC_ARROW, IDC_HAND, IDI_APPLICATION, SPI_GETWORKAREA,
    SWP_NOZORDER, SW_HIDE, SW_RESTORE, SW_SHOW, WM_APP, WM_CLOSE, WM_DESTROY,
    WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_SETCURSOR, WM_SIZE,
    WNDCLASSW, WS_CAPTION, WS_OVERLAPPED, WS_SYSMENU,
};

const DWMWA_USE_IMMERSIVE_DARK_MODE: i32 = 20;
const DWMWA_WINDOW_CORNER_PREFERENCE: i32 = 33;
const DWMWCP_ROUND: u32 = 2;

const WIN_BASE_W: f32 = 468.0;
const WIN_BASE_H: f32 = 356.0;
const WM_UPDATE_UI_SYNC: u32 = WM_APP + 52;

static UPDATE_HWND_RAW: AtomicIsize = AtomicIsize::new(0);

#[inline]
fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

struct Palette {
    bg: D2D1_COLOR_F,
    card: D2D1_COLOR_F,
    card_hover: D2D1_COLOR_F,
    border: D2D1_COLOR_F,
    border_strong: D2D1_COLOR_F,
    track: D2D1_COLOR_F,
    text: D2D1_COLOR_F,
    muted: D2D1_COLOR_F,
    accent: D2D1_COLOR_F,
    danger: D2D1_COLOR_F,
    ok: D2D1_COLOR_F,
    on_accent: D2D1_COLOR_F,
}

impl Palette {
    fn for_dark(is_dark: bool) -> Self {
        if is_dark {
            Self {
                bg: rgba(0.090, 0.090, 0.094, 1.0),
                card: rgba(0.137, 0.137, 0.149, 1.0),
                card_hover: rgba(0.173, 0.173, 0.188, 1.0),
                border: rgba(1.0, 1.0, 1.0, 0.085),
                border_strong: rgba(1.0, 1.0, 1.0, 0.22),
                track: rgba(1.0, 1.0, 1.0, 0.10),
                text: rgba(0.945, 0.945, 0.953, 1.0),
                muted: rgba(0.557, 0.557, 0.576, 1.0),
                accent: rgba(0.039, 0.518, 1.0, 1.0),
                danger: rgba(1.0, 0.271, 0.227, 1.0),
                ok: rgba(0.188, 0.820, 0.345, 1.0),
                on_accent: rgba(1.0, 1.0, 1.0, 1.0),
            }
        } else {
            Self {
                bg: rgba(0.925, 0.922, 0.902, 1.0),
                card: rgba(0.965, 0.961, 0.945, 1.0),
                card_hover: rgba(0.937, 0.933, 0.914, 1.0),
                border: rgba(0.114, 0.114, 0.106, 0.095),
                border_strong: rgba(0.114, 0.114, 0.106, 0.22),
                track: rgba(0.114, 0.114, 0.106, 0.10),
                text: rgba(0.114, 0.114, 0.106, 1.0),
                muted: rgba(0.408, 0.404, 0.384, 1.0),
                accent: rgba(0.0, 0.443, 0.890, 1.0),
                danger: rgba(0.788, 0.216, 0.173, 1.0),
                ok: rgba(0.157, 0.655, 0.271, 1.0),
                on_accent: rgba(1.0, 1.0, 1.0, 1.0),
            }
        }
    }
}

pub struct UpdateWindowContext {
    pub config: Arc<Mutex<AppConfig>>,
    pub config_path: PathBuf,
    pub on_request_quit: Box<dyn Fn() + 'static>,
}

#[derive(Debug, Clone)]
enum UpdateUiState {
    Checking,
    UpToDate {
        current: String,
    },
    Available {
        current: String,
        release: ReleaseInfo,
        mode: InstallMode,
    },
    Downloading {
        release: ReleaseInfo,
        downloaded: u64,
        total: Option<u64>,
        using_mirror: bool,
    },
    Verifying {
        release: ReleaseInfo,
    },
    Launching {
        version: String,
    },
    Error {
        message: String,
        release_url: String,
        retry_release: Option<ReleaseInfo>,
    },
}

struct SharedUpdateState {
    ui: UpdateUiState,
    generation: u64,
    cancel: Arc<AtomicBool>,
    pending_quit: bool,
}

#[derive(Debug, Clone)]
enum UpdateAction {
    Recheck,
    Close,
    CancelDownload,
    StartDownloadAndInstall(ReleaseInfo),
    OpenPortableDownload(ReleaseInfo),
    OpenUrl(String),
    EditMirror,
    RetryFromError(Option<ReleaseInfo>),
}

#[derive(Debug, Clone)]
struct HitZone {
    rect: D2D_RECT_F,
    action: UpdateAction,
}

enum PendingUpdateModal {
    OpenUrl(String),
    EditMirror { owner: HWND, current: String },
    Close,
}

struct UpdateResources {
    d2d_factory: ID2D1Factory,
    dwrite: IDWriteFactory,
    fmt_title: IDWriteTextFormat,
    fmt_sub: IDWriteTextFormat,
    fmt_body_center: IDWriteTextFormat,
    fmt_notes: IDWriteTextFormat,
    fmt_btn: IDWriteTextFormat,
}

impl UpdateResources {
    fn create() -> Result<Self, String> {
        unsafe {
            let d2d_factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    .map_err(|e| format!("初始化更新窗 D2D 失败: {e}"))?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("初始化更新窗 DWrite 失败: {e}"))?;

            let mk = |size: f32,
                      weight,
                      halign,
                      valign,
                      wrap|
             -> Result<IDWriteTextFormat, String> {
                let f = dwrite
                    .CreateTextFormat(
                        w!("Microsoft YaHei UI"),
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        w!("zh-CN"),
                    )
                    .map_err(|e| format!("创建字体失败: {e}"))?;
                let _ = f.SetTextAlignment(halign);
                let _ = f.SetParagraphAlignment(valign);
                let _ = f.SetWordWrapping(if wrap {
                    DWRITE_WORD_WRAPPING_WRAP
                } else {
                    DWRITE_WORD_WRAPPING_NO_WRAP
                });
                if !wrap {
                    if let Ok(sign) = dwrite.CreateEllipsisTrimmingSign(&f) {
                        let trimming = DWRITE_TRIMMING {
                            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                            delimiter: 0,
                            delimiterCount: 0,
                        };
                        let _ = f.SetTrimming(&trimming, Some(&sign));
                    }
                }
                Ok(f)
            };

            let fmt_title = mk(
                16.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?;
            let fmt_sub = mk(
                11.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?;
            let fmt_body_center = mk(
                12.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            )?;
            let fmt_notes = mk(
                12.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                true,
            )?;
            let fmt_btn = mk(
                11.5,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?;

            Ok(Self {
                d2d_factory,
                dwrite,
                fmt_title,
                fmt_sub,
                fmt_body_center,
                fmt_notes,
                fmt_btn,
            })
        }
    }
}

struct UpdateWindowHost {
    hwnd: HWND,
    ctx: UpdateWindowContext,
    shared: Arc<Mutex<SharedUpdateState>>,
    res: Option<UpdateResources>,
    rt: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    notes_scroll_y: f32,
    notes_max_scroll: f32,
    hover_pos: (f32, f32),
    hits: Vec<HitZone>,
    notice: String,
}

thread_local! {
    static UPDATE_HOST: RefCell<Option<UpdateWindowHost>> = const { RefCell::new(None) };
}

fn post_ui_sync() {
    let raw = UPDATE_HWND_RAW.load(Ordering::Acquire);
    if raw != 0 {
        unsafe {
            let _ = PostMessageW(
                HWND(raw as *mut c_void),
                WM_UPDATE_UI_SYNC,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

fn format_bytes_mb(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 0.1 {
        format!("{mb:.1} MB")
    } else {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    }
}

#[inline]
fn pt_in_rect(pt: (f32, f32), r: D2D_RECT_F) -> bool {
    pt.0 >= r.left && pt.0 <= r.right && pt.1 >= r.top && pt.1 <= r.bottom
}

pub fn init_update_window_host(ctx: UpdateWindowContext) {
    let shared = Arc::new(Mutex::new(SharedUpdateState {
        ui: UpdateUiState::Checking,
        generation: 0,
        cancel: Arc::new(AtomicBool::new(false)),
        pending_quit: false,
    }));
    UPDATE_HOST.with(|cell| {
        *cell.borrow_mut() = Some(UpdateWindowHost {
            hwnd: HWND::default(),
            ctx,
            shared,
            res: None,
            rt: None,
            brush: None,
            notes_scroll_y: 0.0,
            notes_max_scroll: 0.0,
            hover_pos: (-1.0, -1.0),
            hits: Vec::new(),
            notice: String::new(),
        });
    });
}

pub fn open_update_window_and_check() {
    UPDATE_HOST.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(host) = borrow.as_mut() else {
            return;
        };
        if host.ensure_resources().is_err() {
            return;
        }
        let need_show = if host.hwnd.0.is_null() {
            host.create_hwnd().is_ok()
        } else {
            true
        };
        if !need_show {
            return;
        }
        host.apply_dwm_style();
        let should_start_check = !matches!(
            host.shared.lock().ui,
            UpdateUiState::Checking | UpdateUiState::Downloading { .. } | UpdateUiState::Verifying { .. }
        );
        unsafe {
            let _ = ShowWindow(host.hwnd, SW_RESTORE);
            let _ = ShowWindow(host.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(host.hwnd);
        }
        if should_start_check || host.notes_max_scroll == 0.0 {
            let is_busy = matches!(
                host.shared.lock().ui,
                UpdateUiState::Downloading { .. } | UpdateUiState::Verifying { .. }
            );
            if !is_busy {
                host.start_check();
            }
        }
        host.request_paint();
    });
}

pub fn refresh_update_window_theme() {
    UPDATE_HOST.with(|cell| {
        if let Ok(guard) = cell.try_borrow() {
            if let Some(host) = guard.as_ref() {
                if !host.hwnd.0.is_null() {
                    host.apply_dwm_style();
                    host.request_paint();
                }
            }
        }
    });
}

pub fn destroy_update_window() {
    UPDATE_HWND_RAW.store(0, Ordering::Release);
    UPDATE_HOST.with(|cell| {
        if let Some(host) = cell.borrow_mut().take() {
            host.shared.lock().cancel.store(true, Ordering::Release);
            if !host.hwnd.0.is_null() {
                unsafe {
                    let _ = DestroyWindow(host.hwnd);
                }
            }
        }
    });
}

impl UpdateWindowHost {
    fn ensure_resources(&mut self) -> Result<(), String> {
        if self.res.is_none() {
            self.res = Some(UpdateResources::create()?);
        }
        Ok(())
    }

    fn scale(&self) -> f32 {
        if self.hwnd.0.is_null() {
            return 1.0;
        }
        let dpi = unsafe { GetDpiForWindow(self.hwnd) };
        if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 }
    }

    fn create_hwnd(&mut self) -> Result<(), String> {
        unsafe {
            let hinst = GetModuleHandleW(None).map_err(|e| e.to_string())?;
            let cls = w!("OneRingUpdateWnd");
            let hicon = LoadIconW(hinst, PCWSTR(1 as *const u16))
                .or_else(|_| LoadIconW(None, IDI_APPLICATION))
                .unwrap_or_default();
            let hcursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(update_wnd_proc),
                hInstance: hinst.into(),
                hIcon: hicon,
                hCursor: hcursor,
                lpszClassName: cls,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
            let hwnd = CreateWindowExW(
                Default::default(),
                cls,
                w!("OneRing 检查更新"),
                style,
                200,
                200,
                WIN_BASE_W as i32,
                WIN_BASE_H as i32,
                None,
                None,
                hinst,
                None,
            )
            .map_err(|e| format!("创建更新窗口失败: {e}"))?;
            self.hwnd = hwnd;
            UPDATE_HWND_RAW.store(hwnd.0 as isize, Ordering::Release);

            let dpi = GetDpiForWindow(hwnd).max(96);
            let sc = dpi as f32 / 96.0;
            let mut wr = RECT {
                left: 0,
                top: 0,
                right: (WIN_BASE_W * sc).round() as i32,
                bottom: (WIN_BASE_H * sc).round() as i32,
            };
            let _ = AdjustWindowRectExForDpi(&mut wr, style, false, Default::default(), dpi);
            let win_w = (wr.right - wr.left).max(1);
            let win_h = (wr.bottom - wr.top).max(1);

            let mut work = RECT {
                left: 0,
                top: 0,
                right: 1280,
                bottom: 720,
            };
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut work as *mut RECT as *mut c_void),
                Default::default(),
            );
            let x = work.left + ((work.right - work.left) - win_w) / 2;
            let y = work.top + ((work.bottom - work.top) - win_h) / 2;
            let _ = SetWindowPos(hwnd, None, x, y, win_w, win_h, SWP_NOZORDER);
            self.rt = None;
            self.brush = None;
        }
        Ok(())
    }

    fn apply_dwm_style(&self) {
        if self.hwnd.0.is_null() {
            return;
        }
        let is_dark = resolve_is_dark(&self.ctx.config.lock().appearance.theme);
        let dark_val: i32 = if is_dark { 1 } else { 0 };
        let round_val: u32 = DWMWCP_ROUND;
        unsafe {
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(DWMWA_USE_IMMERSIVE_DARK_MODE),
                &dark_val as *const i32 as *const c_void,
                std::mem::size_of::<i32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(DWMWA_WINDOW_CORNER_PREFERENCE),
                &round_val as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
    }

    fn request_paint(&self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = InvalidateRect(self.hwnd, None, false);
            }
        }
    }

    fn ensure_rt(&mut self) -> Result<(ID2D1HwndRenderTarget, ID2D1SolidColorBrush), ()> {
        if let (Some(rt), Some(brush)) = (self.rt.as_ref(), self.brush.as_ref()) {
            return Ok((rt.clone(), brush.clone()));
        }
        let Some(res) = self.res.as_ref() else {
            return Err(());
        };
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let pw = (rc.right - rc.left).max(1) as u32;
        let ph = (rc.bottom - rc.top).max(1) as u32;
        let dpi = unsafe { GetDpiForWindow(self.hwnd) }.max(96) as f32;
        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: windows::Win32::Graphics::Direct2D::Common::D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: dpi,
            dpiY: dpi,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: self.hwnd,
            pixelSize: D2D_SIZE_U {
                width: pw,
                height: ph,
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let rt = unsafe {
            res.d2d_factory
                .CreateHwndRenderTarget(&rt_props, &hwnd_props)
                .map_err(|_| ())?
        };
        unsafe {
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
        }
        let brush = unsafe {
            rt.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None)
                .map_err(|_| ())?
        };
        self.rt = Some(rt.clone());
        self.brush = Some(brush.clone());
        Ok((rt, brush))
    }

    fn start_check(&mut self) {
        self.notes_scroll_y = 0.0;
        self.notes_max_scroll = 0.0;
        self.notice.clear();
        let gen = {
            let mut st = self.shared.lock();
            st.cancel.store(true, Ordering::Release);
            st.generation = st.generation.wrapping_add(1);
            st.cancel = Arc::new(AtomicBool::new(false));
            st.pending_quit = false;
            st.ui = UpdateUiState::Checking;
            st.generation
        };
        let shared = Arc::clone(&self.shared);
        self.request_paint();

        std::thread::spawn(move || {
            let result = check_latest_release();
            let mut st = shared.lock();
            if st.generation != gen {
                return;
            }
            st.ui = match result {
                Ok(UpdateCheckOutcome::UpToDate { current, .. }) => UpdateUiState::UpToDate {
                    current: current.display_string(),
                },
                Ok(UpdateCheckOutcome::UpdateAvailable {
                    current,
                    release,
                    mode,
                }) => UpdateUiState::Available {
                    current: current.display_string(),
                    release,
                    mode,
                },
                Err(message) => UpdateUiState::Error {
                    message,
                    release_url: GITHUB_RELEASES_LATEST_PAGE.to_string(),
                    retry_release: None,
                },
            };
            drop(st);
            post_ui_sync();
        });
    }

    fn start_download_and_install(&mut self, release: ReleaseInfo) {
        self.notice.clear();
        let Some(asset) = release.installer_asset.clone() else {
            self.shared.lock().ui = UpdateUiState::Error {
                message: "该版本未附带安装版 (.exe) 资产，请点击下方按钮前往 Release 页查看。"
                    .to_string(),
                release_url: release.html_url.clone(),
                retry_release: None,
            };
            self.request_paint();
            return;
        };

        let mirror_prefix = self.ctx.config.lock().update.mirror_prefix.clone();
        let (gen, cancel) = {
            let mut st = self.shared.lock();
            st.cancel.store(true, Ordering::Release);
            st.generation = st.generation.wrapping_add(1);
            let cancel = Arc::new(AtomicBool::new(false));
            st.cancel = Arc::clone(&cancel);
            st.pending_quit = false;
            st.ui = UpdateUiState::Downloading {
                release: release.clone(),
                downloaded: 0,
                total: (asset.size > 0).then_some(asset.size),
                using_mirror: false,
            };
            (st.generation, cancel)
        };
        let shared = Arc::clone(&self.shared);
        self.request_paint();

        std::thread::spawn(move || {
            let dl_res = download_and_verify_installer(
                &asset,
                mirror_prefix.as_deref(),
                &cancel,
                |prog| {
                    let mut st = shared.lock();
                    if st.generation != gen {
                        return;
                    }
                    st.ui = UpdateUiState::Downloading {
                        release: release.clone(),
                        downloaded: prog.downloaded,
                        total: prog.total,
                        using_mirror: prog.using_mirror,
                    };
                    drop(st);
                    post_ui_sync();
                },
                || {
                    let mut st = shared.lock();
                    if st.generation != gen {
                        return;
                    }
                    st.ui = UpdateUiState::Verifying {
                        release: release.clone(),
                    };
                    drop(st);
                    post_ui_sync();
                },
            );

            match dl_res {
                Ok(exe_path) => {
                    {
                        let mut st = shared.lock();
                        if st.generation != gen {
                            return;
                        }
                        st.ui = UpdateUiState::Launching {
                            version: release.version.display_string(),
                        };
                    }
                    post_ui_sync();

                    match launch_installer(&exe_path) {
                        Ok(()) => {
                            let mut st = shared.lock();
                            if st.generation != gen {
                                return;
                            }
                            st.pending_quit = true;
                            drop(st);
                            post_ui_sync();
                        }
                        Err(err) => {
                            let mut st = shared.lock();
                            if st.generation != gen {
                                return;
                            }
                            st.ui = UpdateUiState::Error {
                                message: format!("安装向导启动失败：{err}"),
                                release_url: release.html_url.clone(),
                                retry_release: Some(release),
                            };
                            drop(st);
                            post_ui_sync();
                        }
                    }
                }
                Err(err) => {
                    let mut st = shared.lock();
                    if st.generation != gen {
                        return;
                    }
                    if err == "已取消下载" {
                        st.ui = UpdateUiState::Available {
                            current: current_version_str().to_string(),
                            release,
                            mode: detect_install_mode(),
                        };
                    } else {
                        st.ui = UpdateUiState::Error {
                            message: err,
                            release_url: release.html_url.clone(),
                            retry_release: Some(release),
                        };
                    }
                    drop(st);
                    post_ui_sync();
                }
            }
        });
    }

    fn cancel_download(&mut self) {
        let cancel = {
            let st = self.shared.lock();
            Arc::clone(&st.cancel)
        };
        cancel.store(true, Ordering::Release);
        self.notice = "正在取消下载…".to_string();
        self.request_paint();
    }

    fn hide_and_release(&mut self) {
        {
            let mut st = self.shared.lock();
            st.cancel.store(true, Ordering::Release);
            st.generation = st.generation.wrapping_add(1);
            st.pending_quit = false;
            if matches!(
                st.ui,
                UpdateUiState::Checking | UpdateUiState::Downloading { .. } | UpdateUiState::Verifying { .. }
            ) {
                st.ui = UpdateUiState::UpToDate {
                    current: current_version_str().to_string(),
                };
            }
        }
        self.rt = None;
        self.brush = None;
        self.hits.clear();
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        trim_process_working_set();
    }

    unsafe fn draw_button(
        &self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        rect: D2D_RECT_F,
        text: &str,
        primary: bool,
    ) {
        let hovered = pt_in_rect(self.hover_pos, rect);
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: 7.0,
            radiusY: 7.0,
        };
        let fill = if primary {
            if hovered {
                rgba(
                    (pal.accent.r + 0.06).min(1.0),
                    (pal.accent.g + 0.06).min(1.0),
                    (pal.accent.b + 0.06).min(1.0),
                    1.0,
                )
            } else {
                pal.accent
            }
        } else if hovered {
            pal.card_hover
        } else {
            pal.card
        };
        brush.SetColor(&fill);
        rt.FillRoundedRectangle(&rr, brush);
        if !primary {
            brush.SetColor(&if hovered {
                pal.border_strong
            } else {
                pal.border
            });
            rt.DrawRoundedRectangle(&rr, brush, 1.0, None);
        }
        let fmt = &self.res.as_ref().expect("update resources").fmt_btn;
        brush.SetColor(&if primary { pal.on_accent } else { pal.text });
        let w = HSTRING::from(text);
        rt.DrawText(
            w.as_wide(),
            fmt,
            &rect,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }

    unsafe fn draw_text(
        &self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        text: &str,
        fmt: &IDWriteTextFormat,
        rect: D2D_RECT_F,
        color: D2D1_COLOR_F,
    ) {
        brush.SetColor(&color);
        let w = HSTRING::from(text);
        rt.DrawText(
            w.as_wide(),
            fmt,
            &rect,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }

    fn paint(&mut self) {
        if self.hwnd.0.is_null() {
            return;
        }
        let Ok((rt, brush)) = self.ensure_rt() else {
            return;
        };
        let is_dark = resolve_is_dark(&self.ctx.config.lock().appearance.theme);
        let has_mirror = self.ctx.config.lock().update.mirror_prefix.is_some();
        let pal = Palette::for_dark(is_dark);
        let ui_snap = self.shared.lock().ui.clone();
        let mode = detect_install_mode();

        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let sc = self.scale();
        let log_w = (rc.right - rc.left).max(1) as f32 / sc;
        let log_h = (rc.bottom - rc.top).max(1) as f32 / sc;

        self.hits.clear();

        let (title_text, sub_text) = match &ui_snap {
            UpdateUiState::Checking => (
                "检查更新".to_string(),
                format!("当前版本 {} · {} · 正在连接 GitHub", current_version_str(), mode.label()),
            ),
            UpdateUiState::UpToDate { current, .. } => (
                "已是最新版本".to_string(),
                format!(
                    "当前版本 {current} · {}{}",
                    mode.label(),
                    if has_mirror { " · 已配置备用镜像" } else { "" }
                ),
            ),
            UpdateUiState::Available { current, release, mode: m } => (
                format!("发现新版本 {}", release.tag_name),
                format!(
                    "当前 {current} -> 最新 {} · {}{}",
                    release.version.display_string(),
                    m.label(),
                    if has_mirror { " · 已配置备用镜像" } else { "" }
                ),
            ),
            UpdateUiState::Downloading {
                release,
                using_mirror,
                ..
            } => (
                format!("正在下载 {}", release.tag_name),
                format!(
                    "来源：{} · 下载完成后自动校验 SHA-256",
                    if *using_mirror {
                        "自定义镜像"
                    } else {
                        "官方直连"
                    }
                ),
            ),
            UpdateUiState::Verifying { release } => (
                format!("正在校验 {}", release.tag_name),
                "使用 Windows 原生 BCrypt 验证 SHA-256 摘要".to_string(),
            ),
            UpdateUiState::Launching { version } => (
                format!("正在启动安装器 v{version}"),
                "OneRing 即将优雅退出以完成升级".to_string(),
            ),
            UpdateUiState::Error { .. } => (
                "更新未完成".to_string(),
                format!(
                    "当前版本 {} · {}{}",
                    current_version_str(),
                    mode.label(),
                    if has_mirror { " · 已配置备用镜像" } else { "" }
                ),
            ),
        };

        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(self.hwnd, &mut ps);
            rt.BeginDraw();
            rt.Clear(Some(&pal.bg));

            let pad = 22.0;
            let content_w = (log_w - pad * 2.0).max(120.0);
            let res = self.res.as_ref().expect("update resources");
            let fmt_title = res.fmt_title.clone();
            let fmt_sub = res.fmt_sub.clone();
            let fmt_body_center = res.fmt_body_center.clone();
            let fmt_notes = res.fmt_notes.clone();
            let dwrite = res.dwrite.clone();

            self.draw_text(
                &rt,
                &brush,
                &title_text,
                &fmt_title,
                D2D_RECT_F {
                    left: pad,
                    top: 18.0,
                    right: log_w - pad,
                    bottom: 44.0,
                },
                pal.text,
            );
            self.draw_text(
                &rt,
                &brush,
                &sub_text,
                &fmt_sub,
                D2D_RECT_F {
                    left: pad,
                    top: 44.0,
                    right: log_w - pad,
                    bottom: 64.0,
                },
                pal.muted,
            );

            let card_rect = D2D_RECT_F {
                left: pad,
                top: 76.0,
                right: log_w - pad,
                bottom: log_h - 68.0,
            };
            let card_rr = D2D1_ROUNDED_RECT {
                rect: card_rect,
                radiusX: 10.0,
                radiusY: 10.0,
            };
            brush.SetColor(&pal.card);
            rt.FillRoundedRectangle(&card_rr, &brush);
            brush.SetColor(&pal.border);
            rt.DrawRoundedRectangle(&card_rr, &brush, 1.0, None);

            let btn_y = log_h - 50.0;
            let btn_h = 32.0;

            match &ui_snap {
                UpdateUiState::Checking => {
                    self.notes_max_scroll = 0.0;
                    self.draw_text(
                        &rt,
                        &brush,
                        "正在查询 GitHub Releases 最新版本…",
                        &fmt_body_center,
                        card_rect,
                        pal.muted,
                    );
                    let r_close = D2D_RECT_F {
                        left: log_w - pad - 86.0,
                        top: btn_y,
                        right: log_w - pad,
                        bottom: btn_y + btn_h,
                    };
                    self.draw_button(&rt, &brush, &pal, r_close, "关闭", false);
                    self.hits.push(HitZone {
                        rect: r_close,
                        action: UpdateAction::Close,
                    });
                }
                UpdateUiState::UpToDate { current, .. } => {
                    self.notes_max_scroll = 0.0;
                    let msg = format!("OneRing {current} 已是最新版本，无需更新。");
                    self.draw_text(
                        &rt,
                        &brush,
                        &msg,
                        &fmt_body_center,
                        D2D_RECT_F {
                            left: card_rect.left + 16.0,
                            top: card_rect.top + 16.0,
                            right: card_rect.right - 16.0,
                            bottom: card_rect.bottom - 16.0,
                        },
                        pal.text,
                    );
                    let r_re = D2D_RECT_F {
                        left: pad,
                        top: btn_y,
                        right: pad + 92.0,
                        bottom: btn_y + btn_h,
                    };
                    let r_close = D2D_RECT_F {
                        left: log_w - pad - 86.0,
                        top: btn_y,
                        right: log_w - pad,
                        bottom: btn_y + btn_h,
                    };
                    self.draw_button(&rt, &brush, &pal, r_re, "重新检查", false);
                    self.draw_button(&rt, &brush, &pal, r_close, "关闭", true);
                    self.hits.push(HitZone {
                        rect: r_re,
                        action: UpdateAction::Recheck,
                    });
                    self.hits.push(HitZone {
                        rect: r_close,
                        action: UpdateAction::Close,
                    });
                }
                UpdateUiState::Available { release, mode: m, .. } => {
                    let notes = format_release_notes_plain(&release.body);
                    let inner = D2D_RECT_F {
                        left: card_rect.left + 14.0,
                        top: card_rect.top + 12.0,
                        right: card_rect.right - 18.0,
                        bottom: card_rect.bottom - 12.0,
                    };
                    let view_w = (inner.right - inner.left).max(40.0);
                    let view_h = (inner.bottom - inner.top).max(40.0);

                    let w_notes = HSTRING::from(notes.as_str());
                    let layout_opt =
                        dwrite.CreateTextLayout(w_notes.as_wide(), &fmt_notes, view_w, 4096.0);
                    if let Ok(layout) = layout_opt {
                        let mut metrics = DWRITE_TEXT_METRICS::default();
                        let _ = layout.GetMetrics(&mut metrics);
                        let max_scroll = (metrics.height - view_h).max(0.0);
                        self.notes_max_scroll = max_scroll;
                        self.notes_scroll_y = self.notes_scroll_y.clamp(-max_scroll, 0.0);

                        rt.PushAxisAlignedClip(&inner, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                        brush.SetColor(&pal.text);
                        rt.DrawTextLayout(
                            windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F {
                                x: inner.left,
                                y: inner.top + self.notes_scroll_y,
                            },
                            &layout,
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        );
                        rt.PopAxisAlignedClip();

                        if max_scroll > 1.0 {
                            let bar_track_h = view_h;
                            let thumb_h = (view_h * (view_h / metrics.height)).clamp(24.0, bar_track_h);
                            let ratio = (-self.notes_scroll_y / max_scroll).clamp(0.0, 1.0);
                            let thumb_y = inner.top + ratio * (bar_track_h - thumb_h);
                            brush.SetColor(&pal.border_strong);
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: D2D_RECT_F {
                                        left: card_rect.right - 9.0,
                                        top: thumb_y,
                                        right: card_rect.right - 5.0,
                                        bottom: thumb_y + thumb_h,
                                    },
                                    radiusX: 2.0,
                                    radiusY: 2.0,
                                },
                                &brush,
                            );
                        }
                    } else {
                        self.notes_max_scroll = 0.0;
                        self.draw_text(&rt, &brush, &notes, &fmt_notes, inner, pal.text);
                    }

                    match m {
                        InstallMode::Installer => {
                            let r_mirror = D2D_RECT_F {
                                left: pad,
                                top: btn_y,
                                right: pad + 88.0,
                                bottom: btn_y + btn_h,
                            };
                            let r_page = D2D_RECT_F {
                                left: pad + 96.0,
                                top: btn_y,
                                right: pad + 206.0,
                                bottom: btn_y + btn_h,
                            };
                            let r_primary = D2D_RECT_F {
                                left: log_w - pad - 112.0,
                                top: btn_y,
                                right: log_w - pad,
                                bottom: btn_y + btn_h,
                            };
                            self.draw_button(&rt, &brush, &pal, r_mirror, "镜像设置…", false);
                            self.draw_button(&rt, &brush, &pal, r_page, "打开 Release 页", false);
                            self.draw_button(&rt, &brush, &pal, r_primary, "下载并安装", true);
                            self.hits.push(HitZone {
                                rect: r_mirror,
                                action: UpdateAction::EditMirror,
                            });
                            self.hits.push(HitZone {
                                rect: r_page,
                                action: UpdateAction::OpenUrl(release.html_url.clone()),
                            });
                            self.hits.push(HitZone {
                                rect: r_primary,
                                action: UpdateAction::StartDownloadAndInstall(release.clone()),
                            });
                        }
                        InstallMode::Portable => {
                            let r_page = D2D_RECT_F {
                                left: pad,
                                top: btn_y,
                                right: pad + 114.0,
                                bottom: btn_y + btn_h,
                            };
                            let r_primary = D2D_RECT_F {
                                left: log_w - pad - 134.0,
                                top: btn_y,
                                right: log_w - pad,
                                bottom: btn_y + btn_h,
                            };
                            self.draw_button(&rt, &brush, &pal, r_page, "打开 Release 页", false);
                            self.draw_button(&rt, &brush, &pal, r_primary, "下载便携包 (.zip)", true);
                            self.hits.push(HitZone {
                                rect: r_page,
                                action: UpdateAction::OpenUrl(release.html_url.clone()),
                            });
                            self.hits.push(HitZone {
                                rect: r_primary,
                                action: UpdateAction::OpenPortableDownload(release.clone()),
                            });
                        }
                    }
                }
                UpdateUiState::Downloading {
                    downloaded, total, ..
                } => {
                    self.notes_max_scroll = 0.0;
                    let bar_l = card_rect.left + 26.0;
                    let bar_r = card_rect.right - 26.0;
                    let bar_y = (card_rect.top + card_rect.bottom) * 0.5 - 5.0;
                    let bar_h = 10.0;
                    let track_rect = D2D_RECT_F {
                        left: bar_l,
                        top: bar_y,
                        right: bar_r,
                        bottom: bar_y + bar_h,
                    };
                    brush.SetColor(&pal.track);
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: track_rect,
                            radiusX: 5.0,
                            radiusY: 5.0,
                        },
                        &brush,
                    );
                    let ratio = match total {
                        Some(t) if *t > 0 => (*downloaded as f32 / *t as f32).clamp(0.02, 1.0),
                        _ => 0.35,
                    };
                    let fill_rect = D2D_RECT_F {
                        left: bar_l,
                        top: bar_y,
                        right: bar_l + (bar_r - bar_l) * ratio,
                        bottom: bar_y + bar_h,
                    };
                    brush.SetColor(&pal.accent);
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: fill_rect,
                            radiusX: 5.0,
                            radiusY: 5.0,
                        },
                        &brush,
                    );
                    let status_line = match total {
                        Some(t) if *t > 0 => {
                            let pct = ((*downloaded as f64 / *t as f64) * 100.0).clamp(0.0, 100.0);
                            format!(
                                "{} / {}（{pct:.0}%）",
                                format_bytes_mb(*downloaded),
                                format_bytes_mb(*t)
                            )
                        }
                        _ => format!("已下载 {}", format_bytes_mb(*downloaded)),
                    };
                    self.draw_text(
                        &rt,
                        &brush,
                        &status_line,
                        &fmt_body_center,
                        D2D_RECT_F {
                            left: bar_l,
                            top: bar_y + 18.0,
                            right: bar_r,
                            bottom: bar_y + 42.0,
                        },
                        pal.muted,
                    );
                    let r_cancel = D2D_RECT_F {
                        left: log_w - pad - 96.0,
                        top: btn_y,
                        right: log_w - pad,
                        bottom: btn_y + btn_h,
                    };
                    self.draw_button(&rt, &brush, &pal, r_cancel, "取消下载", false);
                    self.hits.push(HitZone {
                        rect: r_cancel,
                        action: UpdateAction::CancelDownload,
                    });
                }
                UpdateUiState::Verifying { .. } => {
                    self.notes_max_scroll = 0.0;
                    self.draw_text(
                        &rt,
                        &brush,
                        "下载完成，正在严格校验 SHA-256 摘要…",
                        &fmt_body_center,
                        card_rect,
                        pal.text,
                    );
                }
                UpdateUiState::Launching { version } => {
                    self.notes_max_scroll = 0.0;
                    let msg = format!("校验通过，正在启动 OneRing v{version} 安装向导…");
                    self.draw_text(&rt, &brush, &msg, &fmt_body_center, card_rect, pal.ok);
                }
                UpdateUiState::Error {
                    message,
                    release_url,
                    retry_release,
                } => {
                    self.notes_max_scroll = 0.0;
                    self.draw_text(
                        &rt,
                        &brush,
                        message,
                        &fmt_body_center,
                        D2D_RECT_F {
                            left: card_rect.left + 18.0,
                            top: card_rect.top + 16.0,
                            right: card_rect.right - 18.0,
                            bottom: card_rect.bottom - 16.0,
                        },
                        pal.danger,
                    );
                    let r_mirror = D2D_RECT_F {
                        left: pad,
                        top: btn_y,
                        right: pad + 88.0,
                        bottom: btn_y + btn_h,
                    };
                    let r_page = D2D_RECT_F {
                        left: pad + 96.0,
                        top: btn_y,
                        right: pad + 206.0,
                        bottom: btn_y + btn_h,
                    };
                    let r_retry = D2D_RECT_F {
                        left: log_w - pad - 88.0,
                        top: btn_y,
                        right: log_w - pad,
                        bottom: btn_y + btn_h,
                    };
                    self.draw_button(&rt, &brush, &pal, r_mirror, "镜像设置…", false);
                    self.draw_button(&rt, &brush, &pal, r_page, "打开 Release 页", false);
                    self.draw_button(&rt, &brush, &pal, r_retry, "重试", true);
                    self.hits.push(HitZone {
                        rect: r_mirror,
                        action: UpdateAction::EditMirror,
                    });
                    self.hits.push(HitZone {
                        rect: r_page,
                        action: UpdateAction::OpenUrl(release_url.clone()),
                    });
                    self.hits.push(HitZone {
                        rect: r_retry,
                        action: UpdateAction::RetryFromError(retry_release.clone()),
                    });
                }
            }

            if !self.notice.is_empty() {
                self.draw_text(
                    &rt,
                    &brush,
                    &self.notice,
                    &fmt_sub,
                    D2D_RECT_F {
                        left: pad,
                        top: log_h - 66.0,
                        right: pad + content_w,
                        bottom: log_h - 50.0,
                    },
                    pal.muted,
                );
            }

            let end_res = rt.EndDraw(None, None);
            let _ = EndPaint(self.hwnd, &ps);
            if end_res.is_err() {
                self.rt = None;
                self.brush = None;
            }
        }
    }

    fn handle_click(&mut self, mx: f32, my: f32) -> Option<PendingUpdateModal> {
        let hit = self
            .hits
            .iter()
            .rev()
            .find(|h| pt_in_rect((mx, my), h.rect))
            .cloned()?;
        match hit.action {
            UpdateAction::Recheck => {
                self.start_check();
                None
            }
            UpdateAction::Close => Some(PendingUpdateModal::Close),
            UpdateAction::CancelDownload => {
                self.cancel_download();
                None
            }
            UpdateAction::StartDownloadAndInstall(release) => {
                self.start_download_and_install(release);
                None
            }
            UpdateAction::OpenPortableDownload(release) => {
                let url = release
                    .portable_asset
                    .map(|a| a.download_url)
                    .unwrap_or(release.html_url);
                Some(PendingUpdateModal::OpenUrl(url))
            }
            UpdateAction::OpenUrl(url) => Some(PendingUpdateModal::OpenUrl(url)),
            UpdateAction::EditMirror => {
                let current = self
                    .ctx
                    .config
                    .lock()
                    .update
                    .mirror_prefix
                    .clone()
                    .unwrap_or_default();
                Some(PendingUpdateModal::EditMirror {
                    owner: self.hwnd,
                    current,
                })
            }
            UpdateAction::RetryFromError(Some(release)) => {
                self.start_download_and_install(release);
                None
            }
            UpdateAction::RetryFromError(None) => {
                self.start_check();
                None
            }
        }
    }
}

fn run_pending_update_modal(pending: Option<PendingUpdateModal>) {
    let Some(action) = pending else {
        return;
    };
    match action {
        PendingUpdateModal::Close => {
            UPDATE_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.hide_and_release();
                    }
                }
            });
        }
        PendingUpdateModal::OpenUrl(url) => {
            let _ = launcher::shell_open(&url, None, None);
        }
        PendingUpdateModal::EditMirror { owner, current } => {
            let Some(raw) =
                prompt_text_dialog(owner, "自定义下载镜像前缀（留空恢复直连）", &current)
            else {
                return;
            };
            UPDATE_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        let trimmed = raw.trim();
                        if trimmed.is_empty() {
                            let snap = {
                                let mut cfg = host.ctx.config.lock();
                                cfg.update.mirror_prefix = None;
                                cfg.normalize();
                                cfg.clone()
                            };
                            host.notice = match save_config_atomic(&host.ctx.config_path, &snap) {
                                Ok(()) => "已清除自定义镜像，恢复官方直连".to_string(),
                                Err(e) => format!("保存配置失败：{e}"),
                            };
                        } else if let Some(norm) = normalize_mirror_prefix(trimmed) {
                            let snap = {
                                let mut cfg = host.ctx.config.lock();
                                cfg.update.mirror_prefix = Some(norm);
                                cfg.normalize();
                                cfg.clone()
                            };
                            host.notice = match save_config_atomic(&host.ctx.config_path, &snap) {
                                Ok(()) => "已保存备用下载镜像（官方直连失败时自动回退）".to_string(),
                                Err(e) => format!("保存配置失败：{e}"),
                            };
                        } else {
                            host.notice =
                                "镜像前缀无效（需以 http:// 或 https:// 开头）".to_string();
                        }
                        host.request_paint();
                    }
                }
            });
        }
    }
}

unsafe extern "system" fn update_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_SETCURSOR => {
            let hit_test = (lparam.0 & 0xFFFF) as u16 as u32;
            if hit_test == HTCLIENT {
                let over = UPDATE_HOST.with(|cell| {
                    cell.try_borrow()
                        .ok()
                        .and_then(|g| {
                            g.as_ref().map(|host| {
                                host.hits
                                    .iter()
                                    .any(|h| pt_in_rect(host.hover_pos, h.rect))
                            })
                        })
                        .unwrap_or(false)
                });
                if let Ok(cur) = LoadCursorW(None, if over { IDC_HAND } else { IDC_ARROW }) {
                    SetCursor(cur);
                }
                LRESULT(1)
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            let nw = (lparam.0 & 0xFFFF) as u32;
            let nh = ((lparam.0 >> 16) & 0xFFFF) as u32;
            UPDATE_HOST.with(|cell| {
                if let Ok(guard) = cell.try_borrow() {
                    if let Some(host) = guard.as_ref() {
                        if let Some(rt) = host.rt.as_ref() {
                            let _ = rt.Resize(&D2D_SIZE_U {
                                width: nw.max(1),
                                height: nh.max(1),
                            });
                        }
                        host.request_paint();
                    }
                }
            });
            LRESULT(0)
        }
        WM_PAINT => {
            UPDATE_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.paint();
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            UPDATE_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        let sc = host.scale();
                        host.hover_pos = (x / sc, y / sc);
                        host.request_paint();
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let pending = UPDATE_HOST.with(|cell| {
                cell.try_borrow_mut().ok().and_then(|mut g| {
                    g.as_mut().and_then(|host| {
                        let sc = host.scale();
                        host.handle_click(x / sc, y / sc)
                    })
                })
            });
            run_pending_update_modal(pending);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as f32;
            UPDATE_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        if host.notes_max_scroll > 0.0 {
                            host.notes_scroll_y = (host.notes_scroll_y + delta * 0.35)
                                .clamp(-host.notes_max_scroll, 0.0);
                            host.request_paint();
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_UPDATE_UI_SYNC => {
            let should_quit = UPDATE_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.request_paint();
                        let mut st = host.shared.lock();
                        if st.pending_quit {
                            st.pending_quit = false;
                            return true;
                        }
                    }
                }
                false
            });
            if should_quit {
                UPDATE_HOST.with(|cell| {
                    if let Ok(guard) = cell.try_borrow() {
                        if let Some(host) = guard.as_ref() {
                            (host.ctx.on_request_quit)();
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            UPDATE_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.hide_and_release();
                    }
                }
            });
            LRESULT(0)
        }
        WM_DESTROY => {
            UPDATE_HWND_RAW.store(0, Ordering::Release);
            UPDATE_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.hwnd = HWND::default();
                        host.rt = None;
                        host.brush = None;
                    }
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
