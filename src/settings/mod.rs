use crate::config::{
    build_filebutler_search_slot, build_slot_from_path, default_data_dir,
    has_filebutler_search_slot, is_datadir_redirected, is_portable_mode, normalize_root_path,
    remove_slot_with_snapshot, rename_slot_recursive, save_config_atomic, ungroup_child_slot,
    vk_to_display, AppConfig, AppearanceConfig,
    HotkeyBinding, RecommendationSourceMode, RingSlot, SearchEngineMode, SlotAction,
    SlotSourceMode, SubmenuStyle, ThemeMode,
    TriggerConfig, TriggerKind, TriggerMode,
};
use crate::engine::window::{resolve_is_dark, trim_process_working_set};
use crate::filebutler::{
    format_count_commas, probe_filebutler_status, FileButlerStatusSummary,
};
use crate::hook::HookController;
use crate::quick_search::{
    compute_roots_signature_with_mode, resolve_effective_engine, resolve_quick_index_path,
    scan_roots_for_config, EffectiveSearchEngine, QuickSearchStatusSummary,
};
use crate::search_overlay::{
    current_quick_search_status, notify_quick_index_dir_changed, notify_quick_roots_changed,
    notify_search_engine_config_changed, request_quick_index_rebuild,
};
use crate::stacky::{
    probe_stacky_status, resolve_effective_slots, stacky_category_name_from_slot_id,
    StackyStatusSummary,
};
use crate::tray::{is_autostart_enabled, set_autostart_enabled};
use crate::win32::windows::enumerate_user_windows;
use parking_lot::Mutex;
use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Arc;
use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN,
    D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
    ID2D1SolidColorBrush,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_ROUND,
    D2D1_DASH_STYLE_CUSTOM, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1_SWEEP_DIRECTION_CLOCKWISE,
    D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, DeleteObject, EndPaint, InvalidateRect, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE, HFONT, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT,
};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, ShellExecuteW, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR,
    FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LMENU, VK_LSHIFT,
    VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetWindowTextLengthW, GetWindowTextW, LoadCursorW, LoadIconW, MessageBoxW, PostMessageW,
    PostQuitMessage, RegisterClassW, SendMessageW, SetCursor, SetForegroundWindow, SetWindowPos,
    SetWindowTextW, ShowWindow, TranslateMessage, ES_AUTOHSCROLL, HTCLIENT, IDC_ARROW, IDC_HAND,
    IDI_APPLICATION, IDOK, IDYES, MB_ICONQUESTION, MB_YESNO, MSG,
    SWP_NOMOVE, SW_HIDE, SW_RESTORE, SW_SHOW, WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_CLOSE,
    WM_COMMAND, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_PAINT, WM_SETCURSOR, WM_SIZE, WM_SYSKEYDOWN, WNDCLASSW, WS_BORDER,
    WS_CAPTION, WS_CHILD, WS_EX_DLGMODALFRAME, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_POPUP,
    WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

const WM_SETTINGS_SEARCH_STATUS: u32 = WM_APP + 44;
static SETTINGS_HWND_RAW: AtomicIsize = AtomicIsize::new(0);

/// 供后台索引线程跨线程安全通知设置窗口刷新检索状态摘要。
pub fn post_refresh_search_status() {
    let raw = SETTINGS_HWND_RAW.load(Ordering::Acquire);
    if raw != 0 {
        unsafe {
            let _ = PostMessageW(
                HWND(raw as *mut c_void),
                WM_SETTINGS_SEARCH_STATUS,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

const DWMWA_USE_IMMERSIVE_DARK_MODE: i32 = 20;
const DWMWA_WINDOW_CORNER_PREFERENCE: i32 = 33;
const DWMWCP_ROUND: u32 = 2;

const WIN_BASE_W: f32 = 804.0;
const WIN_BASE_H: f32 = 684.0;
const SIDEBAR_W: f32 = 176.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Trigger,
    Exempt,
    Appearance,
    Slots,
    Modules,
}

#[derive(Debug, Clone)]
enum WidgetAction {
    SwitchTab(SettingsTab),
    SetTriggerKind(TriggerKind),
    SetTriggerMode(TriggerMode),
    ToggleRecordHotkey,
    AdjustLongPress(i32),
    ToggleExemptFullscreen,
    ToggleAutostart,
    ToggleClickOutsideToClose,
    ToggleRecommendationEnabled,
    SetRecommendationSource(RecommendationSourceMode),
    ClearRecommendationHistory,
    TogglePauseHook,
    OpenConfigDir,
    BackupConfig,
    ResetAppearanceAndTrigger,
    SetExemptMode(String),
    SelectExemptItem(String),
    AddExemptExe(String),
    RemoveExemptItem(String),
    RemoveSelectedExempt,
    ClearExemptList,
    PickExemptExeFromDialog,
    PromptExemptExeManual,
    RefreshRunningApps,
    SetTheme(ThemeMode),
    SetGlassMode(bool),
    SetSubmenuStyle(SubmenuStyle),
    PickCenterImage,
    ResetCenterImage,
    AdjustInnerRadius(i32),
    AdjustOuterGap(i32),
    AdjustSlotsPerPage(i32),
    ToggleScrollByPage,
    TogglePreviewEnabled,
    ToggleShowHoverName,
    SetPreviewSize(u32, u32),
    SelectSlot { slot_id: String, parent_id: Option<String> },
    ToggleExpandParent(String),
    MoveSelectedSlot(i32),
    RenameSelectedSlot,
    UngroupSelectedSlot,
    RemoveSelectedSlot,
    AddSlotFromDialog,
    AddChildSlotFromDialog,
    ToggleRecordWakeHotkey,
    ClearWakeHotkey,
    PickSlotIconFromDialog,
    ResetSlotIcon,
    SetSlotSource(SlotSourceMode),
    ToggleStackyHideEmpty,
    ToggleStackyShowOpenFolder,
    PickStackyConfigFromDialog,
    ResetStackyConfigPath,
    RefreshStackyNow,
    OpenSelectedStackyFolder,
    RefreshFileButlerNow,
    SetSearchEngineMode(SearchEngineMode),
    ToggleQuickSearchIncludeDefaultRoots,
    PickQuickSearchExtraRootFromDialog,
    ClearQuickSearchExtraRoots,
    PickQuickSearchIndexDirFromDialog,
    ResetQuickSearchIndexDir,
    PickFileButlerDataDirFromDialog,
    ResetFileButlerDataDir,
    PickFileButlerExeFromDialog,
    ResetFileButlerExePath,
    ToggleFileButlerTypeToSearch,
    AddFileButlerSearchSlot,
    TestOpenFileButlerSearch,
    CheckForUpdate,
}

#[derive(Debug, Clone)]
enum PendingSettingsModal {
    PickCenterImage { owner: HWND },
    RenameSlot { owner: HWND, slot_id: String, current_label: String },
    AddSlot { owner: HWND },
    AddChildSlot { owner: HWND, parent_id: String },
    PickSlotIcon { owner: HWND, slot_id: String },
    PickExemptExe { owner: HWND },
    AddExemptManual { owner: HWND },
    OpenConfigDir { owner: HWND, dir: PathBuf },
    BackupConfig { owner: HWND },
    ResetDefaults { owner: HWND },
    ClearRecommendationHistory { owner: HWND },
    PickStackyConfig { owner: HWND },
    OpenFolderPath { owner: HWND, path: PathBuf },
    PickQuickSearchExtraRoot { owner: HWND },
    PickQuickSearchIndexDir { owner: HWND },
    ResetQuickSearchIndexDir,
    PickFileButlerDataDir { owner: HWND },
    PickFileButlerExe { owner: HWND },
    TestOpenFileButlerSearch,
    CheckForUpdate,
}

#[derive(Debug, Clone)]
struct HitZone {
    rect: D2D_RECT_F,
    action: WidgetAction,
}

struct Palette {
    bg: D2D1_COLOR_F,
    sidebar: D2D1_COLOR_F,
    card: D2D1_COLOR_F,
    card_hover: D2D1_COLOR_F,
    stage: D2D1_COLOR_F,
    surface_subtle: D2D1_COLOR_F,
    border: D2D1_COLOR_F,
    border_strong: D2D1_COLOR_F,
    divider: D2D1_COLOR_F,
    text: D2D1_COLOR_F,
    muted: D2D1_COLOR_F,
    disabled_text: D2D1_COLOR_F,
    accent_ui: D2D1_COLOR_F,
    accent_soft: D2D1_COLOR_F,
    pill_thumb: D2D1_COLOR_F,
    danger: D2D1_COLOR_F,
    on_accent: D2D1_COLOR_F,
    ok_dot: D2D1_COLOR_F,
}

impl Palette {
    /// 真实原生克制色板：
    /// - 深色：纯中性炭黑（#171718 底 + #232326 卡片 + #0A84FF 系统蓝），零偏青偏蓝、零光斑；
    /// - 亮色：柔雾暖纸（#ECEBE6 底 + #F6F5F1 纸白卡片 + #0071E3 系统蓝），不刺眼、不发灰。
    fn for_dark(is_dark: bool) -> Self {
        if is_dark {
            Self {
                bg: rgba(0.090, 0.090, 0.094, 1.0),          // #171718
                sidebar: rgba(0.110, 0.110, 0.118, 1.0),     // #1C1C1E
                card: rgba(0.137, 0.137, 0.149, 1.0),        // #232326
                card_hover: rgba(0.173, 0.173, 0.188, 1.0),  // #2C2C30
                stage: rgba(0.106, 0.106, 0.114, 1.0),       // #1B1B1D
                surface_subtle: rgba(0.098, 0.098, 0.106, 1.0),
                border: rgba(1.0, 1.0, 1.0, 0.085),
                border_strong: rgba(1.0, 1.0, 1.0, 0.22),
                divider: rgba(1.0, 1.0, 1.0, 0.060),
                text: rgba(0.945, 0.945, 0.953, 1.0),        // #F1F1F3
                muted: rgba(0.557, 0.557, 0.576, 1.0),       // #8E8E93
                disabled_text: rgba(0.557, 0.557, 0.576, 0.42),
                accent_ui: rgba(0.039, 0.518, 1.0, 1.0),     // #0A84FF
                accent_soft: rgba(1.0, 1.0, 1.0, 0.08),
                pill_thumb: rgba(0.200, 0.200, 0.216, 1.0),  // #333337
                danger: rgba(1.0, 0.271, 0.227, 1.0),        // #FF453A
                on_accent: rgba(1.0, 1.0, 1.0, 1.0),
                ok_dot: rgba(0.188, 0.820, 0.345, 1.0),
            }
        } else {
            Self {
                bg: rgba(0.925, 0.922, 0.902, 1.0),          // #ECEBE6 柔雾羊皮纸底，彻底不刺眼
                sidebar: rgba(0.898, 0.894, 0.871, 1.0),     // #E5E4DE 柔和侧栏
                card: rgba(0.965, 0.961, 0.945, 1.0),        // #F6F5F1 无光纸白卡片（告别刺眼纯白）
                card_hover: rgba(0.937, 0.933, 0.914, 1.0),  // #EFEEE9
                stage: rgba(0.918, 0.914, 0.890, 1.0),       // #EAE9E3
                surface_subtle: rgba(0.894, 0.890, 0.867, 1.0),
                border: rgba(0.114, 0.114, 0.106, 0.095),
                border_strong: rgba(0.114, 0.114, 0.106, 0.22),
                divider: rgba(0.114, 0.114, 0.106, 0.065),
                text: rgba(0.114, 0.114, 0.106, 1.0),        // #1D1D1B 印刷级墨黑
                muted: rgba(0.408, 0.404, 0.384, 1.0),       // #686762
                disabled_text: rgba(0.408, 0.404, 0.384, 0.45),
                accent_ui: rgba(0.0, 0.443, 0.890, 1.0),     // #0071E3 克制系统蓝
                accent_soft: rgba(0.114, 0.114, 0.106, 0.065),
                pill_thumb: rgba(0.976, 0.973, 0.961, 1.0),
                danger: rgba(0.788, 0.216, 0.173, 1.0),
                on_accent: rgba(1.0, 1.0, 1.0, 1.0),
                ok_dot: rgba(0.157, 0.655, 0.271, 1.0),
            }
        }
    }
}

#[inline]
fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

pub struct SettingsContext {
    pub config: Arc<Mutex<AppConfig>>,
    pub config_path: PathBuf,
    pub hook: Arc<HookController>,
    pub on_config_changed: Box<dyn Fn() + 'static>,
    pub on_pause_changed: Box<dyn Fn(bool) + 'static>,
    pub on_open_search: Arc<dyn Fn() + 'static>,
    pub on_check_update: Arc<dyn Fn() + 'static>,
}

struct SettingsResources {
    d2d_factory: ID2D1Factory,
    fmt_title: IDWriteTextFormat,
    fmt_section: IDWriteTextFormat,
    fmt_body: IDWriteTextFormat,
    fmt_small: IDWriteTextFormat,
    fmt_btn: IDWriteTextFormat,
}

impl SettingsResources {
    fn create() -> Result<Self, String> {
        unsafe {
            let d2d_factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    .map_err(|e| format!("初始化设置窗 D2D 失败: {e}"))?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("初始化设置窗 DWrite 失败: {e}"))?;

            let mk_fmt = |size: f32, weight, halign, ellipsis: bool| -> Result<IDWriteTextFormat, String> {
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
                let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                if ellipsis {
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

            let fmt_title = mk_fmt(17.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
            let fmt_section =
                mk_fmt(12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
            let fmt_body = mk_fmt(12.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
            let fmt_small = mk_fmt(11.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
            let fmt_btn = mk_fmt(11.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER, true)?;

            Ok(Self {
                d2d_factory,
                fmt_title,
                fmt_section,
                fmt_body,
                fmt_small,
                fmt_btn,
            })
        }
    }
}

struct SettingsHost {
    hwnd: HWND,
    ctx: SettingsContext,
    res: Option<SettingsResources>,
    rt: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,

    tab: SettingsTab,
    recording_hotkey: bool,
    recording_wake_slot_id: Option<String>,
    paused_before_recording: Option<bool>,
    status_hint: String,
    scroll_y: f32,
    trigger_scroll_y: f32,
    appearance_scroll_y: f32,
    exempt_scroll_y: f32,
    running_scroll_y: f32,
    modules_scroll_y: f32,
    stacky_status: Option<StackyStatusSummary>,
    stacky_preview_slots: Vec<RingSlot>,
    filebutler_status: Option<FileButlerStatusSummary>,
    quick_search_status: Option<QuickSearchStatusSummary>,
    selected_exempt_exe: Option<String>,
    running_apps: Vec<(String, String)>,
    selected_slot_id: Option<String>,
    selected_parent_id: Option<String>,
    expanded_parents: std::collections::HashSet<String>,
    hover_pos: (f32, f32),
    hits: Vec<HitZone>,
}

thread_local! {
    static SETTINGS_HOST: RefCell<Option<SettingsHost>> = const { RefCell::new(None) };
}

/// 仅注册上下文，不阻塞主线程启动；Direct2D/DirectWrite 推迟至首次打开设置窗时惰性初始化。
pub fn init_settings_host(ctx: SettingsContext) -> Result<(), String> {
    let host = SettingsHost {
        hwnd: HWND::default(),
        ctx,
        res: None,
        rt: None,
        brush: None,
        tab: SettingsTab::Appearance,
        recording_hotkey: false,
        recording_wake_slot_id: None,
        paused_before_recording: None,
        status_hint: String::new(),
        scroll_y: 0.0,
        trigger_scroll_y: 0.0,
        appearance_scroll_y: 0.0,
        exempt_scroll_y: 0.0,
        running_scroll_y: 0.0,
        modules_scroll_y: 0.0,
        stacky_status: None,
        stacky_preview_slots: Vec::new(),
        filebutler_status: None,
        quick_search_status: None,
        selected_exempt_exe: None,
        running_apps: Vec::new(),
        selected_slot_id: None,
        selected_parent_id: None,
        expanded_parents: std::collections::HashSet::new(),
        hover_pos: (-1.0, -1.0),
        hits: Vec::new(),
    };

    SETTINGS_HOST.with(|cell| {
        *cell.borrow_mut() = Some(host);
    });
    Ok(())
}

pub fn open_settings_window() {
    SETTINGS_HOST.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(host) = borrow.as_mut() else {
            return;
        };
        if host.ensure_resources().is_err() {
            return;
        }
        host.refresh_stacky_cache();
        host.refresh_filebutler_cache();
        if !host.hwnd.0.is_null() {
            unsafe {
                let _ = ShowWindow(host.hwnd, SW_RESTORE);
                let _ = ShowWindow(host.hwnd, SW_SHOW);
                let _ = SetForegroundWindow(host.hwnd);
                let _ = InvalidateRect(host.hwnd, None, false);
            }
            return;
        }
        if host.create_hwnd().is_ok() {
            host.apply_dwm_style();
            unsafe {
                let _ = ShowWindow(host.hwnd, SW_SHOW);
                let _ = SetForegroundWindow(host.hwnd);
                let _ = InvalidateRect(host.hwnd, None, false);
            }
        }
    });
}

pub fn destroy_settings_window() {
    SETTINGS_HWND_RAW.store(0, Ordering::Release);
    SETTINGS_HOST.with(|cell| {
        if let Some(mut host) = cell.borrow_mut().take() {
            host.stop_recording();
            if !host.hwnd.0.is_null() {
                unsafe {
                    let _ = DestroyWindow(host.hwnd);
                }
            }
        }
    });
}

pub fn refresh_settings_window() {
    SETTINGS_HOST.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(host) = guard.as_mut() {
                host.refresh_stacky_cache();
                host.refresh_filebutler_cache();
                host.request_paint();
            }
        }
    });
}

/// 若设置窗正处于热键录制态，先取消录制并恢复录制前的真实暂停状态，避免托盘菜单读到临时暂停态。
pub fn cancel_settings_recording_if_active() {
    SETTINGS_HOST.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(host) = guard.as_mut() {
                if host.is_recording_any() {
                    host.stop_recording();
                    host.status_hint = if host.ctx.hook.is_paused() {
                        "已取消热键录制（保持暂停监听状态）".to_string()
                    } else {
                        "已取消热键录制并恢复监听".to_string()
                    };
                    host.request_paint();
                }
            }
        }
    });
}

impl SettingsHost {
    fn ensure_resources(&mut self) -> Result<(), String> {
        if self.res.is_none() {
            self.res = Some(SettingsResources::create()?);
        }
        Ok(())
    }

    fn fmt_title(&self) -> IDWriteTextFormat {
        self.res.as_ref().expect("settings resources initialized").fmt_title.clone()
    }

    fn fmt_section(&self) -> IDWriteTextFormat {
        self.res.as_ref().expect("settings resources initialized").fmt_section.clone()
    }

    fn fmt_body(&self) -> IDWriteTextFormat {
        self.res.as_ref().expect("settings resources initialized").fmt_body.clone()
    }

    fn fmt_small(&self) -> IDWriteTextFormat {
        self.res.as_ref().expect("settings resources initialized").fmt_small.clone()
    }

    fn fmt_btn(&self) -> IDWriteTextFormat {
        self.res.as_ref().expect("settings resources initialized").fmt_btn.clone()
    }

    fn scale(&self) -> f32 {
        if self.hwnd.0.is_null() {
            return 1.0;
        }
        let dpi = unsafe { GetDpiForWindow(self.hwnd) };
        if dpi > 0 {
            dpi as f32 / 96.0
        } else {
            1.0
        }
    }

    fn create_hwnd(&mut self) -> Result<(), String> {
        unsafe {
            let hinstance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
            let class_name: PCWSTR = w!("OneRingSettingsWnd");
            let hicon = LoadIconW(hinstance, PCWSTR(1 as *const u16))
                .or_else(|_| LoadIconW(None, IDI_APPLICATION))
                .unwrap_or_default();
            let hcursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(settings_wnd_proc),
                hInstance: hinstance.into(),
                hIcon: hicon,
                hCursor: hcursor,
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let hwnd = CreateWindowExW(
                Default::default(),
                class_name,
                w!("OneRing 设置"),
                style,
                160,
                120,
                WIN_BASE_W as i32,
                WIN_BASE_H as i32,
                None,
                None,
                hinstance,
                None,
            )
            .map_err(|e| format!("创建设置窗口失败: {e}"))?;
            self.hwnd = hwnd;
            SETTINGS_HWND_RAW.store(hwnd.0 as isize, Ordering::Release);
            let dpi = GetDpiForWindow(hwnd).max(96);
            let sc = dpi as f32 / 96.0;
            let mut wr = RECT {
                left: 0,
                top: 0,
                right: (WIN_BASE_W * sc).round() as i32,
                bottom: (WIN_BASE_H * sc).round() as i32,
            };
            let _ = AdjustWindowRectExForDpi(&mut wr, style, false, Default::default(), dpi);
            let w_px = (wr.right - wr.left).max(1);
            let h_px = (wr.bottom - wr.top).max(1);
            let _ = SetWindowPos(hwnd, None, 0, 0, w_px, h_px, SWP_NOMOVE);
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
        unsafe {
            let dark_val: u32 = if is_dark { 1 } else { 0 };
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(DWMWA_USE_IMMERSIVE_DARK_MODE),
                &dark_val as *const u32 as *const c_void,
                size_of::<u32>() as u32,
            );
            let round = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(DWMWA_WINDOW_CORNER_PREFERENCE),
                &round as *const u32 as *const c_void,
                size_of::<u32>() as u32,
            );
        }
    }

    fn is_recording_any(&self) -> bool {
        self.recording_hotkey || self.recording_wake_slot_id.is_some()
    }

    fn begin_recording_pause(&mut self) {
        if self.paused_before_recording.is_none() {
            self.paused_before_recording = Some(self.ctx.hook.is_paused());
        }
        self.ctx.hook.set_paused(true);
    }

    fn stop_recording(&mut self) {
        if self.recording_hotkey || self.recording_wake_slot_id.is_some() {
            self.recording_hotkey = false;
            self.recording_wake_slot_id = None;
            let restore_paused = self.paused_before_recording.take().unwrap_or(false);
            self.ctx.hook.set_paused(restore_paused);
        }
    }

    fn save_and_notify(&mut self) {
        let snap = {
            let mut cfg = self.ctx.config.lock();
            cfg.normalize();
            cfg.clone()
        };
        if let Err(e) = save_config_atomic(&self.ctx.config_path, &snap) {
            self.status_hint = format!("保存失败: {e}");
        }
        self.refresh_stacky_cache();
        self.ctx.hook.update_config(snap.trigger.clone());
        self.apply_dwm_style();
        (self.ctx.on_config_changed)();
        self.request_paint();
    }

    fn refresh_stacky_cache(&mut self) {
        let cfg = self.ctx.config.lock().clone();
        if cfg.slot_source == SlotSourceMode::Stacky {
            let eff = resolve_effective_slots(&cfg);
            self.stacky_preview_slots = eff.slots;
            self.stacky_status = eff.stacky_summary;
        } else {
            self.stacky_preview_slots.clear();
            self.stacky_status = Some(probe_stacky_status(&cfg.stacky));
        }
    }

    fn refresh_filebutler_cache(&mut self) {
        let (data_dir, exe_path, quick_cfg) = {
            let cfg = self.ctx.config.lock();
            (
                cfg.filebutler.data_dir.clone(),
                cfg.filebutler.exe_path.clone(),
                cfg.quick_search.clone(),
            )
        };
        self.filebutler_status = Some(probe_filebutler_status(
            data_dir.as_deref(),
            exe_path.as_deref(),
        ));
        self.quick_search_status = Some(current_quick_search_status(&quick_cfg));
    }

    fn mark_quick_scanning(&mut self) {
        if let Some(ref mut st) = self.quick_search_status {
            st.scanning = true;
            st.error = None;
        } else {
            let mut st = current_quick_search_status(&self.ctx.config.lock().quick_search);
            st.scanning = true;
            st.error = None;
            self.quick_search_status = Some(st);
        }
    }

    fn effective_search_engine(&self, mode: SearchEngineMode) -> EffectiveSearchEngine {
        let fb_exists = self
            .filebutler_status
            .as_ref()
            .is_some_and(|s| s.db_exists);
        resolve_effective_engine(mode, fb_exists)
    }

    fn request_paint(&self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = InvalidateRect(self.hwnd, None, false);
            }
        }
    }

    fn ensure_rt(&mut self) -> Option<(ID2D1HwndRenderTarget, ID2D1SolidColorBrush)> {
        if let (Some(rt), Some(brush)) = (&self.rt, &self.brush) {
            return Some((rt.clone(), brush.clone()));
        }
        if self.ensure_resources().is_err() {
            return None;
        }
        let d2d_factory = self.res.as_ref()?.d2d_factory.clone();
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let w_px = (rc.right - rc.left).max(1) as u32;
        let h_px = (rc.bottom - rc.top).max(1) as u32;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: windows::Win32::Graphics::Direct2D::Common::D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: self.hwnd,
            pixelSize: D2D_SIZE_U {
                width: w_px,
                height: h_px,
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        unsafe {
            let rt = d2d_factory
                .CreateHwndRenderTarget(&props, &hwnd_props)
                .ok()?;
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
            let brush = rt.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None).ok()?;
            self.rt = Some(rt.clone());
            self.brush = Some(brush.clone());
            Some((rt, brush))
        }
    }

    fn is_stacky_ready(&self) -> bool {
        self.stacky_status
            .as_ref()
            .is_some_and(|s| s.error.is_none())
    }

    fn is_filebutler_ready(&self) -> bool {
        self.filebutler_status
            .as_ref()
            .is_some_and(|s| s.error.is_none() && s.db_exists)
    }

    fn paint(&mut self) {
        let Some((rt, brush)) = self.ensure_rt() else {
            return;
        };
        let sc = self.scale();
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let log_w = (rc.right - rc.left).max(1) as f32 / sc;
        let log_h = (rc.bottom - rc.top).max(1) as f32 / sc;

        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(self.hwnd, &mut ps);
            let rt_base: &ID2D1RenderTarget = &rt;
            let res = self.paint_to_rt(rt_base, &brush, log_w, log_h, sc);
            let _ = EndPaint(self.hwnd, &ps);
            if res.is_err() {
                self.rt = None;
                self.brush = None;
            }
        }
    }

    unsafe fn paint_to_rt(
        &mut self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        log_w: f32,
        log_h: f32,
        sc: f32,
    ) -> windows::core::Result<()> {
        let cfg = self.ctx.config.lock().clone();
        let is_dark = resolve_is_dark(&cfg.appearance.theme);
        let pal = Palette::for_dark(is_dark);
        self.hits.clear();

        rt.BeginDraw();
        rt.SetTransform(&Matrix3x2 {
            M11: sc,
            M12: 0.0,
            M21: 0.0,
            M22: sc,
            M31: 0.0,
            M32: 0.0,
        });
        rt.Clear(Some(&pal.bg));

        // 侧栏
        brush.SetColor(&pal.sidebar);
        rt.FillRectangle(
            &D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: SIDEBAR_W,
                bottom: log_h,
            },
            brush,
        );
        brush.SetColor(&pal.border);
        rt.DrawLine(
            windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F { x: SIDEBAR_W, y: 0.0 },
            windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F { x: SIDEBAR_W, y: log_h },
            brush,
            1.0,
            None,
        );

        // 侧栏顶部：OneRing 极简双环矢量徽标 + 名称
        let logo_cx = 29.0;
        let logo_cy = 31.0;
        brush.SetColor(&pal.text);
        rt.DrawEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: logo_cx, y: logo_cy },
                radiusX: 8.5,
                radiusY: 8.5,
            },
            brush,
            1.7,
            None,
        );
        brush.SetColor(&pal.muted);
        rt.DrawEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: logo_cx, y: logo_cy },
                radiusX: 3.8,
                radiusY: 3.8,
            },
            brush,
            1.3,
            None,
        );
        brush.SetColor(&pal.text);
        rt.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: logo_cx, y: logo_cy },
                radiusX: 1.4,
                radiusY: 1.4,
            },
            brush,
        );
        self.draw_text(rt, brush, "OneRing", &self.fmt_title(), D2D_RECT_F { left: 45.0, top: 18.0, right: SIDEBAR_W - 12.0, bottom: 44.0 }, pal.text);

        let navs = [
            (SettingsTab::Appearance, "外观与形态"),
            (SettingsTab::Trigger, "常规与触发"),
            (SettingsTab::Exempt, "黑白名单"),
            (SettingsTab::Slots, "槽位与分组"),
            (SettingsTab::Modules, "数据源与扩展"),
        ];
        for (i, (tab, title)) in navs.iter().enumerate() {
            let y = 66.0 + i as f32 * 38.0;
            let r = D2D_RECT_F {
                left: 12.0,
                top: y,
                right: SIDEBAR_W - 12.0,
                bottom: y + 32.0,
            };
            let active = self.tab == *tab;
            let hovered = pt_in_rect(self.hover_pos, r);
            if active {
                let rr = D2D1_ROUNDED_RECT { rect: r, radiusX: 7.0, radiusY: 7.0 };
                brush.SetColor(&pal.card);
                rt.FillRoundedRectangle(&rr, brush);
                brush.SetColor(&pal.border);
                rt.DrawRoundedRectangle(&rr, brush, 1.0, None);
            } else if hovered {
                brush.SetColor(&pal.card_hover);
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: r, radiusX: 7.0, radiusY: 7.0 },
                    brush,
                );
            }
            let nav_fmt = if active { self.fmt_section() } else { self.fmt_body() };
            self.draw_text(
                rt,
                brush,
                title,
                &nav_fmt,
                D2D_RECT_F { left: r.left + 12.0, top: r.top, right: r.right - 8.0, bottom: r.bottom },
                if active { pal.text } else { pal.muted },
            );
            self.hits.push(HitZone { rect: r, action: WidgetAction::SwitchTab(*tab) });
        }

        // 侧栏底部保留检查更新按钮与版本号
        let r_update = D2D_RECT_F {
            left: 14.0,
            top: log_h - 62.0,
            right: SIDEBAR_W - 14.0,
            bottom: log_h - 36.0,
        };
        self.draw_button(rt, brush, &pal, r_update, "检查更新", false, false);
        self.hits.push(HitZone {
            rect: r_update,
            action: WidgetAction::CheckForUpdate,
        });
        self.draw_text(
            rt,
            brush,
            concat!("OneRing ", env!("CARGO_PKG_VERSION")),
            &self.fmt_small(),
            D2D_RECT_F { left: 18.0, top: log_h - 30.0, right: SIDEBAR_W - 14.0, bottom: log_h - 10.0 },
            pal.muted,
        );

        // 内容区（右侧留 12px 给细滚动条指示器）
        let cx = SIDEBAR_W + 26.0;
        let cw = (log_w - SIDEBAR_W - 56.0).max(200.0);
        match self.tab {
            SettingsTab::Trigger => self.draw_tab_trigger(rt, brush, &pal, &cfg, cx, cw, log_h),
            SettingsTab::Exempt => self.draw_tab_exempt(rt, brush, &pal, &cfg, cx, cw, log_h),
            SettingsTab::Appearance => self.draw_tab_appearance(rt, brush, &pal, &cfg, cx, cw, log_h),
            SettingsTab::Slots => self.draw_tab_slots(rt, brush, &pal, &cfg, cx, cw, log_h),
            SettingsTab::Modules => self.draw_tab_modules(rt, brush, &pal, &cfg, cx, cw, log_h),
        }

        // 底部提示栏（仅覆盖内容区底部，不侵入侧边栏）
        if !self.status_hint.is_empty() {
            self.draw_text(
                rt,
                brush,
                &self.status_hint,
                &self.fmt_small(),
                D2D_RECT_F {
                    left: cx,
                    top: log_h - 28.0,
                    right: log_w - 18.0,
                    bottom: log_h - 8.0,
                },
                pal.muted,
            );
        }

        rt.EndDraw(None, None)
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_tab_trigger(
        &mut self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        cfg: &AppConfig,
        x: f32,
        w: f32,
        log_h: f32,
    ) {
        self.draw_text(rt, brush, "常规与触发", &self.fmt_title(), D2D_RECT_F { left: x, top: 18.0, right: x + w, bottom: 44.0 }, pal.text);

        let view_top = 52.0;
        let view_bottom = (log_h - 34.0).max(view_top + 120.0);
        let content_h = 708.0;
        let max_scroll = (content_h - (view_bottom - view_top)).max(0.0);
        self.trigger_scroll_y = self.trigger_scroll_y.clamp(0.0, max_scroll);
        let sy = -self.trigger_scroll_y;
        let hits_start = self.hits.len();

        let clip_rc = D2D_RECT_F { left: x - 2.0, top: view_top, right: x + w + 2.0, bottom: view_bottom };
        rt.PushAxisAlignedClip(&clip_rc, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

        let mut y = view_top + 4.0 + sy;

        // 组 1：呼出方式（大分组卡）
        self.draw_section_title(rt, brush, pal, x, y, w, "呼出方式");
        y += 22.0;
        let g1_h = 204.0;
        self.draw_card(rt, brush, pal, D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + g1_h });

        // 行 1.1：触发方式分段控制
        let kinds = [
            ("快捷键", WidgetAction::SetTriggerKind(TriggerKind::Hotkey)),
            ("侧键 X1", WidgetAction::SetTriggerKind(TriggerKind::XButton1)),
            ("侧键 X2", WidgetAction::SetTriggerKind(TriggerKind::XButton2)),
            ("中键", WidgetAction::SetTriggerKind(TriggerKind::Middle)),
            ("长按右键", WidgetAction::SetTriggerKind(TriggerKind::RightLongPress)),
        ];
        let kind_idx = match cfg.trigger.kind {
            TriggerKind::Hotkey => 0,
            TriggerKind::XButton1 => 1,
            TriggerKind::XButton2 => 2,
            TriggerKind::Middle => 3,
            TriggerKind::RightLongPress => 4,
        };
        self.draw_text(rt, brush, "触发方式", &self.fmt_body(), D2D_RECT_F { left: x + 16.0, top: y + 8.0, right: x + 120.0, bottom: y + 44.0 }, pal.text);
        self.draw_segmented_control(
            rt,
            brush,
            pal,
            D2D_RECT_F { left: x + 124.0, top: y + 10.0, right: x + w - 16.0, bottom: y + 42.0 },
            &kinds,
            kind_idx,
        );
        self.draw_group_divider(rt, brush, pal, x + 16.0, y + 52.0, w - 32.0);

        // 行 1.2：呼出热键
        let r2_y = y + 52.0;
        self.draw_text(rt, brush, "呼出热键", &self.fmt_body(), D2D_RECT_F { left: x + 16.0, top: r2_y + 4.0, right: x + w - 170.0, bottom: r2_y + 28.0 }, pal.text);
        self.draw_text(rt, brush, "支持修饰键组合或独立功能键 F1–F12", &self.fmt_small(), D2D_RECT_F { left: x + 16.0, top: r2_y + 26.0, right: x + w - 170.0, bottom: r2_y + 46.0 }, pal.muted);
        let rec_r = D2D_RECT_F { left: x + w - 150.0, top: r2_y + 10.0, right: x + w - 16.0, bottom: r2_y + 40.0 };
        let rec_label = if self.recording_hotkey {
            "请按下热键…".to_string()
        } else {
            cfg.trigger.hotkey.display.clone()
        };
        self.draw_button(rt, brush, pal, rec_r, &rec_label, self.recording_hotkey, false);
        self.hits.push(HitZone { rect: rec_r, action: WidgetAction::ToggleRecordHotkey });
        self.draw_group_divider(rt, brush, pal, x + 16.0, r2_y + 52.0, w - 32.0);

        // 行 1.3：呼出模式
        let r3_y = r2_y + 52.0;
        self.draw_text(rt, brush, "呼出模式", &self.fmt_body(), D2D_RECT_F { left: x + 16.0, top: r3_y + 6.0, right: x + w - 224.0, bottom: r3_y + 44.0 }, pal.text);
        let modes = [
            ("按住呼出", WidgetAction::SetTriggerMode(TriggerMode::Hold)),
            ("常驻切换", WidgetAction::SetTriggerMode(TriggerMode::Toggle)),
        ];
        self.draw_segmented_control(
            rt,
            brush,
            pal,
            D2D_RECT_F { left: x + w - 210.0, top: r3_y + 9.0, right: x + w - 16.0, bottom: r3_y + 41.0 },
            &modes,
            if cfg.trigger.mode == TriggerMode::Hold { 0 } else { 1 },
        );
        self.draw_group_divider(rt, brush, pal, x + 16.0, r3_y + 50.0, w - 32.0);

        // 行 1.4：长按右键阈值
        let r4_y = r3_y + 50.0;
        self.draw_grouped_stepper_row(
            rt,
            brush,
            pal,
            x,
            r4_y,
            w,
            50.0,
            "长按右键触发阈值",
            &format!("{} ms", cfg.trigger.long_press_ms),
            WidgetAction::AdjustLongPress(-20),
            WidgetAction::AdjustLongPress(20),
        );

        y += g1_h + 18.0;

        // 组 2：行为与系统（5 项开关 + 1 行推荐数据源，合入同一分组大卡）
        self.draw_section_title(rt, brush, pal, x, y, w, "行为与系统");
        y += 22.0;
        let g2_h = 288.0;
        self.draw_card(rt, brush, pal, D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + g2_h });
        let is_paused = self
            .paused_before_recording
            .unwrap_or_else(|| self.ctx.hook.is_paused());
        let toggles: [(&str, bool, WidgetAction); 5] = [
            ("全屏应用自动放行热键与鼠标触发", cfg.trigger.exempt_fullscreen, WidgetAction::ToggleExemptFullscreen),
            ("点击轮盘外部空白处自动关闭", cfg.trigger.click_outside_to_close, WidgetAction::ToggleClickOutsideToClose),
            ("开机自动启动 OneRing", is_autostart_enabled(), WidgetAction::ToggleAutostart),
            ("暂停全局热键与鼠标监听", is_paused, WidgetAction::TogglePauseHook),
            ("启用圆心「此刻建议」智能推荐", cfg.recommendation.enabled, WidgetAction::ToggleRecommendationEnabled),
        ];
        for (i, (lbl, on, act)) in toggles.into_iter().enumerate() {
            let ry = y + i as f32 * 48.0;
            self.draw_grouped_toggle_row(rt, brush, pal, x, ry, w, 48.0, lbl, on, act);
            self.draw_group_divider(rt, brush, pal, x + 16.0, ry + 48.0, w - 32.0);
        }
        let rec_src_y = y + 240.0;
        let rec_on = cfg.recommendation.enabled;
        let stacky_ready = self.is_stacky_ready();
        self.draw_text(
            rt,
            brush,
            "推荐数据源",
            &self.fmt_body(),
            D2D_RECT_F { left: x + 16.0, top: rec_src_y + 4.0, right: x + w - 318.0, bottom: rec_src_y + 44.0 },
            if rec_on { pal.text } else { pal.disabled_text },
        );
        let rec_sources = [
            ("自动融合", WidgetAction::SetRecommendationSource(RecommendationSourceMode::Auto), rec_on),
            ("仅 OneRing", WidgetAction::SetRecommendationSource(RecommendationSourceMode::LocalOnly), rec_on),
            (
                "仅 Stacky",
                WidgetAction::SetRecommendationSource(RecommendationSourceMode::StackyOnly),
                rec_on && stacky_ready,
            ),
        ];
        let rec_src_idx = match cfg.recommendation.source {
            RecommendationSourceMode::Auto => 0,
            RecommendationSourceMode::LocalOnly => 1,
            RecommendationSourceMode::StackyOnly => 2,
        };
        self.draw_segmented_control_with_disabled(
            rt,
            brush,
            pal,
            D2D_RECT_F { left: x + w - 310.0, top: rec_src_y + 8.0, right: x + w - 16.0, bottom: rec_src_y + 40.0 },
            &rec_sources,
            rec_src_idx,
        );

        y += g2_h + 18.0;

        // 组 3：数据与配置管理
        self.draw_section_title(rt, brush, pal, x, y, w, "数据与配置");
        y += 22.0;
        let data_h = 92.0;
        self.draw_card(rt, brush, pal, D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + data_h });
        let btn_y = y + 16.0;
        let open_dir_r = D2D_RECT_F { left: x + 16.0, top: btn_y, right: x + 132.0, bottom: btn_y + 32.0 };
        let backup_r = D2D_RECT_F { left: x + 142.0, top: btn_y, right: x + 246.0, bottom: btn_y + 32.0 };
        let clear_rec_r = D2D_RECT_F { left: x + 256.0, top: btn_y, right: x + 374.0, bottom: btn_y + 32.0 };
        let reset_r = D2D_RECT_F { left: x + w - 134.0, top: btn_y, right: x + w - 16.0, bottom: btn_y + 32.0 };
        self.draw_button(rt, brush, pal, open_dir_r, "打开配置目录", false, false);
        self.draw_button(rt, brush, pal, backup_r, "备份配置…", false, false);
        self.draw_button(rt, brush, pal, clear_rec_r, "清空推荐记录", false, false);
        self.draw_button(rt, brush, pal, reset_r, "恢复默认设置", false, true);
        self.hits.push(HitZone { rect: open_dir_r, action: WidgetAction::OpenConfigDir });
        self.hits.push(HitZone { rect: backup_r, action: WidgetAction::BackupConfig });
        self.hits.push(HitZone { rect: clear_rec_r, action: WidgetAction::ClearRecommendationHistory });
        self.hits.push(HitZone { rect: reset_r, action: WidgetAction::ResetAppearanceAndTrigger });
        self.draw_text(
            rt,
            brush,
            "恢复默认仅重置外观与触发参数，完整保留您的所有槽位与分组。",
            &self.fmt_small(),
            D2D_RECT_F { left: x + 16.0, top: y + 58.0, right: x + w - 16.0, bottom: y + 80.0 },
            pal.muted,
        );

        rt.PopAxisAlignedClip();
        self.draw_scrollbar(rt, brush, pal, x + w + 8.0, view_top, view_bottom, self.trigger_scroll_y, content_h);

        let mut kept = Vec::with_capacity(self.hits.len() - hits_start);
        for hz in self.hits.drain(hits_start..) {
            if let Some(clipped) = clip_rect_y(hz.rect, view_top, view_bottom) {
                kept.push(HitZone { rect: clipped, action: hz.action });
            }
        }
        self.hits.extend(kept);
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_tab_exempt(
        &mut self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        cfg: &AppConfig,
        x: f32,
        w: f32,
        log_h: f32,
    ) {
        self.draw_text(
            rt,
            brush,
            "应用黑白名单",
            &self.fmt_title(),
            D2D_RECT_F { left: x, top: 18.0, right: x + w, bottom: 48.0 },
            pal.text,
        );

        let is_white = cfg.trigger.exempt_mode.eq_ignore_ascii_case("white");

        // 生效模式卡片（分段控制）
        let mode_card = D2D_RECT_F { left: x, top: 56.0, right: x + w, bottom: 122.0 };
        self.draw_card(rt, brush, pal, mode_card);
        self.draw_text(
            rt,
            brush,
            "生效模式",
            &self.fmt_body(),
            D2D_RECT_F { left: x + 16.0, top: 62.0, right: x + 150.0, bottom: 92.0 },
            pal.text,
        );
        let exempt_modes = [
            ("黑名单（排除）", WidgetAction::SetExemptMode("black".to_string())),
            ("白名单（仅允许）", WidgetAction::SetExemptMode("white".to_string())),
        ];
        self.draw_segmented_control(
            rt,
            brush,
            pal,
            D2D_RECT_F { left: x + w - 252.0, top: 62.0, right: x + w - 16.0, bottom: 94.0 },
            &exempt_modes,
            if is_white { 1 } else { 0 },
        );
        let mode_desc = if is_white {
            "仅名单内的应用在前台时允许呼出 OneRing（空名单时将禁用全局呼出）。"
        } else {
            "名单内的应用在前台时不响应 OneRing 呼出（适合全屏游戏或专业软件）。"
        };
        self.draw_text(
            rt,
            brush,
            mode_desc,
            &self.fmt_small(),
            D2D_RECT_F { left: x + 16.0, top: 98.0, right: x + w - 16.0, bottom: 120.0 },
            pal.muted,
        );

        // 操作栏
        let by = 136.0;
        let mut bx = x;
        let actions: [(&str, f32, bool, WidgetAction); 5] = [
            ("选择程序…", 92.0, false, WidgetAction::PickExemptExeFromDialog),
            ("手动添加…", 92.0, false, WidgetAction::PromptExemptExeManual),
            ("移除选中", 80.0, true, WidgetAction::RemoveSelectedExempt),
            ("清空", 56.0, true, WidgetAction::ClearExemptList),
            ("刷新运行中", 92.0, false, WidgetAction::RefreshRunningApps),
        ];
        for (lbl, bw, danger, act) in actions {
            if bx + bw > x + w {
                break;
            }
            let r = D2D_RECT_F { left: bx, top: by, right: bx + bw, bottom: by + 32.0 };
            self.draw_button(rt, brush, pal, r, lbl, false, danger);
            self.hits.push(HitZone { rect: r, action: act });
            bx += bw + 8.0;
        }

        // 上半区：已配置名单
        let list_title = if is_white {
            format!("当前白名单（{} 项）", cfg.trigger.exempt_list.len())
        } else {
            format!("当前黑名单（{} 项）", cfg.trigger.exempt_list.len())
        };
        self.draw_text(
            rt,
            brush,
            &list_title,
            &self.fmt_section(),
            D2D_RECT_F { left: x, top: 180.0, right: x + w, bottom: 202.0 },
            pal.muted,
        );

        let exempt_top = 206.0;
        let exempt_bottom = 374.0;
        let exempt_card = D2D_RECT_F { left: x, top: exempt_top, right: x + w, bottom: exempt_bottom };
        self.draw_card(rt, brush, pal, exempt_card);

        let row_h = 30.0;
        if cfg.trigger.exempt_list.is_empty() {
            self.draw_text(
                rt,
                brush,
                "名单为空。可从下方运行中应用点击加入，或使用上方按钮选择/手动输入进程名。",
                &self.fmt_small(),
                D2D_RECT_F { left: x + 16.0, top: exempt_top + 10.0, right: x + w - 16.0, bottom: exempt_bottom - 10.0 },
                pal.muted,
            );
            self.exempt_scroll_y = 0.0;
        } else {
            let max_scroll = ((cfg.trigger.exempt_list.len() as f32 * row_h + 12.0) - (exempt_bottom - exempt_top)).max(0.0);
            self.exempt_scroll_y = self.exempt_scroll_y.clamp(0.0, max_scroll);
            rt.PushAxisAlignedClip(&exempt_card, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let mut y = exempt_top + 6.0 - self.exempt_scroll_y;
            for exe in &cfg.trigger.exempt_list {
                if y + row_h >= exempt_top - 4.0 && y <= exempt_bottom + 4.0 {
                    let rr = D2D_RECT_F { left: x + 8.0, top: y, right: x + w - 8.0, bottom: y + row_h - 3.0 };
                    let selected = self.selected_exempt_exe.as_deref() == Some(exe.as_str());
                    if selected || pt_in_rect(self.hover_pos, rr) {
                        brush.SetColor(&if selected { pal.accent_soft } else { pal.card_hover });
                        rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: rr, radiusX: 6.0, radiusY: 6.0 }, brush);
                    }
                    let rm_r = D2D_RECT_F { left: rr.right - 52.0, top: rr.top + 3.0, right: rr.right - 6.0, bottom: rr.bottom - 3.0 };
                    self.draw_text(
                        rt,
                        brush,
                        exe,
                        &self.fmt_body(),
                        D2D_RECT_F { left: rr.left + 12.0, top: rr.top, right: rm_r.left - 8.0, bottom: rr.bottom },
                        pal.text,
                    );
                    self.draw_text(
                        rt,
                        brush,
                        "移除",
                        &self.fmt_small(),
                        rm_r,
                        pal.danger,
                    );
                    let sel_r = D2D_RECT_F { left: rr.left, top: rr.top, right: rm_r.left - 2.0, bottom: rr.bottom };
                    if let Some(clipped) = clip_rect_y(sel_r, exempt_top, exempt_bottom) {
                        self.hits.push(HitZone {
                            rect: clipped,
                            action: WidgetAction::SelectExemptItem(exe.clone()),
                        });
                    }
                    if let Some(clipped) = clip_rect_y(rm_r, exempt_top, exempt_bottom) {
                        self.hits.push(HitZone {
                            rect: clipped,
                            action: WidgetAction::RemoveExemptItem(exe.clone()),
                        });
                    }
                }
                y += row_h;
            }
            rt.PopAxisAlignedClip();
        }

        // 下半区：当前运行中的应用（点一下直接加入名单）
        let existing: std::collections::HashSet<&str> =
            cfg.trigger.exempt_list.iter().map(String::as_str).collect();
        let candidates: Vec<(String, String)> = self
            .running_apps
            .iter()
            .filter(|(exe, _)| !existing.contains(exe.as_str()))
            .cloned()
            .collect();

        self.draw_text(
            rt,
            brush,
            &format!("当前运行中的应用（点击快速加入，共 {} 个未添加）", candidates.len()),
            &self.fmt_section(),
            D2D_RECT_F { left: x, top: 386.0, right: x + w, bottom: 408.0 },
            pal.muted,
        );

        let run_top = 412.0;
        let run_bottom = (log_h - 42.0).max(run_top + 100.0);
        let run_card = D2D_RECT_F { left: x, top: run_top, right: x + w, bottom: run_bottom };
        self.draw_card(rt, brush, pal, run_card);

        if candidates.is_empty() {
            self.draw_text(
                rt,
                brush,
                "暂无未添加的运行中应用，可点击「刷新运行中」重新扫描。",
                &self.fmt_small(),
                D2D_RECT_F { left: x + 16.0, top: run_top + 10.0, right: x + w - 16.0, bottom: run_bottom - 10.0 },
                pal.muted,
            );
            self.running_scroll_y = 0.0;
        } else {
            let max_scroll = ((candidates.len() as f32 * row_h + 12.0) - (run_bottom - run_top)).max(0.0);
            self.running_scroll_y = self.running_scroll_y.clamp(0.0, max_scroll);
            rt.PushAxisAlignedClip(&run_card, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let mut y = run_top + 6.0 - self.running_scroll_y;
            for (exe, title) in &candidates {
                if y + row_h >= run_top - 4.0 && y <= run_bottom + 4.0 {
                    let rr = D2D_RECT_F { left: x + 8.0, top: y, right: x + w - 8.0, bottom: y + row_h - 3.0 };
                    if pt_in_rect(self.hover_pos, rr) {
                        brush.SetColor(&pal.card_hover);
                        rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: rr, radiusX: 6.0, radiusY: 6.0 }, brush);
                    }
                    let label = if title.is_empty() {
                        exe.clone()
                    } else {
                        format!("{exe}  —  {title}")
                    };
                    self.draw_text(
                        rt,
                        brush,
                        &label,
                        &self.fmt_small(),
                        D2D_RECT_F { left: rr.left + 12.0, top: rr.top, right: rr.right - 68.0, bottom: rr.bottom },
                        pal.text,
                    );
                    self.draw_text(
                        rt,
                        brush,
                        "+ 加入",
                        &self.fmt_small(),
                        D2D_RECT_F { left: rr.right - 62.0, top: rr.top, right: rr.right - 8.0, bottom: rr.bottom },
                        pal.muted,
                    );
                    if let Some(clipped) = clip_rect_y(rr, run_top, run_bottom) {
                        self.hits.push(HitZone {
                            rect: clipped,
                            action: WidgetAction::AddExemptExe(exe.clone()),
                        });
                    }
                }
                y += row_h;
            }
            rt.PopAxisAlignedClip();
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_tab_appearance(
        &mut self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        cfg: &AppConfig,
        x: f32,
        w: f32,
        log_h: f32,
    ) {
        self.draw_text(rt, brush, "外观与形态", &self.fmt_title(), D2D_RECT_F { left: x, top: 18.0, right: x + w, bottom: 44.0 }, pal.text);

        let view_top = 52.0;
        let view_bottom = (log_h - 34.0).max(view_top + 120.0);
        let content_h = 744.0;
        let max_scroll = (content_h - (view_bottom - view_top)).max(0.0);
        self.appearance_scroll_y = self.appearance_scroll_y.clamp(0.0, max_scroll);
        let sy = -self.appearance_scroll_y;
        let hits_start = self.hits.len();

        let clip_rc = D2D_RECT_F { left: x - 2.0, top: view_top, right: x + w + 2.0, bottom: view_bottom };
        rt.PushAxisAlignedClip(&clip_rc, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

        let mut y = view_top + 4.0 + sy;

        // 组 1：二级菜单形态（三联可视化几何预览卡）
        self.draw_section_title(rt, brush, pal, x, y, w, "二级菜单形态");
        y += 22.0;
        let picker_h = 158.0;
        self.draw_submenu_visual_picker(rt, brush, pal, cfg.appearance.submenu_style, x, y, w, picker_h);
        y += picker_h + 20.0;

        // 组 2：材质与色彩
        self.draw_section_title(rt, brush, pal, x, y, w, "材质与色彩");
        y += 22.0;
        let g2_h = 166.0;
        self.draw_card(rt, brush, pal, D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + g2_h });

        // 行 2.1：主题配色
        self.draw_text(rt, brush, "主题配色", &self.fmt_body(), D2D_RECT_F { left: x + 16.0, top: y + 6.0, right: x + 160.0, bottom: y + 44.0 }, pal.text);
        let themes = [
            ("亮色", WidgetAction::SetTheme(ThemeMode::Light)),
            ("暗色", WidgetAction::SetTheme(ThemeMode::Dark)),
            ("跟随系统", WidgetAction::SetTheme(ThemeMode::System)),
        ];
        let theme_idx = match cfg.appearance.theme {
            ThemeMode::Light => 0,
            ThemeMode::Dark => 1,
            ThemeMode::System => 2,
        };
        self.draw_segmented_control(
            rt,
            brush,
            pal,
            D2D_RECT_F { left: x + w - 244.0, top: y + 10.0, right: x + w - 16.0, bottom: y + 40.0 },
            &themes,
            theme_idx,
        );
        self.draw_group_divider(rt, brush, pal, x + 16.0, y + 50.0, w - 32.0);

        // 行 2.2：表面材质
        let r2_y = y + 50.0;
        self.draw_text(rt, brush, "表面材质", &self.fmt_body(), D2D_RECT_F { left: x + 16.0, top: r2_y + 7.0, right: x + w - 210.0, bottom: r2_y + 29.0 }, pal.text);
        self.draw_text(rt, brush, "液态玻璃将柔化呼出瞬间的桌面背景", &self.fmt_small(), D2D_RECT_F { left: x + 16.0, top: r2_y + 28.0, right: x + w - 210.0, bottom: r2_y + 48.0 }, pal.muted);
        let mats = [
            ("纸面", WidgetAction::SetGlassMode(false)),
            ("液态玻璃", WidgetAction::SetGlassMode(true)),
        ];
        self.draw_segmented_control(
            rt,
            brush,
            pal,
            D2D_RECT_F { left: x + w - 188.0, top: r2_y + 14.0, right: x + w - 16.0, bottom: r2_y + 44.0 },
            &mats,
            if cfg.appearance.glass_mode { 1 } else { 0 },
        );
        self.draw_group_divider(rt, brush, pal, x + 16.0, r2_y + 58.0, w - 32.0);

        // 行 2.3：中心图案
        let r3_y = r2_y + 58.0;
        let center_desc = format_center_image_display(cfg.appearance.center_image_path.as_deref());
        self.draw_text(rt, brush, "中心圆盘图案", &self.fmt_body(), D2D_RECT_F { left: x + 16.0, top: r3_y + 7.0, right: x + w - 210.0, bottom: r3_y + 29.0 }, pal.text);
        self.draw_text(rt, brush, &center_desc, &self.fmt_small(), D2D_RECT_F { left: x + 16.0, top: r3_y + 28.0, right: x + w - 210.0, bottom: r3_y + 48.0 }, pal.muted);
        let pick_r = D2D_RECT_F { left: x + w - 196.0, top: r3_y + 14.0, right: x + w - 110.0, bottom: r3_y + 42.0 };
        let reset_r = D2D_RECT_F { left: x + w - 102.0, top: r3_y + 14.0, right: x + w - 16.0, bottom: r3_y + 42.0 };
        self.draw_button(rt, brush, pal, pick_r, "选择图片", false, false);
        self.draw_button(rt, brush, pal, reset_r, "默认", cfg.appearance.center_image_path.is_none(), false);
        self.hits.push(HitZone { rect: pick_r, action: WidgetAction::PickCenterImage });
        self.hits.push(HitZone { rect: reset_r, action: WidgetAction::ResetCenterImage });

        y += g2_h + 20.0;

        // 组 3：比例与交互
        self.draw_section_title(rt, brush, pal, x, y, w, "比例与交互");
        y += 22.0;
        let g3_h = 294.0;
        self.draw_card(rt, brush, pal, D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + g3_h });
        self.draw_grouped_stepper_row(
            rt, brush, pal, x, y, w, 48.0,
            "内环半径",
            &format!("{} px", cfg.appearance.inner_radius),
            WidgetAction::AdjustInnerRadius(-6),
            WidgetAction::AdjustInnerRadius(6),
        );
        self.draw_group_divider(rt, brush, pal, x + 16.0, y + 48.0, w - 32.0);
        self.draw_grouped_stepper_row(
            rt, brush, pal, x, y + 48.0, w, 48.0,
            "内外环间距",
            &format!("{} px", cfg.appearance.outer_gap),
            WidgetAction::AdjustOuterGap(-4),
            WidgetAction::AdjustOuterGap(4),
        );
        self.draw_group_divider(rt, brush, pal, x + 16.0, y + 96.0, w - 32.0);
        self.draw_grouped_stepper_row(
            rt, brush, pal, x, y + 96.0, w, 48.0,
            "单页槽位上限",
            &format!("{} 个", cfg.appearance.slots_per_page),
            WidgetAction::AdjustSlotsPerPage(-1),
            WidgetAction::AdjustSlotsPerPage(1),
        );
        self.draw_group_divider(rt, brush, pal, x + 16.0, y + 144.0, w - 32.0);
        self.draw_grouped_toggle_row(
            rt, brush, pal, x, y + 144.0, w, 48.0,
            "滚轮整页翻页",
            cfg.appearance.scroll_by_page,
            WidgetAction::ToggleScrollByPage,
        );
        self.draw_group_divider(rt, brush, pal, x + 16.0, y + 192.0, w - 32.0);
        self.draw_grouped_toggle_row(
            rt, brush, pal, x, y + 192.0, w, 48.0,
            "悬停内环在圆心显示名称",
            cfg.appearance.show_hover_name,
            WidgetAction::ToggleShowHoverName,
        );
        self.draw_group_divider(rt, brush, pal, x + 16.0, y + 240.0, w - 32.0);

        // 合并行：窗口实时预览开关 + 小/中/大尺寸分段
        let pv_y = y + 240.0;
        self.draw_text(
            rt,
            brush,
            "窗口实时预览",
            &self.fmt_body(),
            D2D_RECT_F { left: x + 16.0, top: pv_y + 4.0, right: x + w - 230.0, bottom: pv_y + 50.0 },
            pal.text,
        );
        let presets = [
            ("小", WidgetAction::SetPreviewSize(220, 138)),
            ("中", WidgetAction::SetPreviewSize(280, 176)),
            ("大", WidgetAction::SetPreviewSize(340, 214)),
        ];
        let pv_idx = if cfg.appearance.preview_width <= 240 {
            0
        } else if cfg.appearance.preview_width >= 320 {
            2
        } else {
            1
        };
        self.draw_segmented_control(
            rt,
            brush,
            pal,
            D2D_RECT_F { left: x + w - 216.0, top: pv_y + 12.0, right: x + w - 68.0, bottom: pv_y + 40.0 },
            &presets,
            pv_idx,
        );
        let sw_hit = D2D_RECT_F { left: x + w - 60.0, top: pv_y + 8.0, right: x + w - 12.0, bottom: pv_y + 46.0 };
        self.draw_toggle_switch(rt, brush, pal, x + w - 16.0, pv_y + 27.0, cfg.appearance.preview_enabled);
        self.hits.push(HitZone { rect: sw_hit, action: WidgetAction::TogglePreviewEnabled });

        rt.PopAxisAlignedClip();
        self.draw_scrollbar(rt, brush, pal, x + w + 8.0, view_top, view_bottom, self.appearance_scroll_y, content_h);

        let mut kept = Vec::with_capacity(self.hits.len() - hits_start);
        for hz in self.hits.drain(hits_start..) {
            if let Some(clipped) = clip_rect_y(hz.rect, view_top, view_bottom) {
                kept.push(HitZone { rect: clipped, action: hz.action });
            }
        }
        self.hits.extend(kept);
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_submenu_visual_picker(
        &mut self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        current: SubmenuStyle,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    ) {
        let gap = 12.0;
        let card_w = ((w - gap * 2.0) / 3.0).max(120.0);
        let stage_h = 98.0;
        let items: [(SubmenuStyle, &str, &str); 3] = [
            (SubmenuStyle::SatelliteIsland, "侧翼浮岛", "悬停侧出列表，适合多窗口"),
            (SubmenuStyle::OrbitalArc, "同心外环", "紧贴主环弯曲展开，一体感强"),
            (SubmenuStyle::DrilldownArc, "退场弧形", "点击钻入聚焦，零邻项干扰"),
        ];

        for (i, (style, title, desc)) in items.iter().enumerate() {
            let cx = x + i as f32 * (card_w + gap);
            let cr = D2D_RECT_F { left: cx, top: y, right: cx + card_w, bottom: y + h };
            let active = current == *style;
            let hovered = pt_in_rect(self.hover_pos, cr);

            let rr = D2D1_ROUNDED_RECT { rect: cr, radiusX: 10.0, radiusY: 10.0 };
            brush.SetColor(&pal.card);
            rt.FillRoundedRectangle(&rr, brush);

            // 上半部几何预览舞台底色
            let sr = D2D_RECT_F { left: cx + 1.0, top: y + 1.0, right: cx + card_w - 1.0, bottom: y + stage_h };
            brush.SetColor(&pal.stage);
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT { rect: sr, radiusX: 9.0, radiusY: 9.0 },
                brush,
            );
            // 抹平舞台底角使其与下半卡自然衔接
            rt.FillRectangle(
                &D2D_RECT_F { left: sr.left, top: sr.bottom - 10.0, right: sr.right, bottom: sr.bottom },
                brush,
            );
            self.draw_group_divider(rt, brush, pal, cx + 1.0, y + stage_h, card_w - 2.0);

            // 居中绘制微型几何示意图
            let scx = cx + card_w * 0.5;
            let scy = y + stage_h * 0.5;
            match style {
                SubmenuStyle::SatelliteIsland => self.draw_mini_island(rt, brush, pal, scx, scy),
                SubmenuStyle::OrbitalArc => self.draw_mini_orbital(rt, brush, pal, scx, scy),
                SubmenuStyle::DrilldownArc => self.draw_mini_drilldown(rt, brush, pal, scx, scy),
            }

            // 右上角极简勾选圆徽
            let chk_x = cx + card_w - 17.0;
            let chk_y = y + 17.0;
            if active {
                brush.SetColor(&pal.accent_ui);
                rt.FillEllipse(
                    &D2D1_ELLIPSE { point: D2D_POINT_2F { x: chk_x, y: chk_y }, radiusX: 7.5, radiusY: 7.5 },
                    brush,
                );
                brush.SetColor(&pal.on_accent);
                rt.DrawLine(
                    D2D_POINT_2F { x: chk_x - 3.2, y: chk_y + 0.2 },
                    D2D_POINT_2F { x: chk_x - 0.8, y: chk_y + 2.7 },
                    brush,
                    1.6,
                    None,
                );
                rt.DrawLine(
                    D2D_POINT_2F { x: chk_x - 0.8, y: chk_y + 2.7 },
                    D2D_POINT_2F { x: chk_x + 3.6, y: chk_y - 2.4 },
                    brush,
                    1.6,
                    None,
                );
            } else {
                brush.SetColor(&pal.border_strong);
                rt.DrawEllipse(
                    &D2D1_ELLIPSE { point: D2D_POINT_2F { x: chk_x, y: chk_y }, radiusX: 7.0, radiusY: 7.0 },
                    brush,
                    1.0,
                    None,
                );
            }

            // 下半部标题与短说明
            self.draw_text(
                rt,
                brush,
                title,
                &self.fmt_section(),
                D2D_RECT_F { left: cx + 12.0, top: y + stage_h + 8.0, right: cx + card_w - 12.0, bottom: y + stage_h + 28.0 },
                pal.text,
            );
            self.draw_text(
                rt,
                brush,
                desc,
                &self.fmt_small(),
                D2D_RECT_F { left: cx + 12.0, top: y + stage_h + 29.0, right: cx + card_w - 12.0, bottom: y + h - 8.0 },
                pal.muted,
            );

            // 卡片外描边（选中态清晰 1.5px 系统蓝，悬停微强，默认极轻）
            brush.SetColor(&if active {
                pal.accent_ui
            } else if hovered {
                pal.border_strong
            } else {
                pal.border
            });
            rt.DrawRoundedRectangle(&rr, brush, if active { 1.6 } else { 1.0 }, None);

            self.hits.push(HitZone {
                rect: cr,
                action: WidgetAction::SetSubmenuStyle(*style),
            });
        }
    }

    unsafe fn draw_mini_island(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        cx: f32,
        cy: f32,
    ) {
        let rx = cx - 22.0;
        let ry = cy;
        let ring_fill = D2D1_COLOR_F { r: pal.text.r, g: pal.text.g, b: pal.text.b, a: 0.11 };
        brush.SetColor(&ring_fill);
        rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: rx, y: ry }, radiusX: 20.0, radiusY: 20.0 }, brush, 10.0, None);
        brush.SetColor(&pal.border_strong);
        rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: rx, y: ry }, radiusX: 25.0, radiusY: 25.0 }, brush, 0.8, None);
        rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: rx, y: ry }, radiusX: 15.0, radiusY: 15.0 }, brush, 0.8, None);
        brush.SetColor(&pal.text);
        rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: rx, y: ry }, radiusX: 5.5, radiusY: 5.5 }, brush);
        brush.SetColor(&pal.accent_ui);
        rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: rx + 20.0, y: ry }, radiusX: 3.3, radiusY: 3.3 }, brush);

        // 右侧浮岛面板
        let pr = D2D_RECT_F { left: cx + 10.0, top: cy - 23.0, right: cx + 52.0, bottom: cy + 23.0 };
        let prr = D2D1_ROUNDED_RECT { rect: pr, radiusX: 7.0, radiusY: 7.0 };
        brush.SetColor(&pal.card);
        rt.FillRoundedRectangle(&prr, brush);
        brush.SetColor(&pal.border_strong);
        rt.DrawRoundedRectangle(&prr, brush, 0.9, None);

        brush.SetColor(&pal.accent_ui);
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: pr.left + 6.0, top: pr.top + 8.0, right: pr.right - 8.0, bottom: pr.top + 13.0 },
                radiusX: 2.5,
                radiusY: 2.5,
            },
            brush,
        );
        let bar_muted = D2D1_COLOR_F { r: pal.text.r, g: pal.text.g, b: pal.text.b, a: 0.24 };
        brush.SetColor(&bar_muted);
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: pr.left + 6.0, top: pr.top + 20.0, right: pr.right - 13.0, bottom: pr.top + 24.5 },
                radiusX: 2.2,
                radiusY: 2.2,
            },
            brush,
        );
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: pr.left + 6.0, top: pr.top + 31.0, right: pr.right - 10.0, bottom: pr.top + 35.5 },
                radiusX: 2.2,
                radiusY: 2.2,
            },
            brush,
        );
    }

    unsafe fn draw_mini_orbital(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        cx: f32,
        cy: f32,
    ) {
        let rx = cx - 4.0;
        let ry = cy + 4.0;
        let ring_fill = D2D1_COLOR_F { r: pal.text.r, g: pal.text.g, b: pal.text.b, a: 0.11 };
        brush.SetColor(&ring_fill);
        rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: rx, y: ry }, radiusX: 18.0, radiusY: 18.0 }, brush, 9.0, None);
        brush.SetColor(&pal.border_strong);
        rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: rx, y: ry }, radiusX: 22.5, radiusY: 22.5 }, brush, 0.8, None);
        rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: rx, y: ry }, radiusX: 13.5, radiusY: 13.5 }, brush, 0.8, None);
        brush.SetColor(&pal.text);
        rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: rx, y: ry }, radiusX: 5.0, radiusY: 5.0 }, brush);

        let Some(res) = self.res.as_ref() else {
            return;
        };
        let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            ..Default::default()
        };
        let stroke = res.d2d_factory.CreateStrokeStyle(&stroke_props, None).ok();
        let r_arc = 31.0f32;
        let segs: [(f32, f32, bool); 3] = [
            (-128.0, -96.0, false),
            (-80.0, -48.0, true),
            (-32.0, 0.0, false),
        ];
        for (a0_deg, a1_deg, is_hi) in segs {
            let a0 = a0_deg.to_radians();
            let a1 = a1_deg.to_radians();
            if let Ok(geo) = res.d2d_factory.CreatePathGeometry() {
                if let Ok(sink) = geo.Open() {
                    sink.BeginFigure(
                        D2D_POINT_2F { x: rx + r_arc * a0.cos(), y: ry + r_arc * a0.sin() },
                        D2D1_FIGURE_BEGIN_HOLLOW,
                    );
                    sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: D2D_POINT_2F { x: rx + r_arc * a1.cos(), y: ry + r_arc * a1.sin() },
                        size: D2D_SIZE_F { width: r_arc, height: r_arc },
                        rotationAngle: 0.0,
                        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                        arcSize: D2D1_ARC_SIZE_SMALL,
                    });
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    let _ = sink.Close();
                    brush.SetColor(&if is_hi {
                        pal.accent_ui
                    } else {
                        D2D1_COLOR_F { r: pal.text.r, g: pal.text.g, b: pal.text.b, a: 0.24 }
                    });
                    rt.DrawGeometry(&geo, brush, 8.0, stroke.as_ref());
                }
            }
        }
    }

    unsafe fn draw_mini_drilldown(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        cx: f32,
        cy: f32,
    ) {
        let rx = cx - 16.0;
        let ry = cy;
        let dash_stroke = self.res.as_ref().and_then(|res| {
            let props = D2D1_STROKE_STYLE_PROPERTIES {
                dashStyle: D2D1_DASH_STYLE_CUSTOM,
                ..Default::default()
            };
            res.d2d_factory.CreateStrokeStyle(&props, Some(&[3.0, 3.0])).ok()
        });
        let ring_faint = D2D1_COLOR_F { r: pal.text.r, g: pal.text.g, b: pal.text.b, a: 0.18 };
        brush.SetColor(&ring_faint);
        rt.DrawEllipse(
            &D2D1_ELLIPSE { point: D2D_POINT_2F { x: rx, y: ry }, radiusX: 20.0, radiusY: 20.0 },
            brush,
            1.0,
            dash_stroke.as_ref(),
        );
        // 中心返回锚点
        brush.SetColor(&pal.card);
        rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: rx, y: ry }, radiusX: 8.0, radiusY: 8.0 }, brush);
        brush.SetColor(&pal.border_strong);
        rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: rx, y: ry }, radiusX: 8.0, radiusY: 8.0 }, brush, 0.9, None);
        brush.SetColor(&pal.text);
        rt.DrawLine(D2D_POINT_2F { x: rx + 1.8, y: ry - 3.0 }, D2D_POINT_2F { x: rx - 1.6, y: ry }, brush, 1.4, None);
        rt.DrawLine(D2D_POINT_2F { x: rx - 1.6, y: ry }, D2D_POINT_2F { x: rx + 1.8, y: ry + 3.0 }, brush, 1.4, None);

        // 右侧弧形子气泡列
        let bubbles: [(f32, f32, f32, bool); 3] = [
            (cx + 15.0, cy - 18.0, 6.5, false),
            (cx + 25.0, cy, 7.5, true),
            (cx + 15.0, cy + 18.0, 6.5, false),
        ];
        for (bx, by, br, is_hi) in bubbles {
            if is_hi {
                brush.SetColor(&pal.accent_ui);
                rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: bx, y: by }, radiusX: br, radiusY: br }, brush);
            } else {
                brush.SetColor(&pal.card);
                rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: bx, y: by }, radiusX: br, radiusY: br }, brush);
                brush.SetColor(&pal.border_strong);
                rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: bx, y: by }, radiusX: br, radiusY: br }, brush, 0.9, None);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_tab_slots(
        &mut self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        cfg: &AppConfig,
        x: f32,
        w: f32,
        log_h: f32,
    ) {
        let is_stacky = cfg.slot_source == SlotSourceMode::Stacky;
        let title_text = if is_stacky {
            "槽位与分组 · Stacky 只读映射"
        } else {
            "槽位与分组"
        };
        let title_right = if is_stacky { x + w - 144.0 } else { x + w };
        self.draw_text(rt, brush, title_text, &self.fmt_title(), D2D_RECT_F { left: x, top: 18.0, right: title_right, bottom: 48.0 }, pal.text);

        if is_stacky {
            let sw_r = D2D_RECT_F { left: x + w - 136.0, top: 18.0, right: x + w, bottom: 48.0 };
            self.draw_button(rt, brush, pal, sw_r, "切回独立模式", false, false);
            self.hits.push(HitZone { rect: sw_r, action: WidgetAction::SetSlotSource(SlotSourceMode::Standalone) });
        }

        let display_slots: Vec<RingSlot> = if is_stacky {
            self.stacky_preview_slots.clone()
        } else {
            cfg.slots.clone()
        };

        // 列表区域
        let list_top = 60.0;
        let list_bottom = log_h - 178.0;
        let list_h = (list_bottom - list_top).max(120.0);
        let list_rect = D2D_RECT_F { left: x, top: list_top, right: x + w, bottom: list_bottom };
        self.draw_card(rt, brush, pal, list_rect);

        rt.PushAxisAlignedClip(&list_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        let mut y = list_top + 8.0 - self.scroll_y;
        let row_h = 34.0;
        if display_slots.is_empty() && is_stacky {
            let msg = self
                .stacky_status
                .as_ref()
                .and_then(|s| s.error.as_deref())
                .unwrap_or("未从 Stacky 配置中读取到分类，请前往「扩展模块」检查配置文件路径。");
            self.draw_text(
                rt,
                brush,
                msg,
                &self.fmt_small(),
                D2D_RECT_F { left: x + 16.0, top: list_top + 16.0, right: x + w - 16.0, bottom: list_top + 60.0 },
                pal.muted,
            );
        }
        for slot in &display_slots {
            if y + row_h >= list_top - 4.0 && y <= list_bottom + 4.0 {
                let rr = D2D_RECT_F { left: x + 8.0, top: y, right: x + w - 8.0, bottom: y + row_h - 2.0 };
                let selected = self.selected_slot_id.as_deref() == Some(slot.id.as_str());
                if selected || pt_in_rect(self.hover_pos, rr) {
                    brush.SetColor(&if selected { pal.accent_soft } else { pal.card_hover });
                    rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: rr, radiusX: 6.0, radiusY: 6.0 }, brush);
                }

                let expanded = self.expanded_parents.contains(&slot.id);
                if !slot.children.is_empty() {
                    let exp_r = D2D_RECT_F { left: rr.left + 4.0, top: rr.top + 3.0, right: rr.left + 28.0, bottom: rr.bottom - 3.0 };
                    self.draw_text(rt, brush, if expanded { "▾" } else { "▸" }, &self.fmt_btn(), exp_r, pal.muted);
                    if let Some(clipped) = clip_rect_y(exp_r, list_top, list_bottom) {
                        self.hits.push(HitZone { rect: clipped, action: WidgetAction::ToggleExpandParent(slot.id.clone()) });
                    }
                }

                let text_l = rr.left + 32.0;
                let suffix = if slot.children.is_empty() {
                    String::new()
                } else {
                    format!("  ({} 子项)", slot.children.len())
                };
                self.draw_text(
                    rt,
                    brush,
                    &format!("{}{}", slot.label, suffix),
                    &self.fmt_body(),
                    D2D_RECT_F { left: text_l, top: rr.top, right: rr.right - 10.0, bottom: rr.bottom },
                    pal.text,
                );
                let sel_r = D2D_RECT_F { left: text_l, top: rr.top, right: rr.right, bottom: rr.bottom };
                if let Some(clipped) = clip_rect_y(sel_r, list_top, list_bottom) {
                    self.hits.push(HitZone {
                        rect: clipped,
                        action: WidgetAction::SelectSlot { slot_id: slot.id.clone(), parent_id: None },
                    });
                }
            }
            y += row_h;

            if self.expanded_parents.contains(&slot.id) {
                for child in &slot.children {
                    if y + row_h >= list_top - 4.0 && y <= list_bottom + 4.0 {
                        let cr = D2D_RECT_F { left: x + 36.0, top: y, right: x + w - 12.0, bottom: y + row_h - 4.0 };
                        let selected = self.selected_slot_id.as_deref() == Some(child.id.as_str());
                        if selected || pt_in_rect(self.hover_pos, cr) {
                            brush.SetColor(&if selected { pal.accent_soft } else { pal.card_hover });
                            rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: cr, radiusX: 6.0, radiusY: 6.0 }, brush);
                        }
                        self.draw_text(
                            rt,
                            brush,
                            &format!("· {}", child.label),
                            &self.fmt_small(),
                            D2D_RECT_F { left: cr.left + 10.0, top: cr.top, right: cr.right - 8.0, bottom: cr.bottom },
                            pal.muted,
                        );
                        if let Some(clipped) = clip_rect_y(cr, list_top, list_bottom) {
                            self.hits.push(HitZone {
                                rect: clipped,
                                action: WidgetAction::SelectSlot {
                                    slot_id: child.id.clone(),
                                    parent_id: Some(slot.id.clone()),
                                },
                            });
                        }
                    }
                    y += row_h - 2.0;
                }
            }
        }
        rt.PopAxisAlignedClip();

        let total_content_h = y + self.scroll_y - list_top + 16.0;
        let max_scroll = (total_content_h - list_h).max(0.0);
        if self.scroll_y > max_scroll {
            self.scroll_y = max_scroll;
        }
        self.draw_scrollbar(rt, brush, pal, x + w + 8.0, list_top + 4.0, list_bottom - 4.0, self.scroll_y, total_content_h);

        // 选中槽位详情与快捷编辑卡片
        let detail_top = log_h - 168.0;
        let detail_bottom = log_h - 82.0;
        let detail_card = D2D_RECT_F { left: x, top: detail_top, right: x + w, bottom: detail_bottom };
        self.draw_card(rt, brush, pal, detail_card);

        let selected_slot = self
            .selected_slot_id
            .as_deref()
            .and_then(|id| find_slot_in_list(&display_slots, id));
        if let Some(slot) = selected_slot {
            let target_desc = format_slot_target_summary(&slot.action);
            self.draw_text(
                rt,
                brush,
                &format!("{}  ·  {}", slot.label, target_desc),
                &self.fmt_small(),
                D2D_RECT_F { left: x + 14.0, top: detail_top + 8.0, right: x + w - 14.0, bottom: detail_top + 30.0 },
                pal.text,
            );

            if is_stacky {
                let is_cat = stacky_category_name_from_slot_id(&slot.id).is_some();
                let icon_desc = if let Some(cat_name) = stacky_category_name_from_slot_id(&slot.id) {
                    cfg.stacky
                        .category_icons
                        .get(cat_name)
                        .map(|p| format!("本地覆写：{}", format_center_image_display(Some(p))))
                        .unwrap_or_else(|| "默认（自动取分类首项/目录图标）".to_string())
                } else {
                    "由 Stacky 子项路径自动提取".to_string()
                };
                self.draw_text(
                    rt,
                    brush,
                    &format!("分类图标：{icon_desc}"),
                    &self.fmt_small(),
                    D2D_RECT_F { left: x + 14.0, top: detail_top + 44.0, right: x + w - 230.0, bottom: detail_bottom - 8.0 },
                    pal.muted,
                );
                if is_cat {
                    let r_open = D2D_RECT_F { left: x + w - 224.0, top: detail_top + 42.0, right: x + w - 148.0, bottom: detail_bottom - 10.0 };
                    let r_ico = D2D_RECT_F { left: x + w - 142.0, top: detail_top + 42.0, right: x + w - 76.0, bottom: detail_bottom - 10.0 };
                    let r_def = D2D_RECT_F { left: x + w - 70.0, top: detail_top + 42.0, right: x + w - 10.0, bottom: detail_bottom - 10.0 };
                    self.draw_button(rt, brush, pal, r_open, "打开目录", false, false);
                    self.draw_button(rt, brush, pal, r_ico, "选图标", false, false);
                    self.draw_button(rt, brush, pal, r_def, "默认", false, false);
                    self.hits.push(HitZone { rect: r_open, action: WidgetAction::OpenSelectedStackyFolder });
                    self.hits.push(HitZone { rect: r_ico, action: WidgetAction::PickSlotIconFromDialog });
                    self.hits.push(HitZone { rect: r_def, action: WidgetAction::ResetSlotIcon });
                }
            } else {
                let wake_desc = match &slot.action {
                    SlotAction::LaunchApp { wake_hotkey, .. } => wake_hotkey
                        .as_ref()
                        .map(|hk| hk.display.as_str())
                        .unwrap_or("未设置"),
                    _ => "仅应用可用",
                };
                let icon_desc = slot
                    .icon_path
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|p| format_center_image_display(Some(p)))
                    .unwrap_or_else(|| "默认".to_string());
                self.draw_text(
                    rt,
                    brush,
                    &format!("唤醒热键：{wake_desc}   ·   图标：{icon_desc}"),
                    &self.fmt_small(),
                    D2D_RECT_F { left: x + 14.0, top: detail_top + 44.0, right: x + w - 284.0, bottom: detail_bottom - 8.0 },
                    pal.muted,
                );

                let is_rec_wake = self.recording_wake_slot_id.as_deref() == Some(slot.id.as_str());
                let wake_btn_lbl = if is_rec_wake { "请按键…" } else { "唤醒热键" };
                let r_wake = D2D_RECT_F { left: x + w - 278.0, top: detail_top + 42.0, right: x + w - 206.0, bottom: detail_bottom - 10.0 };
                let r_clr = D2D_RECT_F { left: x + w - 200.0, top: detail_top + 42.0, right: x + w - 148.0, bottom: detail_bottom - 10.0 };
                let r_ico = D2D_RECT_F { left: x + w - 142.0, top: detail_top + 42.0, right: x + w - 76.0, bottom: detail_bottom - 10.0 };
                let r_def = D2D_RECT_F { left: x + w - 70.0, top: detail_top + 42.0, right: x + w - 10.0, bottom: detail_bottom - 10.0 };
                self.draw_button(rt, brush, pal, r_wake, wake_btn_lbl, is_rec_wake, false);
                self.draw_button(rt, brush, pal, r_clr, "清除", false, false);
                self.draw_button(rt, brush, pal, r_ico, "选图标", false, false);
                self.draw_button(rt, brush, pal, r_def, "默认", false, false);
                self.hits.push(HitZone { rect: r_wake, action: WidgetAction::ToggleRecordWakeHotkey });
                self.hits.push(HitZone { rect: r_clr, action: WidgetAction::ClearWakeHotkey });
                self.hits.push(HitZone { rect: r_ico, action: WidgetAction::PickSlotIconFromDialog });
                self.hits.push(HitZone { rect: r_def, action: WidgetAction::ResetSlotIcon });
            }
        } else {
            let hint = if is_stacky {
                "选中任意 Stacky 分类可在此自定义 OneRing 本地显示图标（绝不修改 Stacky 配置文件）或直接打开分类目录。"
            } else {
                "选中任意主槽位或子应用后，可在此查看目标路径、录制托盘唤醒热键或自定义图标。"
            };
            self.draw_text(
                rt,
                brush,
                hint,
                &self.fmt_small(),
                D2D_RECT_F { left: x + 14.0, top: detail_top + 12.0, right: x + w - 14.0, bottom: detail_bottom - 12.0 },
                pal.muted,
            );
        }

        // 操作按钮栏
        let by = log_h - 72.0;
        if is_stacky {
            self.draw_text(
                rt,
                brush,
                "分类与子项增删改请在 Stacky 中维护，OneRing 会在呼出轮盘时自动热同步。",
                &self.fmt_small(),
                D2D_RECT_F { left: x, top: by + 4.0, right: x + w - 108.0, bottom: by + 30.0 },
                pal.muted,
            );
            let r_ref = D2D_RECT_F { left: x + w - 98.0, top: by, right: x + w, bottom: by + 32.0 };
            self.draw_button(rt, brush, pal, r_ref, "立即刷新", false, false);
            self.hits.push(HitZone { rect: r_ref, action: WidgetAction::RefreshStackyNow });
        } else {
            let mut bx = x;
            let actions: Vec<(&str, f32, bool, WidgetAction)> = vec![
                ("添加路径", 76.0, false, WidgetAction::AddSlotFromDialog),
                ("添加子项", 76.0, false, WidgetAction::AddChildSlotFromDialog),
                ("上移", 52.0, false, WidgetAction::MoveSelectedSlot(-1)),
                ("下移", 52.0, false, WidgetAction::MoveSelectedSlot(1)),
                ("重命名", 64.0, false, WidgetAction::RenameSelectedSlot),
                ("移出分组", 74.0, false, WidgetAction::UngroupSelectedSlot),
                ("删除", 52.0, true, WidgetAction::RemoveSelectedSlot),
            ];
            for (lbl, bw, danger, act) in actions {
                if bx + bw > x + w {
                    break;
                }
                let r = D2D_RECT_F { left: bx, top: by, right: bx + bw, bottom: by + 32.0 };
                self.draw_button(rt, brush, pal, r, lbl, false, danger);
                self.hits.push(HitZone { rect: r, action: act });
                bx += bw + 6.0;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_tab_modules(
        &mut self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        cfg: &AppConfig,
        x: f32,
        w: f32,
        log_h: f32,
    ) {
        self.draw_text(rt, brush, "数据源与扩展", &self.fmt_title(), D2D_RECT_F { left: x, top: 18.0, right: x + w, bottom: 44.0 }, pal.text);

        let view_top = 52.0;
        let view_bottom = (log_h - 34.0).max(view_top + 160.0);
        let other_modules: Vec<_> = cfg
            .modules
            .iter()
            .filter(|m| m.id != "stacky" && m.id != "filebutler")
            .collect();
        let other_card_h = (other_modules.len() as f32) * 58.0;
        let other_section_h = if other_modules.is_empty() {
            0.0
        } else {
            20.0 + 22.0 + other_card_h
        };
        let effective_for_layout = self.effective_search_engine(cfg.quick_search.engine);
        let mid_h = if effective_for_layout == EffectiveSearchEngine::Builtin {
            154.0
        } else {
            108.0
        };
        let fb_card_h = 202.0 + mid_h;
        let stacky_card_h = 300.0;
        let total_content_h = 22.0 + stacky_card_h + 20.0 + 22.0 + fb_card_h + other_section_h + 14.0;
        let max_scroll = (total_content_h - (view_bottom - view_top)).max(0.0);
        self.modules_scroll_y = self.modules_scroll_y.clamp(0.0, max_scroll);
        let sy = -self.modules_scroll_y;
        let hits_start = self.hits.len();

        let clip_r = D2D_RECT_F { left: x - 2.0, top: view_top, right: x + w + 2.0, bottom: view_bottom };
        rt.PushAxisAlignedClip(&clip_r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

        let mut y = view_top + 4.0 + sy;

        // 组 1：Stacky 分类数据源
        self.draw_section_title(rt, brush, pal, x, y, w, "数据源联动 · Stacky");
        y += 22.0;
        let card_h = stacky_card_h;
        self.draw_card(rt, brush, pal, D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + card_h });

        let is_stacky = cfg.slot_source == SlotSourceMode::Stacky;
        let has_custom_path = cfg
            .stacky
            .config_path
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let status_clone = self.stacky_status.clone();
        let has_err = status_clone.as_ref().and_then(|s| s.error.as_ref()).is_some();

        // 行 1：分段切换数据源模式
        let stacky_ready = self.is_stacky_ready();
        let stacky_tab_enabled = stacky_ready || is_stacky;
        let stacky_tab_label = if stacky_tab_enabled {
            "Stacky 分类模式（只读热同步）"
        } else {
            "Stacky 分类模式（未检测到）"
        };
        let source_modes = [
            ("独立模式（本地槽位）", WidgetAction::SetSlotSource(SlotSourceMode::Standalone), true),
            (stacky_tab_label, WidgetAction::SetSlotSource(SlotSourceMode::Stacky), stacky_tab_enabled),
        ];
        self.draw_segmented_control_with_disabled(
            rt,
            brush,
            pal,
            D2D_RECT_F { left: x + 16.0, top: y + 14.0, right: x + w - 16.0, bottom: y + 48.0 },
            &source_modes,
            if is_stacky { 1 } else { 0 },
        );
        self.draw_group_divider(rt, brush, pal, x + 16.0, y + 60.0, w - 32.0);

        // 行 2：实时连接状态与统计
        let r2_y = y + 60.0;
        let (dot_tone, summary_text) =
            format_stacky_status_presentation(is_stacky, has_custom_path, status_clone.as_ref());
        let dot_color = match dot_tone {
            StackyDotTone::Ok => pal.ok_dot,
            StackyDotTone::Muted => pal.muted,
            StackyDotTone::Danger => pal.danger,
        };
        brush.SetColor(&dot_color);
        rt.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: x + 22.0, y: r2_y + 20.0 },
                radiusX: 4.0,
                radiusY: 4.0,
            },
            brush,
        );
        let text_color = match dot_tone {
            StackyDotTone::Danger => pal.danger,
            StackyDotTone::Muted if has_err => pal.muted,
            _ => pal.text,
        };
        self.draw_text(
            rt,
            brush,
            &summary_text,
            &self.fmt_body(),
            D2D_RECT_F { left: x + 34.0, top: r2_y + 8.0, right: x + w - 102.0, bottom: r2_y + 32.0 },
            text_color,
        );
        let r_ref = D2D_RECT_F { left: x + w - 92.0, top: r2_y + 8.0, right: x + w - 16.0, bottom: r2_y + 34.0 };
        self.draw_button(rt, brush, pal, r_ref, "刷新", false, false);
        self.hits.push(HitZone { rect: r_ref, action: WidgetAction::RefreshStackyNow });
        self.draw_group_divider(rt, brush, pal, x + 16.0, r2_y + 42.0, w - 32.0);

        // 行 3：配置文件路径
        let r3_y = r2_y + 42.0;
        let path_display = cfg
            .stacky
            .config_path
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(r"%APPDATA%\Stacky\config.json（默认）");
        self.draw_text(rt, brush, "配置文件路径", &self.fmt_body(), D2D_RECT_F { left: x + 16.0, top: r3_y + 8.0, right: x + w - 196.0, bottom: r3_y + 28.0 }, pal.text);
        self.draw_text(rt, brush, path_display, &self.fmt_small(), D2D_RECT_F { left: x + 16.0, top: r3_y + 28.0, right: x + w - 196.0, bottom: r3_y + 48.0 }, pal.muted);
        let r_pick = D2D_RECT_F { left: x + w - 186.0, top: r3_y + 13.0, right: x + w - 104.0, bottom: r3_y + 43.0 };
        let r_rst = D2D_RECT_F { left: x + w - 96.0, top: r3_y + 13.0, right: x + w - 16.0, bottom: r3_y + 43.0 };
        self.draw_button(rt, brush, pal, r_pick, "选择…", false, false);
        self.draw_button(rt, brush, pal, r_rst, "默认", false, false);
        self.hits.push(HitZone { rect: r_pick, action: WidgetAction::PickStackyConfigFromDialog });
        self.hits.push(HitZone { rect: r_rst, action: WidgetAction::ResetStackyConfigPath });
        self.draw_group_divider(rt, brush, pal, x + 16.0, r3_y + 56.0, w - 32.0);

        // 行 4 & 行 5：细项胶囊开关（未检测到 Stacky 且处于独立模式时柔和置灰防误导）
        let r4_y = r3_y + 56.0;
        self.draw_grouped_toggle_row_opt(
            rt, brush, pal, x, r4_y, w, 48.0,
            "隐藏没有任何子项的空分类",
            cfg.stacky.hide_empty_folders,
            WidgetAction::ToggleStackyHideEmpty,
            stacky_tab_enabled,
        );
        self.draw_group_divider(rt, brush, pal, x + 16.0, r4_y + 48.0, w - 32.0);
        self.draw_grouped_toggle_row_opt(
            rt, brush, pal, x, r4_y + 48.0, w, 48.0,
            "二级菜单末尾追加「打开分类目录」入口",
            cfg.stacky.show_open_folder_entry,
            WidgetAction::ToggleStackyShowOpenFolder,
            stacky_tab_enabled,
        );
        self.draw_group_divider(rt, brush, pal, x + 16.0, r4_y + 96.0, w - 32.0);
        self.draw_text(
            rt,
            brush,
            "提示：圆心「此刻建议」支持自动融合 / 仅 OneRing / 仅 Stacky 切换，位于「常规与触发」。",
            &self.fmt_small(),
            D2D_RECT_F {
                left: x + 16.0,
                top: r4_y + 98.0,
                right: x + w - 16.0,
                bottom: r4_y + 120.0,
            },
            pal.muted,
        );

        y += card_h + 20.0;

        // 组 2：双线并行文件检索（独立极速 + FileButler 全盘只读联动）
        self.draw_section_title(rt, brush, pal, x, y, w, "文件检索 · 双线并行");
        y += 22.0;
        self.draw_card(
            rt,
            brush,
            pal,
            D2D_RECT_F {
                left: x,
                top: y,
                right: x + w,
                bottom: y + fb_card_h,
            },
        );

        let fb_status = self.filebutler_status.clone();
        let qs_status = self.quick_search_status.clone();
        let engine_mode = cfg.quick_search.engine;
        let effective = self.effective_search_engine(engine_mode);
        let seg_idx = match engine_mode {
            SearchEngineMode::Auto => 0,
            SearchEngineMode::Builtin => 1,
            SearchEngineMode::FileButler => 2,
        };

        // 行 1：三段式分段控制（自动 / 独立极速 / FileButler）
        let fb_ready = self.is_filebutler_ready();
        let fb_tab_enabled = fb_ready || engine_mode == SearchEngineMode::FileButler;
        let fb_tab_label = if fb_tab_enabled {
            "FileButler"
        } else {
            "FileButler（未检测到）"
        };
        let engine_modes = [
            ("自动", WidgetAction::SetSearchEngineMode(SearchEngineMode::Auto), true),
            ("独立极速", WidgetAction::SetSearchEngineMode(SearchEngineMode::Builtin), true),
            (fb_tab_label, WidgetAction::SetSearchEngineMode(SearchEngineMode::FileButler), fb_tab_enabled),
        ];
        self.draw_segmented_control_with_disabled(
            rt,
            brush,
            pal,
            D2D_RECT_F {
                left: x + 16.0,
                top: y + 14.0,
                right: x + w - 16.0,
                bottom: y + 48.0,
            },
            &engine_modes,
            seg_idx,
        );
        self.draw_group_divider(rt, brush, pal, x + 16.0, y + 60.0, w - 32.0);

        // 行 2：实时引擎状态指示灯 + 索引统计摘要 + 「刷新 / 重建」按钮
        let fb_r1_y = y + 60.0;
        let (status_has_err, status_ready, status_text) = match effective {
            EffectiveSearchEngine::Builtin => {
                let auto_tag = if engine_mode == SearchEngineMode::Auto {
                    "（自动）"
                } else {
                    ""
                };
                if let Some(st) = qs_status.as_ref() {
                    if st.scanning {
                        (
                            false,
                            false,
                            format!("独立极速{auto_tag} · 正在后台重建索引…"),
                        )
                    } else if let Some(ref err) = st.error {
                        (true, false, format!("独立极速{auto_tag} · {err}"))
                    } else if st.indexed_count > 0 || st.loaded_from_snapshot {
                        (
                            false,
                            true,
                            format!(
                                "独立极速{auto_tag} · 已索引 {} 项（{} 个根目录）",
                                format_count_commas(st.indexed_count as u64),
                                st.root_count
                            ),
                        )
                    } else {
                        (
                            false,
                            false,
                            format!("独立极速{auto_tag} · 尚未建立快照（点击右侧刷新 / 重建）"),
                        )
                    }
                } else {
                    (
                        false,
                        false,
                        format!("独立极速{auto_tag} · 尚未探测索引快照"),
                    )
                }
            }
            EffectiveSearchEngine::FileButler => {
                let auto_tag = if engine_mode == SearchEngineMode::Auto {
                    "（自动）"
                } else {
                    ""
                };
                let has_err = fb_status.as_ref().and_then(|s| s.error.as_ref()).is_some();
                let ready = fb_status.as_ref().is_some_and(|s| s.error.is_none() && s.db_exists);
                let text = if let Some(st) = fb_status.as_ref() {
                    if let Some(ref err) = st.error {
                        err.clone()
                    } else {
                        format!(
                            "FileButler{auto_tag} · 已索引 {} 个文件（严格只读）",
                            format_count_commas(st.indexed_count)
                        )
                    }
                } else {
                    "未探测 FileButler 索引状态".to_string()
                };
                (has_err, ready, text)
            }
        };
        let fb_dot_color = if status_has_err {
            pal.danger
        } else if status_ready {
            pal.ok_dot
        } else {
            pal.muted
        };
        brush.SetColor(&fb_dot_color);
        rt.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F {
                    x: x + 22.0,
                    y: fb_r1_y + 21.0,
                },
                radiusX: 4.0,
                radiusY: 4.0,
            },
            brush,
        );
        self.draw_text(
            rt,
            brush,
            &status_text,
            &self.fmt_body(),
            D2D_RECT_F {
                left: x + 34.0,
                top: fb_r1_y + 9.0,
                right: x + w - 122.0,
                bottom: fb_r1_y + 33.0,
            },
            if status_has_err { pal.danger } else { pal.text },
        );
        let r_fb_ref = D2D_RECT_F {
            left: x + w - 112.0,
            top: fb_r1_y + 9.0,
            right: x + w - 16.0,
            bottom: fb_r1_y + 35.0,
        };
        self.draw_button(rt, brush, pal, r_fb_ref, "刷新 / 重建", false, false);
        self.hits.push(HitZone {
            rect: r_fb_ref,
            action: WidgetAction::RefreshFileButlerNow,
        });
        self.draw_group_divider(rt, brush, pal, x + 16.0, fb_r1_y + 44.0, w - 32.0);

        // 中间配置区：独立极速 154px（含默认目录开关），FileButler 108px
        let mid_y = fb_r1_y + 44.0;
        if effective == EffectiveSearchEngine::Builtin {
            let extra_disp = if cfg.quick_search.extra_roots.is_empty() {
                if cfg.quick_search.include_default_roots {
                    "未添加额外目录（默认扫描常用用户目录与应用菜单）".to_string()
                } else {
                    "已关闭默认目录，请点击右侧添加至少一个检索目录".to_string()
                }
            } else {
                format!(
                    "{} 个目录：{}",
                    cfg.quick_search.extra_roots.len(),
                    cfg.quick_search.extra_roots.join("；")
                )
            };
            self.draw_text(
                rt,
                brush,
                "自定义追加目录",
                &self.fmt_body(),
                D2D_RECT_F {
                    left: x + 16.0,
                    top: mid_y + 7.0,
                    right: x + w - 206.0,
                    bottom: mid_y + 27.0,
                },
                pal.text,
            );
            self.draw_text(
                rt,
                brush,
                &extra_disp,
                &self.fmt_small(),
                D2D_RECT_F {
                    left: x + 16.0,
                    top: mid_y + 27.0,
                    right: x + w - 206.0,
                    bottom: mid_y + 47.0,
                },
                pal.muted,
            );
            let r_add_root = D2D_RECT_F {
                left: x + w - 196.0,
                top: mid_y + 12.0,
                right: x + w - 104.0,
                bottom: mid_y + 42.0,
            };
            let r_clr_root = D2D_RECT_F {
                left: x + w - 96.0,
                top: mid_y + 12.0,
                right: x + w - 16.0,
                bottom: mid_y + 42.0,
            };
            self.draw_button(rt, brush, pal, r_add_root, "添加目录…", false, false);
            self.draw_button(rt, brush, pal, r_clr_root, "清空", false, false);
            self.hits.push(HitZone {
                rect: r_add_root,
                action: WidgetAction::PickQuickSearchExtraRootFromDialog,
            });
            self.hits.push(HitZone {
                rect: r_clr_root,
                action: WidgetAction::ClearQuickSearchExtraRoots,
            });
            self.draw_group_divider(rt, brush, pal, x + 16.0, mid_y + 54.0, w - 32.0);

            let qs_r2_y = mid_y + 54.0;
            let idx_path = resolve_quick_index_path(cfg.quick_search.index_dir.as_deref());
            let idx_dir_disp = idx_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.to_path_buf())
                .unwrap_or_else(default_data_dir);
            let qs_idx_disp = if cfg
                .quick_search
                .index_dir
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            {
                idx_dir_disp.display().to_string()
            } else if is_portable_mode() {
                format!("{}（便携 · 默认）", idx_dir_disp.display())
            } else if is_datadir_redirected() {
                format!("{}（重定向 · 默认）", idx_dir_disp.display())
            } else {
                format!("{}（默认）", idx_dir_disp.display())
            };
            self.draw_text(
                rt,
                brush,
                "索引库存储目录",
                &self.fmt_body(),
                D2D_RECT_F {
                    left: x + 16.0,
                    top: qs_r2_y + 7.0,
                    right: x + w - 196.0,
                    bottom: qs_r2_y + 27.0,
                },
                pal.text,
            );
            self.draw_text(
                rt,
                brush,
                &qs_idx_disp,
                &self.fmt_small(),
                D2D_RECT_F {
                    left: x + 16.0,
                    top: qs_r2_y + 27.0,
                    right: x + w - 196.0,
                    bottom: qs_r2_y + 47.0,
                },
                pal.muted,
            );
            let r_qs_idx_pick = D2D_RECT_F {
                left: x + w - 186.0,
                top: qs_r2_y + 12.0,
                right: x + w - 104.0,
                bottom: qs_r2_y + 42.0,
            };
            let r_qs_idx_rst = D2D_RECT_F {
                left: x + w - 96.0,
                top: qs_r2_y + 12.0,
                right: x + w - 16.0,
                bottom: qs_r2_y + 42.0,
            };
            self.draw_button(rt, brush, pal, r_qs_idx_pick, "选择…", false, false);
            self.draw_button(rt, brush, pal, r_qs_idx_rst, "默认", false, false);
            self.hits.push(HitZone {
                rect: r_qs_idx_pick,
                action: WidgetAction::PickQuickSearchIndexDirFromDialog,
            });
            self.hits.push(HitZone {
                rect: r_qs_idx_rst,
                action: WidgetAction::ResetQuickSearchIndexDir,
            });
            self.draw_group_divider(rt, brush, pal, x + 16.0, qs_r2_y + 54.0, w - 32.0);

            let qs_r3_y = qs_r2_y + 54.0;
            self.draw_grouped_toggle_row(
                rt,
                brush,
                pal,
                x,
                qs_r3_y,
                w,
                46.0,
                "包含系统默认目录（桌面 / 下载 / 文档 / 开始菜单）",
                cfg.quick_search.include_default_roots,
                WidgetAction::ToggleQuickSearchIncludeDefaultRoots,
            );
            self.draw_group_divider(rt, brush, pal, x + 16.0, qs_r3_y + 46.0, w - 32.0);
        } else {
            let fb_data_disp = if let Some(custom) = cfg
                .filebutler
                .data_dir
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                custom.to_string()
            } else if let Some(st) = fb_status.as_ref() {
                format!("{}（自动探测）", st.data_dir.display())
            } else {
                r"%APPDATA%\FileButler（自动探测）".to_string()
            };
            self.draw_text(
                rt,
                brush,
                "索引数据目录",
                &self.fmt_body(),
                D2D_RECT_F {
                    left: x + 16.0,
                    top: mid_y + 7.0,
                    right: x + w - 196.0,
                    bottom: mid_y + 27.0,
                },
                pal.text,
            );
            self.draw_text(
                rt,
                brush,
                &fb_data_disp,
                &self.fmt_small(),
                D2D_RECT_F {
                    left: x + 16.0,
                    top: mid_y + 27.0,
                    right: x + w - 196.0,
                    bottom: mid_y + 47.0,
                },
                pal.muted,
            );
            let r_fb_dir_pick = D2D_RECT_F {
                left: x + w - 186.0,
                top: mid_y + 12.0,
                right: x + w - 104.0,
                bottom: mid_y + 42.0,
            };
            let r_fb_dir_rst = D2D_RECT_F {
                left: x + w - 96.0,
                top: mid_y + 12.0,
                right: x + w - 16.0,
                bottom: mid_y + 42.0,
            };
            self.draw_button(rt, brush, pal, r_fb_dir_pick, "选择…", false, false);
            self.draw_button(rt, brush, pal, r_fb_dir_rst, "默认", false, false);
            self.hits.push(HitZone {
                rect: r_fb_dir_pick,
                action: WidgetAction::PickFileButlerDataDirFromDialog,
            });
            self.hits.push(HitZone {
                rect: r_fb_dir_rst,
                action: WidgetAction::ResetFileButlerDataDir,
            });
            self.draw_group_divider(rt, brush, pal, x + 16.0, mid_y + 54.0, w - 32.0);

            let fb_r3_y = mid_y + 54.0;
            let fb_exe_disp = if let Some(custom) = cfg
                .filebutler
                .exe_path
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                custom.to_string()
            } else if let Some(exe) = fb_status.as_ref().and_then(|s| s.exe_path.as_ref()) {
                format!("{}（自动探测）", exe.display())
            } else {
                "未自动探测到 FileButler.exe（可选手动指定）".to_string()
            };
            self.draw_text(
                rt,
                brush,
                "主程序路径（FileButler.exe）",
                &self.fmt_body(),
                D2D_RECT_F {
                    left: x + 16.0,
                    top: fb_r3_y + 7.0,
                    right: x + w - 196.0,
                    bottom: fb_r3_y + 27.0,
                },
                pal.text,
            );
            self.draw_text(
                rt,
                brush,
                &fb_exe_disp,
                &self.fmt_small(),
                D2D_RECT_F {
                    left: x + 16.0,
                    top: fb_r3_y + 27.0,
                    right: x + w - 196.0,
                    bottom: fb_r3_y + 47.0,
                },
                pal.muted,
            );
            let r_fb_exe_pick = D2D_RECT_F {
                left: x + w - 186.0,
                top: fb_r3_y + 12.0,
                right: x + w - 104.0,
                bottom: fb_r3_y + 42.0,
            };
            let r_fb_exe_rst = D2D_RECT_F {
                left: x + w - 96.0,
                top: fb_r3_y + 12.0,
                right: x + w - 16.0,
                bottom: fb_r3_y + 42.0,
            };
            self.draw_button(rt, brush, pal, r_fb_exe_pick, "选择…", false, false);
            self.draw_button(rt, brush, pal, r_fb_exe_rst, "默认", false, false);
            self.hits.push(HitZone {
                rect: r_fb_exe_pick,
                action: WidgetAction::PickFileButlerExeFromDialog,
            });
            self.hits.push(HitZone {
                rect: r_fb_exe_rst,
                action: WidgetAction::ResetFileButlerExePath,
            });
            self.draw_group_divider(rt, brush, pal, x + 16.0, fb_r3_y + 54.0, w - 32.0);
        }

        // 行 4：轮盘展开时直接打字呼出检索
        let fb_r4_y = mid_y + mid_h;
        self.draw_grouped_toggle_row(
            rt,
            brush,
            pal,
            x,
            fb_r4_y,
            w,
            46.0,
            "轮盘展开时直接打字呼出检索",
            cfg.filebutler.type_to_search,
            WidgetAction::ToggleFileButlerTypeToSearch,
        );
        self.draw_group_divider(rt, brush, pal, x + 16.0, fb_r4_y + 46.0, w - 32.0);

        // 行 5：快捷操作按钮
        let fb_r5_y = fb_r4_y + 46.0;
        let r_add_slot = D2D_RECT_F {
            left: x + 16.0,
            top: fb_r5_y + 11.0,
            right: x + 186.0,
            bottom: fb_r5_y + 41.0,
        };
        let r_test_search = D2D_RECT_F {
            left: x + 198.0,
            top: fb_r5_y + 11.0,
            right: x + 338.0,
            bottom: fb_r5_y + 41.0,
        };
        self.draw_button(rt, brush, pal, r_add_slot, "添加到轮盘槽位", false, false);
        self.draw_button(rt, brush, pal, r_test_search, "测试打开检索", true, false);
        self.hits.push(HitZone {
            rect: r_add_slot,
            action: WidgetAction::AddFileButlerSearchSlot,
        });
        self.hits.push(HitZone {
            rect: r_test_search,
            action: WidgetAction::TestOpenFileButlerSearch,
        });
        if !fb_ready && effective == EffectiveSearchEngine::Builtin {
            let r_pick_fb = D2D_RECT_F {
                left: x + w - 178.0,
                top: fb_r5_y + 11.0,
                right: x + w - 16.0,
                bottom: fb_r5_y + 41.0,
            };
            self.draw_button(rt, brush, pal, r_pick_fb, "指定 FileButler 目录…", false, false);
            self.hits.push(HitZone {
                rect: r_pick_fb,
                action: WidgetAction::PickFileButlerDataDirFromDialog,
            });
        }

        y += fb_card_h;

        // 组 3：仅在存在额外公开协议模块时渲染（发布版默认无私人占位条目）
        if !other_modules.is_empty() {
            y += 20.0;
            self.draw_section_title(rt, brush, pal, x, y, w, "其他扩展协议入口");
            y += 22.0;
            self.draw_card(
                rt,
                brush,
                pal,
                D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + other_card_h,
                },
            );
            for (i, m) in other_modules.iter().enumerate() {
                let ry = y + i as f32 * 58.0;
                self.draw_text(
                    rt,
                    brush,
                    &m.name,
                    &self.fmt_body(),
                    D2D_RECT_F {
                        left: x + 16.0,
                        top: ry + 8.0,
                        right: x + w - 120.0,
                        bottom: ry + 28.0,
                    },
                    pal.text,
                );
                self.draw_text(
                    rt,
                    brush,
                    &format!("{}  ·  {} ({})", m.description, m.protocol, m.endpoint),
                    &self.fmt_small(),
                    D2D_RECT_F {
                        left: x + 16.0,
                        top: ry + 29.0,
                        right: x + w - 110.0,
                        bottom: ry + 49.0,
                    },
                    pal.muted,
                );
                self.draw_text(
                    rt,
                    brush,
                    &m.status,
                    &self.fmt_small(),
                    D2D_RECT_F {
                        left: x + w - 96.0,
                        top: ry + 14.0,
                        right: x + w - 16.0,
                        bottom: ry + 44.0,
                    },
                    pal.muted,
                );
                if i + 1 < other_modules.len() {
                    self.draw_group_divider(rt, brush, pal, x + 16.0, ry + 58.0, w - 32.0);
                }
            }
        }

        rt.PopAxisAlignedClip();
        self.draw_scrollbar(rt, brush, pal, x + w + 8.0, view_top, view_bottom, self.modules_scroll_y, total_content_h);

        let mut kept = Vec::with_capacity(self.hits.len() - hits_start);
        for hz in self.hits.drain(hits_start..) {
            if let Some(clipped) = clip_rect_y(hz.rect, view_top, view_bottom) {
                kept.push(HitZone { rect: clipped, action: hz.action });
            }
        }
        self.hits.extend(kept);
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_section_title(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        x: f32,
        y: f32,
        w: f32,
        title: &str,
    ) {
        self.draw_text(
            rt,
            brush,
            title,
            &self.fmt_section(),
            D2D_RECT_F { left: x + 4.0, top: y, right: x + w, bottom: y + 18.0 },
            pal.muted,
        );
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_group_divider(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        x: f32,
        y: f32,
        w: f32,
    ) {
        brush.SetColor(&pal.divider);
        rt.DrawLine(
            D2D_POINT_2F { x, y },
            D2D_POINT_2F { x: x + w, y },
            brush,
            1.0,
            None,
        );
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_toggle_switch(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        right_x: f32,
        center_y: f32,
        enabled: bool,
    ) {
        let track_w = 38.0;
        let track_h = 21.0;
        let r = D2D_RECT_F {
            left: right_x - track_w,
            top: center_y - track_h * 0.5,
            right: right_x,
            bottom: center_y + track_h * 0.5,
        };
        let rr = D2D1_ROUNDED_RECT { rect: r, radiusX: track_h * 0.5, radiusY: track_h * 0.5 };
        brush.SetColor(&if enabled { pal.accent_ui } else { pal.surface_subtle });
        rt.FillRoundedRectangle(&rr, brush);
        if !enabled {
            brush.SetColor(&pal.border_strong);
            rt.DrawRoundedRectangle(&rr, brush, 1.0, None);
        }
        let knob_r = 7.5;
        let knob_cx = if enabled {
            r.right - track_h * 0.5
        } else {
            r.left + track_h * 0.5
        };
        brush.SetColor(&if enabled { pal.on_accent } else { pal.card });
        rt.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: knob_cx, y: center_y },
                radiusX: knob_r,
                radiusY: knob_r,
            },
            brush,
        );
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_segmented_control(
        &mut self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        rect: D2D_RECT_F,
        items: &[(&str, WidgetAction)],
        selected_idx: usize,
    ) {
        let adapted: Vec<(&str, WidgetAction, bool)> = items
            .iter()
            .map(|(l, a)| (*l, a.clone(), true))
            .collect();
        self.draw_segmented_control_with_disabled(rt, brush, pal, rect, &adapted, selected_idx);
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_segmented_control_with_disabled(
        &mut self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        rect: D2D_RECT_F,
        items: &[(&str, WidgetAction, bool)],
        selected_idx: usize,
    ) {
        if items.is_empty() {
            return;
        }
        let rr = D2D1_ROUNDED_RECT { rect, radiusX: 8.0, radiusY: 8.0 };
        brush.SetColor(&pal.surface_subtle);
        rt.FillRoundedRectangle(&rr, brush);
        brush.SetColor(&pal.border);
        rt.DrawRoundedRectangle(&rr, brush, 1.0, None);

        let pad = 2.5;
        let inner_w = (rect.right - rect.left - pad * 2.0).max(1.0);
        let seg_w = inner_w / items.len() as f32;
        for (i, (label, act, enabled)) in items.iter().enumerate() {
            let sr = D2D_RECT_F {
                left: rect.left + pad + i as f32 * seg_w,
                top: rect.top + pad,
                right: rect.left + pad + (i + 1) as f32 * seg_w,
                bottom: rect.bottom - pad,
            };
            let active = i == selected_idx;
            let hovered = *enabled && pt_in_rect(self.hover_pos, sr);
            if active {
                let thumb = if *enabled {
                    pal.pill_thumb
                } else {
                    D2D1_COLOR_F { a: 0.55, ..pal.pill_thumb }
                };
                brush.SetColor(&thumb);
                let srr = D2D1_ROUNDED_RECT { rect: sr, radiusX: 6.0, radiusY: 6.0 };
                rt.FillRoundedRectangle(&srr, brush);
                brush.SetColor(&pal.border);
                rt.DrawRoundedRectangle(&srr, brush, 1.0, None);
            } else if hovered {
                brush.SetColor(&pal.accent_soft);
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: sr, radiusX: 6.0, radiusY: 6.0 },
                    brush,
                );
            }
            let fg = if !*enabled {
                if active { pal.muted } else { pal.disabled_text }
            } else if active {
                pal.text
            } else {
                pal.muted
            };
            self.draw_text(rt, brush, label, &self.fmt_btn(), sr, fg);
            if *enabled {
                self.hits.push(HitZone { rect: sr, action: act.clone() });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_scrollbar(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        x: f32,
        top: f32,
        bottom: f32,
        scroll_y: f32,
        content_h: f32,
    ) {
        let view_h = (bottom - top).max(1.0);
        if content_h <= view_h + 2.0 {
            return;
        }
        let max_scroll = (content_h - view_h).max(1.0);
        let ratio = (view_h / content_h).clamp(0.12, 1.0);
        let thumb_h = (view_h * ratio).max(28.0);
        let progress = (scroll_y / max_scroll).clamp(0.0, 1.0);
        let ty = top + (view_h - thumb_h) * progress;
        brush.SetColor(&pal.border_strong);
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: x, top: ty, right: x + 4.0, bottom: ty + thumb_h },
                radiusX: 2.0,
                radiusY: 2.0,
            },
            brush,
        );
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_grouped_stepper_row(
        &mut self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        label: &str,
        value_text: &str,
        dec_act: WidgetAction,
        inc_act: WidgetAction,
    ) {
        self.draw_text(rt, brush, label, &self.fmt_body(), D2D_RECT_F { left: x + 16.0, top: y + 4.0, right: x + w - 186.0, bottom: y + h - 4.0 }, pal.text);
        let cy = y + h * 0.5;
        let dec_r = D2D_RECT_F { left: x + w - 160.0, top: cy - 14.0, right: x + w - 130.0, bottom: cy + 14.0 };
        let val_r = D2D_RECT_F { left: x + w - 126.0, top: cy - 14.0, right: x + w - 50.0, bottom: cy + 14.0 };
        let inc_r = D2D_RECT_F { left: x + w - 46.0, top: cy - 14.0, right: x + w - 16.0, bottom: cy + 14.0 };
        self.draw_button(rt, brush, pal, dec_r, "-", false, false);
        self.draw_text(rt, brush, value_text, &self.fmt_btn(), val_r, pal.text);
        self.draw_button(rt, brush, pal, inc_r, "+", false, false);
        self.hits.push(HitZone { rect: dec_r, action: dec_act });
        self.hits.push(HitZone { rect: inc_r, action: inc_act });
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_grouped_toggle_row(
        &mut self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        label: &str,
        enabled: bool,
        action: WidgetAction,
    ) {
        self.draw_grouped_toggle_row_opt(rt, brush, pal, x, y, w, h, label, enabled, action, true);
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_grouped_toggle_row_opt(
        &mut self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        label: &str,
        enabled: bool,
        action: WidgetAction,
        interactive: bool,
    ) {
        let row_r = D2D_RECT_F { left: x + 2.0, top: y + 2.0, right: x + w - 2.0, bottom: y + h - 2.0 };
        if interactive && pt_in_rect(self.hover_pos, row_r) {
            brush.SetColor(&pal.card_hover);
            rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: row_r, radiusX: 7.0, radiusY: 7.0 }, brush);
        }
        self.draw_text(
            rt,
            brush,
            label,
            &self.fmt_body(),
            D2D_RECT_F { left: x + 16.0, top: y + 4.0, right: x + w - 72.0, bottom: y + h - 4.0 },
            if interactive { pal.text } else { pal.disabled_text },
        );
        if interactive {
            self.draw_toggle_switch(rt, brush, pal, x + w - 16.0, y + h * 0.5, enabled);
            self.hits.push(HitZone { rect: row_r, action });
        } else {
            let sw_w = 34.0;
            let sw_h = 20.0;
            let left = x + w - 16.0 - sw_w;
            let top = y + h * 0.5 - sw_h * 0.5;
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left, top, right: left + sw_w, bottom: top + sw_h },
                radiusX: 10.0,
                radiusY: 10.0,
            };
            brush.SetColor(&D2D1_COLOR_F { a: 0.45, ..pal.surface_subtle });
            rt.FillRoundedRectangle(&rr, brush);
            brush.SetColor(&D2D1_COLOR_F { a: 0.45, ..pal.border });
            rt.DrawRoundedRectangle(&rr, brush, 1.0, None);
            let knob_cx = if enabled { left + sw_w - 10.0 } else { left + 10.0 };
            brush.SetColor(&D2D1_COLOR_F { a: 0.35, ..pal.muted });
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: knob_cx, y: y + h * 0.5 },
                    radiusX: 7.0,
                    radiusY: 7.0,
                },
                brush,
            );
        }
    }

    unsafe fn draw_card(&self, rt: &ID2D1RenderTarget, brush: &ID2D1SolidColorBrush, pal: &Palette, r: D2D_RECT_F) {
        let rr = D2D1_ROUNDED_RECT { rect: r, radiusX: 10.0, radiusY: 10.0 };
        brush.SetColor(&pal.card);
        rt.FillRoundedRectangle(&rr, brush);
        brush.SetColor(&pal.border);
        rt.DrawRoundedRectangle(&rr, brush, 1.0, None);
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_button(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        r: D2D_RECT_F,
        label: &str,
        active: bool,
        danger: bool,
    ) {
        let hovered = pt_in_rect(self.hover_pos, r);
        let bg = if active {
            pal.accent_ui
        } else if danger && hovered {
            pal.danger
        } else if hovered {
            pal.card_hover
        } else {
            pal.card
        };
        let fg = if active || (danger && hovered) {
            pal.on_accent
        } else if danger {
            pal.danger
        } else {
            pal.text
        };
        let rr = D2D1_ROUNDED_RECT { rect: r, radiusX: 7.0, radiusY: 7.0 };
        brush.SetColor(&bg);
        rt.FillRoundedRectangle(&rr, brush);
        brush.SetColor(&if active {
            pal.accent_ui
        } else if danger {
            pal.danger
        } else {
            pal.border_strong
        });
        rt.DrawRoundedRectangle(&rr, brush, 1.0, None);
        self.draw_text(rt, brush, label, &self.fmt_btn(), r, fg);
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_text(
        &self,
        rt: &ID2D1RenderTarget,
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

    fn handle_click(&mut self, mx: f32, my: f32) -> Option<PendingSettingsModal> {
        let hit = self.hits.iter().rev().find(|h| pt_in_rect((mx, my), h.rect)).cloned();
        let Some(hit) = hit else {
            return None;
        };

        // 任何切换标签或点击其它控件都应先停止录制并恢复钩子
        if !matches!(
            hit.action,
            WidgetAction::ToggleRecordHotkey | WidgetAction::ToggleRecordWakeHotkey
        ) {
            self.stop_recording();
        }

        match hit.action {
            WidgetAction::SwitchTab(t) => {
                self.tab = t;
                if t == SettingsTab::Exempt {
                    self.refresh_running_apps();
                } else if t == SettingsTab::Modules || t == SettingsTab::Slots {
                    self.refresh_stacky_cache();
                }
                self.status_hint.clear();
                self.request_paint();
            }
            WidgetAction::SetTriggerKind(k) => {
                self.ctx.config.lock().trigger.kind = k;
                self.save_and_notify();
            }
            WidgetAction::SetTriggerMode(m) => {
                self.ctx.config.lock().trigger.mode = m;
                self.save_and_notify();
            }
            WidgetAction::ToggleRecordHotkey => {
                if self.recording_hotkey {
                    self.stop_recording();
                    self.status_hint = "已取消热键录制".to_string();
                } else {
                    self.recording_wake_slot_id = None;
                    self.recording_hotkey = true;
                    self.begin_recording_pause();
                    self.status_hint = "请按下带修饰键组合或 F1-F12（Esc 取消录制）".to_string();
                }
                self.request_paint();
            }
            WidgetAction::AdjustLongPress(delta) => {
                let mut cfg = self.ctx.config.lock();
                cfg.trigger.long_press_ms = (cfg.trigger.long_press_ms as i32 + delta).clamp(150, 800) as u32;
                drop(cfg);
                self.save_and_notify();
            }
            WidgetAction::ToggleExemptFullscreen => {
                let mut cfg = self.ctx.config.lock();
                cfg.trigger.exempt_fullscreen = !cfg.trigger.exempt_fullscreen;
                drop(cfg);
                self.save_and_notify();
            }
            WidgetAction::ToggleAutostart => {
                let target = !is_autostart_enabled();
                match set_autostart_enabled(target) {
                    Ok(v) => self.status_hint = if v { "已开启开机自启".to_string() } else { "已关闭开机自启".to_string() },
                    Err(e) => self.status_hint = e,
                }
                self.request_paint();
            }
            WidgetAction::SetExemptMode(mode) => {
                let normalized = if mode.eq_ignore_ascii_case("white") {
                    "white".to_string()
                } else {
                    "black".to_string()
                };
                self.ctx.config.lock().trigger.exempt_mode = normalized.clone();
                self.status_hint = if normalized == "white" {
                    "已切换为白名单模式（仅名单内应用允许呼出）".to_string()
                } else {
                    "已切换为黑名单模式（名单内应用自动放行）".to_string()
                };
                self.save_and_notify();
            }
            WidgetAction::SelectExemptItem(exe) => {
                self.selected_exempt_exe = Some(exe);
                self.request_paint();
            }
            WidgetAction::AddExemptExe(raw) => {
                self.add_exempt_exe_entry(&raw);
            }
            WidgetAction::RemoveExemptItem(exe) => {
                let mut cfg = self.ctx.config.lock();
                let before = cfg.trigger.exempt_list.len();
                cfg.trigger.exempt_list.retain(|item| !item.eq_ignore_ascii_case(&exe));
                let changed = cfg.trigger.exempt_list.len() != before;
                drop(cfg);
                if changed {
                    if self.selected_exempt_exe.as_deref() == Some(exe.as_str()) {
                        self.selected_exempt_exe = None;
                    }
                    self.status_hint = format!("已从名单移除：{exe}");
                    self.save_and_notify();
                }
            }
            WidgetAction::RemoveSelectedExempt => {
                let Some(exe) = self.selected_exempt_exe.clone() else {
                    self.status_hint = "请先在名单中选择要移除的应用".to_string();
                    self.request_paint();
                    return None;
                };
                let mut cfg = self.ctx.config.lock();
                cfg.trigger.exempt_list.retain(|item| !item.eq_ignore_ascii_case(&exe));
                drop(cfg);
                self.selected_exempt_exe = None;
                self.status_hint = format!("已从名单移除：{exe}");
                self.save_and_notify();
            }
            WidgetAction::ClearExemptList => {
                let mut cfg = self.ctx.config.lock();
                if cfg.trigger.exempt_list.is_empty() {
                    return None;
                }
                cfg.trigger.exempt_list.clear();
                drop(cfg);
                self.selected_exempt_exe = None;
                self.status_hint = "已清空黑白名单".to_string();
                self.save_and_notify();
            }
            WidgetAction::PickExemptExeFromDialog => {
                return Some(PendingSettingsModal::PickExemptExe { owner: self.hwnd });
            }
            WidgetAction::PromptExemptExeManual => {
                return Some(PendingSettingsModal::AddExemptManual { owner: self.hwnd });
            }
            WidgetAction::RefreshRunningApps => {
                self.refresh_running_apps();
                self.status_hint = format!("已扫描到 {} 个运行中应用", self.running_apps.len());
                self.request_paint();
            }
            WidgetAction::ToggleClickOutsideToClose => {
                let enabled = {
                    let mut cfg = self.ctx.config.lock();
                    cfg.trigger.click_outside_to_close = !cfg.trigger.click_outside_to_close;
                    cfg.trigger.click_outside_to_close
                };
                self.status_hint = if enabled {
                    "已开启点击空白处关闭轮盘".to_string()
                } else {
                    "已关闭点击空白处关闭轮盘".to_string()
                };
                self.save_and_notify();
            }
            WidgetAction::ToggleRecommendationEnabled => {
                let enabled = {
                    let mut cfg = self.ctx.config.lock();
                    cfg.recommendation.enabled = !cfg.recommendation.enabled;
                    cfg.recommendation.enabled
                };
                self.status_hint = if enabled {
                    "已启用圆心「此刻建议」智能推荐".to_string()
                } else {
                    "已关闭圆心「此刻建议」智能推荐".to_string()
                };
                self.save_and_notify();
            }
            WidgetAction::SetRecommendationSource(mode) => {
                if mode == RecommendationSourceMode::StackyOnly && !self.is_stacky_ready() {
                    self.status_hint = "未检测到 Stacky，无法切换为仅 Stacky 数据源".to_string();
                    self.request_paint();
                    return None;
                }
                {
                    let mut cfg = self.ctx.config.lock();
                    cfg.recommendation.source = mode;
                }
                self.status_hint = match mode {
                    RecommendationSourceMode::Auto => "推荐数据源已切换为：自动融合（本地 + 只读 Stacky）",
                    RecommendationSourceMode::LocalOnly => "推荐数据源已切换为：仅 OneRing 本地",
                    RecommendationSourceMode::StackyOnly => "推荐数据源已切换为：仅 Stacky",
                }
                .to_string();
                self.save_and_notify();
            }
            WidgetAction::ClearRecommendationHistory => {
                return Some(PendingSettingsModal::ClearRecommendationHistory { owner: self.hwnd });
            }
            WidgetAction::TogglePauseHook => {
                let next_paused = !self.ctx.hook.is_paused();
                self.ctx.hook.set_paused(next_paused);
                (self.ctx.on_pause_changed)(next_paused);
                self.status_hint = if next_paused {
                    "已暂停全局热键与鼠标监听".to_string()
                } else {
                    "已恢复全局热键与鼠标监听".to_string()
                };
                self.request_paint();
            }
            WidgetAction::OpenConfigDir => {
                let dir = resolve_config_dir(&self.ctx.config_path);
                return Some(PendingSettingsModal::OpenConfigDir {
                    owner: self.hwnd,
                    dir,
                });
            }
            WidgetAction::BackupConfig => {
                return Some(PendingSettingsModal::BackupConfig { owner: self.hwnd });
            }
            WidgetAction::ResetAppearanceAndTrigger => {
                return Some(PendingSettingsModal::ResetDefaults { owner: self.hwnd });
            }
            WidgetAction::SetTheme(t) => {
                self.ctx.config.lock().appearance.theme = t;
                self.save_and_notify();
            }
            WidgetAction::SetGlassMode(enabled) => {
                self.ctx.config.lock().appearance.glass_mode = enabled;
                self.status_hint = if enabled {
                    "已切换为液态玻璃材质".to_string()
                } else {
                    "已切换为纯净纸面材质".to_string()
                };
                self.save_and_notify();
            }
            WidgetAction::SetSubmenuStyle(style) => {
                self.ctx.config.lock().appearance.submenu_style = style;
                self.status_hint = match style {
                    SubmenuStyle::SatelliteIsland => {
                        "已切换二级菜单为「侧翼浮岛」（悬停直出）".to_string()
                    }
                    SubmenuStyle::OrbitalArc => {
                        "已切换二级菜单为「同心外环」（悬停沿外环展开独立胶囊）".to_string()
                    }
                    SubmenuStyle::DrilldownArc => {
                        "已切换二级菜单为「退场弧形」（点击钻入，右键/返回退回）".to_string()
                    }
                };
                self.save_and_notify();
            }
            WidgetAction::PickCenterImage => {
                return Some(PendingSettingsModal::PickCenterImage { owner: self.hwnd });
            }
            WidgetAction::ResetCenterImage => {
                self.ctx.config.lock().appearance.center_image_path = None;
                self.status_hint = "已恢复默认 OneRing 几何环".to_string();
                self.save_and_notify();
            }
            WidgetAction::AdjustInnerRadius(d) => {
                let mut cfg = self.ctx.config.lock();
                cfg.appearance.inner_radius = (cfg.appearance.inner_radius as i32 + d).clamp(76, 148) as u32;
                drop(cfg);
                self.save_and_notify();
            }
            WidgetAction::AdjustOuterGap(d) => {
                let mut cfg = self.ctx.config.lock();
                cfg.appearance.outer_gap = (cfg.appearance.outer_gap as i32 + d).clamp(26, 96) as u32;
                drop(cfg);
                self.save_and_notify();
            }
            WidgetAction::AdjustSlotsPerPage(d) => {
                let mut cfg = self.ctx.config.lock();
                cfg.appearance.slots_per_page = (cfg.appearance.slots_per_page as i32 + d).clamp(6, 16) as u32;
                drop(cfg);
                self.save_and_notify();
            }
            WidgetAction::ToggleScrollByPage => {
                let mut cfg = self.ctx.config.lock();
                cfg.appearance.scroll_by_page = !cfg.appearance.scroll_by_page;
                drop(cfg);
                self.save_and_notify();
            }
            WidgetAction::TogglePreviewEnabled => {
                let mut cfg = self.ctx.config.lock();
                cfg.appearance.preview_enabled = !cfg.appearance.preview_enabled;
                drop(cfg);
                self.save_and_notify();
            }
            WidgetAction::ToggleShowHoverName => {
                let mut cfg = self.ctx.config.lock();
                cfg.appearance.show_hover_name = !cfg.appearance.show_hover_name;
                let enabled = cfg.appearance.show_hover_name;
                drop(cfg);
                self.status_hint = if enabled {
                    "已开启悬停内环显示名称标签".to_string()
                } else {
                    "已关闭悬停内环名称标签".to_string()
                };
                self.save_and_notify();
            }
            WidgetAction::SetPreviewSize(pw, ph) => {
                let mut cfg = self.ctx.config.lock();
                cfg.appearance.preview_width = pw;
                cfg.appearance.preview_height = ph;
                drop(cfg);
                self.status_hint = format!("已切换窗口预览缩略图尺寸为 {pw}×{ph}");
                self.save_and_notify();
            }
            WidgetAction::SelectSlot { slot_id, parent_id } => {
                self.selected_slot_id = Some(slot_id);
                self.selected_parent_id = parent_id;
                self.request_paint();
            }
            WidgetAction::ToggleExpandParent(pid) => {
                if !self.expanded_parents.remove(&pid) {
                    self.expanded_parents.insert(pid);
                }
                self.request_paint();
            }
            WidgetAction::MoveSelectedSlot(delta) => {
                let Some(sel) = self.selected_slot_id.clone() else {
                    return None;
                };
                let mut changed = false;
                {
                    let mut cfg = self.ctx.config.lock();
                    let list = if let Some(pid) = self.selected_parent_id.as_deref() {
                        cfg.slots.iter_mut().find(|s| s.id == pid).map(|p| &mut p.children)
                    } else {
                        Some(&mut cfg.slots)
                    };
                    if let Some(items) = list {
                        if let Some(idx) = items.iter().position(|s| s.id == sel) {
                            let target = (idx as isize + delta as isize)
                                .clamp(0, items.len().saturating_sub(1) as isize) as usize;
                            if target != idx {
                                items.swap(idx, target);
                                changed = true;
                            }
                        }
                    }
                }
                if changed {
                    self.save_and_notify();
                }
            }
            WidgetAction::RenameSelectedSlot => {
                let Some(sel) = self.selected_slot_id.clone() else {
                    self.status_hint = "请先选择一个槽位".to_string();
                    self.request_paint();
                    return None;
                };
                let cur_label = self
                    .ctx
                    .config
                    .lock()
                    .slots
                    .iter()
                    .flat_map(|s| std::iter::once(s).chain(s.children.iter()))
                    .find(|s| s.id == sel)
                    .map(|s| s.label.clone());
                if let Some(old) = cur_label {
                    return Some(PendingSettingsModal::RenameSlot {
                        owner: self.hwnd,
                        slot_id: sel,
                        current_label: old,
                    });
                }
            }
            WidgetAction::UngroupSelectedSlot => {
                let (Some(sel), Some(pid)) = (self.selected_slot_id.clone(), self.selected_parent_id.clone()) else {
                    self.status_hint = "请先展开分组并选中子应用".to_string();
                    self.request_paint();
                    return None;
                };
                let ok = ungroup_child_slot(&mut self.ctx.config.lock().slots, &pid, &sel, None).is_ok();
                if ok {
                    self.selected_parent_id = None;
                    self.status_hint = "已移出为内环主槽位".to_string();
                    self.save_and_notify();
                }
            }
            WidgetAction::RemoveSelectedSlot => {
                let Some(sel) = self.selected_slot_id.clone() else {
                    return None;
                };
                let removed = remove_slot_with_snapshot(&mut self.ctx.config.lock().slots, &sel);
                if let Some(snap) = removed {
                    self.selected_slot_id = None;
                    self.selected_parent_id = None;
                    self.status_hint = format!("已移除「{}」", snap.slot.label);
                    self.save_and_notify();
                }
            }
            WidgetAction::AddSlotFromDialog => {
                return Some(PendingSettingsModal::AddSlot { owner: self.hwnd });
            }
            WidgetAction::AddChildSlotFromDialog => {
                let parent_id = self
                    .selected_parent_id
                    .clone()
                    .or_else(|| self.selected_slot_id.clone());
                let Some(pid) = parent_id else {
                    self.status_hint = "请先选择一个主槽位作为分组父项".to_string();
                    self.request_paint();
                    return None;
                };
                return Some(PendingSettingsModal::AddChildSlot {
                    owner: self.hwnd,
                    parent_id: pid,
                });
            }
            WidgetAction::ToggleRecordWakeHotkey => {
                let Some(sel) = self.selected_slot_id.clone() else {
                    self.status_hint = "请先选择一个应用槽位".to_string();
                    self.request_paint();
                    return None;
                };
                let is_launch_app = {
                    let cfg = self.ctx.config.lock();
                    find_slot_in_list(&cfg.slots, &sel)
                        .is_some_and(|s| matches!(s.action, SlotAction::LaunchApp { .. }))
                };
                if !is_launch_app {
                    self.status_hint = "仅应用程序槽位支持配置托盘唤醒热键".to_string();
                    self.request_paint();
                    return None;
                }
                if self.recording_wake_slot_id.as_deref() == Some(sel.as_str()) {
                    self.stop_recording();
                    self.status_hint = "已取消唤醒热键录制".to_string();
                } else {
                    self.recording_hotkey = false;
                    self.recording_wake_slot_id = Some(sel);
                    self.begin_recording_pause();
                    self.status_hint = "请按下该应用的托盘唤醒热键（如 Ctrl+Alt+Z，Esc 取消）".to_string();
                }
                self.request_paint();
            }
            WidgetAction::ClearWakeHotkey => {
                let Some(sel) = self.selected_slot_id.clone() else {
                    return None;
                };
                let changed = {
                    let mut cfg = self.ctx.config.lock();
                    if let Some(slot) = find_slot_in_list_mut(&mut cfg.slots, &sel) {
                        if let SlotAction::LaunchApp { wake_hotkey, .. } = &mut slot.action {
                            wake_hotkey.take().is_some()
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                };
                if changed {
                    self.status_hint = "已清除该槽位的自定义唤醒热键".to_string();
                    self.save_and_notify();
                }
            }
            WidgetAction::PickSlotIconFromDialog => {
                let Some(sel) = self.selected_slot_id.clone() else {
                    self.status_hint = "请先选择一个槽位".to_string();
                    self.request_paint();
                    return None;
                };
                return Some(PendingSettingsModal::PickSlotIcon {
                    owner: self.hwnd,
                    slot_id: sel,
                });
            }
            WidgetAction::ResetSlotIcon => {
                let Some(sel) = self.selected_slot_id.clone() else {
                    return None;
                };
                let changed = {
                    let mut cfg = self.ctx.config.lock();
                    if cfg.slot_source == SlotSourceMode::Stacky {
                        if let Some(cat_name) = stacky_category_name_from_slot_id(&sel) {
                            cfg.stacky.category_icons.remove(cat_name).is_some()
                        } else {
                            false
                        }
                    } else if let Some(slot) = find_slot_in_list_mut(&mut cfg.slots, &sel) {
                        slot.icon_path.take().is_some()
                    } else {
                        false
                    }
                };
                if changed {
                    self.status_hint = "已恢复默认图标".to_string();
                    self.save_and_notify();
                }
            }
            WidgetAction::SetSlotSource(mode) => {
                if mode == SlotSourceMode::Stacky && !self.is_stacky_ready() {
                    self.status_hint = "未检测到有效 Stacky 配置文件，请先安装或手动选择路径".to_string();
                    self.request_paint();
                    return None;
                }
                let changed = {
                    let mut cfg = self.ctx.config.lock();
                    if cfg.slot_source != mode {
                        cfg.slot_source = mode;
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    self.selected_slot_id = None;
                    self.selected_parent_id = None;
                    self.scroll_y = 0.0;
                    self.status_hint = match mode {
                        SlotSourceMode::Standalone => "已切换为 OneRing 独立模式".to_string(),
                        SlotSourceMode::Stacky => "已切换为 Stacky 分类只读映射模式".to_string(),
                    };
                    self.save_and_notify();
                }
            }
            WidgetAction::ToggleStackyHideEmpty => {
                {
                    let mut cfg = self.ctx.config.lock();
                    cfg.stacky.hide_empty_folders = !cfg.stacky.hide_empty_folders;
                }
                self.status_hint = "已更新空分类显示策略".to_string();
                self.save_and_notify();
            }
            WidgetAction::ToggleStackyShowOpenFolder => {
                {
                    let mut cfg = self.ctx.config.lock();
                    cfg.stacky.show_open_folder_entry = !cfg.stacky.show_open_folder_entry;
                }
                self.status_hint = "已更新二级菜单目录入口设置".to_string();
                self.save_and_notify();
            }
            WidgetAction::PickStackyConfigFromDialog => {
                return Some(PendingSettingsModal::PickStackyConfig { owner: self.hwnd });
            }
            WidgetAction::ResetStackyConfigPath => {
                {
                    let mut cfg = self.ctx.config.lock();
                    cfg.stacky.config_path = None;
                }
                self.status_hint = "已恢复默认 Stacky 配置文件路径".to_string();
                self.save_and_notify();
            }
            WidgetAction::RefreshStackyNow => {
                self.refresh_stacky_cache();
                let (is_stacky, has_custom_path) = {
                    let cfg = self.ctx.config.lock();
                    (
                        cfg.slot_source == SlotSourceMode::Stacky,
                        cfg.stacky
                            .config_path
                            .as_deref()
                            .is_some_and(|s| !s.trim().is_empty()),
                    )
                };
                if let Some(ref st) = self.stacky_status {
                    let (_, msg) =
                        format_stacky_status_presentation(is_stacky, has_custom_path, Some(st));
                    self.status_hint = if st.error.is_some() {
                        msg
                    } else {
                        format!(
                            "已同步 Stacky：{} 个分类 · {} 个子项",
                            st.category_count, st.item_count
                        )
                    };
                }
                (self.ctx.on_config_changed)();
                self.request_paint();
            }
            WidgetAction::OpenSelectedStackyFolder => {
                let target = self
                    .selected_slot_id
                    .as_deref()
                    .and_then(|id| find_slot_in_list(&self.stacky_preview_slots, id))
                    .and_then(|slot| match &slot.action {
                        SlotAction::OpenPath { path } => Some(PathBuf::from(path)),
                        SlotAction::LaunchApp { target, .. } => {
                            Path::new(target).parent().map(Path::to_path_buf)
                        }
                        _ => None,
                    });
                if let Some(path) = target {
                    return Some(PendingSettingsModal::OpenFolderPath {
                        owner: self.hwnd,
                        path,
                    });
                }
            }
            WidgetAction::SetSearchEngineMode(mode) => {
                if mode == SearchEngineMode::FileButler && !self.is_filebutler_ready() {
                    self.status_hint = "未检测到 FileButler 索引库，请先安装或点击下方手动指定目录".to_string();
                    self.request_paint();
                    return None;
                }
                let changed = {
                    let mut cfg = self.ctx.config.lock();
                    if cfg.quick_search.engine != mode {
                        cfg.quick_search.engine = mode;
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    self.save_and_notify();
                    self.refresh_filebutler_cache();
                    let effective = self.effective_search_engine(mode);
                    self.status_hint = match (mode, effective) {
                        (SearchEngineMode::Auto, EffectiveSearchEngine::FileButler) => {
                            "检索引擎：自动（当前已命中 FileButler 全盘库）".to_string()
                        }
                        (SearchEngineMode::Auto, EffectiveSearchEngine::Builtin) => {
                            "检索引擎：自动（未检测到 FileButler，已启用独立极速）".to_string()
                        }
                        (SearchEngineMode::Builtin, _) => {
                            "已切换为 OneRing 独立极速检索".to_string()
                        }
                        (SearchEngineMode::FileButler, _) => {
                            "已切换为 FileButler 全盘只读检索".to_string()
                        }
                    };
                    self.request_paint();
                }
            }
            WidgetAction::PickQuickSearchExtraRootFromDialog => {
                return Some(PendingSettingsModal::PickQuickSearchExtraRoot { owner: self.hwnd });
            }
            WidgetAction::PickQuickSearchIndexDirFromDialog => {
                return Some(PendingSettingsModal::PickQuickSearchIndexDir { owner: self.hwnd });
            }
            WidgetAction::ToggleQuickSearchIncludeDefaultRoots => {
                let (enabled, hash_changed, has_extra) = {
                    let mut cfg = self.ctx.config.lock();
                    let prev_roots = scan_roots_for_config(&cfg.quick_search);
                    let prev_hash = compute_roots_signature_with_mode(
                        &prev_roots,
                        cfg.quick_search.max_depth.clamp(1, 12),
                        cfg.quick_search.max_entries.clamp(5_000, 300_000),
                        cfg.quick_search.include_default_roots,
                    );
                    cfg.quick_search.include_default_roots =
                        !cfg.quick_search.include_default_roots;
                    let next_roots = scan_roots_for_config(&cfg.quick_search);
                    let next_hash = compute_roots_signature_with_mode(
                        &next_roots,
                        cfg.quick_search.max_depth.clamp(1, 12),
                        cfg.quick_search.max_entries.clamp(5_000, 300_000),
                        cfg.quick_search.include_default_roots,
                    );
                    (
                        cfg.quick_search.include_default_roots,
                        prev_hash != next_hash,
                        !cfg.quick_search.extra_roots.is_empty(),
                    )
                };
                self.save_and_notify();
                if hash_changed {
                    self.mark_quick_scanning();
                    notify_quick_roots_changed();
                }
                self.status_hint = if enabled {
                    "已开启默认用户目录扫描，正在后台同步索引…".to_string()
                } else if has_extra {
                    "已关闭默认目录，仅扫描自定义追加目录…".to_string()
                } else {
                    "已关闭默认目录，请添加至少一个自定义检索目录".to_string()
                };
                self.request_paint();
            }
            WidgetAction::ResetQuickSearchIndexDir => {
                return Some(PendingSettingsModal::ResetQuickSearchIndexDir);
            }
            WidgetAction::ClearQuickSearchExtraRoots => {
                let (had_items, hash_changed) = {
                    let mut cfg = self.ctx.config.lock();
                    if cfg.quick_search.extra_roots.is_empty() {
                        (false, false)
                    } else {
                        let prev_roots = scan_roots_for_config(&cfg.quick_search);
                        let prev_hash = compute_roots_signature_with_mode(
                            &prev_roots,
                            cfg.quick_search.max_depth.clamp(1, 12),
                            cfg.quick_search.max_entries.clamp(5_000, 300_000),
                            cfg.quick_search.include_default_roots,
                        );
                        cfg.quick_search.extra_roots.clear();
                        let next_roots = scan_roots_for_config(&cfg.quick_search);
                        let next_hash = compute_roots_signature_with_mode(
                            &next_roots,
                            cfg.quick_search.max_depth.clamp(1, 12),
                            cfg.quick_search.max_entries.clamp(5_000, 300_000),
                            cfg.quick_search.include_default_roots,
                        );
                        (true, prev_hash != next_hash)
                    }
                };
                if had_items {
                    self.save_and_notify();
                    if hash_changed {
                        self.status_hint = "已清空自定义追加目录，正在后台重建索引…".to_string();
                        self.mark_quick_scanning();
                        notify_quick_roots_changed();
                    } else {
                        self.status_hint = "已清空自定义追加目录（索引范围未变化）".to_string();
                    }
                    self.request_paint();
                } else {
                    self.status_hint = "当前没有自定义追加目录".to_string();
                    self.request_paint();
                }
            }
            WidgetAction::RefreshFileButlerNow => {
                let (mode, data_dir, exe_path) = {
                    let cfg = self.ctx.config.lock();
                    (
                        cfg.quick_search.engine,
                        cfg.filebutler.data_dir.clone(),
                        cfg.filebutler.exe_path.clone(),
                    )
                };
                let prev_db_exists = self
                    .filebutler_status
                    .as_ref()
                    .is_some_and(|s| s.db_exists);
                let probed = probe_filebutler_status(data_dir.as_deref(), exe_path.as_deref());
                let db_changed = probed.db_exists != prev_db_exists;
                self.filebutler_status = Some(probed);
                if db_changed && mode == SearchEngineMode::Auto {
                    notify_search_engine_config_changed();
                }
                let effective = self.effective_search_engine(mode);
                match effective {
                    EffectiveSearchEngine::Builtin => {
                        self.status_hint = "正在后台重建独立极速索引快照…".to_string();
                        self.mark_quick_scanning();
                        request_quick_index_rebuild();
                    }
                    EffectiveSearchEngine::FileButler => {
                        self.quick_search_status = Some(current_quick_search_status(
                            &self.ctx.config.lock().quick_search,
                        ));
                        if let Some(ref st) = self.filebutler_status {
                            self.status_hint = if let Some(ref err) = st.error {
                                err.clone()
                            } else {
                                format!(
                                    "已同步 FileButler：{} 个已索引文件",
                                    format_count_commas(st.indexed_count)
                                )
                            };
                        }
                    }
                }
                self.request_paint();
            }
            WidgetAction::PickFileButlerDataDirFromDialog => {
                return Some(PendingSettingsModal::PickFileButlerDataDir { owner: self.hwnd });
            }
            WidgetAction::ResetFileButlerDataDir => {
                {
                    let mut cfg = self.ctx.config.lock();
                    cfg.filebutler.data_dir = None;
                }
                self.status_hint = "已恢复自动探测 FileButler 数据目录".to_string();
                self.save_and_notify();
                self.refresh_filebutler_cache();
                self.request_paint();
            }
            WidgetAction::PickFileButlerExeFromDialog => {
                return Some(PendingSettingsModal::PickFileButlerExe { owner: self.hwnd });
            }
            WidgetAction::ResetFileButlerExePath => {
                {
                    let mut cfg = self.ctx.config.lock();
                    cfg.filebutler.exe_path = None;
                }
                self.status_hint = "已恢复自动探测 FileButler 主程序路径".to_string();
                self.save_and_notify();
                self.refresh_filebutler_cache();
                self.request_paint();
            }
            WidgetAction::ToggleFileButlerTypeToSearch => {
                let enabled = {
                    let mut cfg = self.ctx.config.lock();
                    cfg.filebutler.type_to_search = !cfg.filebutler.type_to_search;
                    cfg.filebutler.type_to_search
                };
                self.status_hint = if enabled {
                    "已开启：轮盘展开时直接打字呼出文件检索".to_string()
                } else {
                    "已关闭轮盘打字呼出文件检索".to_string()
                };
                self.save_and_notify();
            }
            WidgetAction::AddFileButlerSearchSlot => {
                let result_msg = {
                    let mut cfg = self.ctx.config.lock();
                    if cfg.slot_source != SlotSourceMode::Standalone {
                        Err("当前处于 Stacky 只读模式，请先切换为独立模式再添加轮盘槽位".to_string())
                    } else if has_filebutler_search_slot(&cfg.slots) {
                        Err("主轮盘中已存在「文件检索」槽位，无需重复添加".to_string())
                    } else {
                        cfg.slots.push(build_filebutler_search_slot());
                        Ok("已将「文件检索」槽位添加到主轮盘".to_string())
                    }
                };
                match result_msg {
                    Ok(msg) => {
                        self.status_hint = msg;
                        self.save_and_notify();
                    }
                    Err(msg) => {
                        self.status_hint = msg;
                        self.request_paint();
                    }
                }
            }
            WidgetAction::TestOpenFileButlerSearch => {
                return Some(PendingSettingsModal::TestOpenFileButlerSearch);
            }
            WidgetAction::CheckForUpdate => {
                return Some(PendingSettingsModal::CheckForUpdate);
            }
        }
        None
    }

    fn refresh_running_apps(&mut self) {
        let mut seen = std::collections::HashSet::new();
        let mut apps = Vec::new();
        for win in enumerate_user_windows() {
            let exe = win.exe_name.trim().to_ascii_lowercase();
            if exe.is_empty() || exe == "onering.exe" {
                continue;
            }
            if seen.insert(exe.clone()) {
                apps.push((exe, win.title));
            }
        }
        apps.sort_by(|a, b| a.0.cmp(&b.0));
        self.running_apps = apps;
    }

    fn add_exempt_exe_entry(&mut self, raw: &str) {
        let Some(exe) = normalize_exempt_exe_input(raw) else {
            self.status_hint = "请输入有效的进程名（例如 cs2.exe）".to_string();
            self.request_paint();
            return;
        };
        let mut cfg = self.ctx.config.lock();
        if cfg.trigger.exempt_list.iter().any(|item| item.eq_ignore_ascii_case(&exe)) {
            drop(cfg);
            self.status_hint = format!("「{exe}」已在名单中");
            self.request_paint();
            return;
        }
        cfg.trigger.exempt_list.push(exe.clone());
        drop(cfg);
        self.selected_exempt_exe = Some(exe.clone());
        self.status_hint = format!("已加入名单：{exe}");
        self.save_and_notify();
    }

    fn handle_record_key(&mut self, vk: u32) {
        if !self.is_recording_any() {
            return;
        }
        if vk == VK_ESCAPE.0 as u32 {
            self.stop_recording();
            self.status_hint = "已取消热键录制".to_string();
            self.request_paint();
            return;
        }
        // 忽略纯修饰键自身按下
        if matches!(
            vk as u16,
            x if x == VK_CONTROL.0
                || x == VK_LCONTROL.0
                || x == VK_RCONTROL.0
                || x == VK_MENU.0
                || x == VK_LMENU.0
                || x == VK_RMENU.0
                || x == VK_SHIFT.0
                || x == VK_LSHIFT.0
                || x == VK_RSHIFT.0
                || x == VK_LWIN.0
                || x == VK_RWIN.0
        ) {
            return;
        }

        let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };
        let alt = unsafe { (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0 };
        let shift = unsafe { (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 };
        let win = unsafe {
            (GetKeyState(VK_LWIN.0 as i32) as u16 & 0x8000) != 0
                || (GetKeyState(VK_RWIN.0 as i32) as u16 & 0x8000) != 0
        };
        let is_fn_key = (112..=123).contains(&vk); // F1-F12

        if !ctrl && !alt && !shift && !win && !is_fn_key {
            self.status_hint = "普通按键需配合 Ctrl/Alt/Shift/Win，或直接使用 F1-F12".to_string();
            self.request_paint();
            return;
        }

        let mut parts = Vec::new();
        if ctrl {
            parts.push("Ctrl".to_string());
        }
        if alt {
            parts.push("Alt".to_string());
        }
        if shift {
            parts.push("Shift".to_string());
        }
        if win {
            parts.push("Win".to_string());
        }
        parts.push(vk_to_display(vk));
        let display = parts.join("+");
        let binding = HotkeyBinding {
            ctrl,
            alt,
            shift,
            win,
            key_code: vk,
            display: display.clone(),
        };

        if let Some(slot_id) = self.recording_wake_slot_id.clone() {
            let updated = {
                let mut cfg = self.ctx.config.lock();
                if let Some(slot) = find_slot_in_list_mut(&mut cfg.slots, &slot_id) {
                    if let SlotAction::LaunchApp { wake_hotkey, .. } = &mut slot.action {
                        *wake_hotkey = Some(binding);
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            };
            self.stop_recording();
            if updated {
                self.status_hint = format!("已设置槽位唤醒热键：{display}");
                self.save_and_notify();
            } else {
                self.request_paint();
            }
            return;
        }

        {
            let mut cfg = self.ctx.config.lock();
            cfg.trigger.kind = TriggerKind::Hotkey;
            cfg.trigger.hotkey = binding;
        }
        self.stop_recording();
        self.status_hint = format!("已更新快捷键：{display}");
        self.save_and_notify();
    }
}

fn pt_in_rect(pt: (f32, f32), r: D2D_RECT_F) -> bool {
    pt.0 >= r.left && pt.0 <= r.right && pt.1 >= r.top && pt.1 <= r.bottom
}

fn clip_rect_y(r: D2D_RECT_F, min_y: f32, max_y: f32) -> Option<D2D_RECT_F> {
    let top = r.top.max(min_y);
    let bottom = r.bottom.min(max_y);
    if bottom <= top {
        None
    } else {
        Some(D2D_RECT_F {
            left: r.left,
            top,
            right: r.right,
            bottom,
        })
    }
}

fn format_center_image_display(path: Option<&str>) -> String {
    let Some(raw) = path.map(str::trim).filter(|s| !s.is_empty()) else {
        return "默认 OneRing 几何环".to_string();
    };
    std::path::Path::new(raw)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| raw.to_string())
}

fn open_file_dialog_with_filter(owner: HWND, filter_spec: &str) -> Option<String> {
    let mut file_buf = vec![0u16; 1024];
    let filter: Vec<u16> = filter_spec.encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    let ok = unsafe { GetOpenFileNameW(&mut ofn).as_bool() };
    if ok {
        let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
        let s = String::from_utf16_lossy(&file_buf[..end]);
        if s.is_empty() { None } else { Some(s) }
    } else {
        None
    }
}

fn open_file_dialog(owner: HWND) -> Option<String> {
    open_file_dialog_with_filter(
        owner,
        "应用与快捷方式 (*.exe;*.lnk)\0*.exe;*.lnk\0所有文件 (*.*)\0*.*\0\0",
    )
}

fn open_center_image_dialog(owner: HWND) -> Option<String> {
    open_file_dialog_with_filter(
        owner,
        "图片文件 (*.png;*.jpg;*.jpeg;*.bmp;*.ico)\0*.png;*.jpg;*.jpeg;*.bmp;*.ico\0所有文件 (*.*)\0*.*\0\0",
    )
}

fn find_slot_in_list<'a>(slots: &'a [RingSlot], id: &str) -> Option<&'a RingSlot> {
    for s in slots {
        if s.id == id {
            return Some(s);
        }
        if let Some(child) = s.children.iter().find(|c| c.id == id) {
            return Some(child);
        }
    }
    None
}

fn find_slot_in_list_mut<'a>(slots: &'a mut [RingSlot], id: &str) -> Option<&'a mut RingSlot> {
    for s in slots {
        if s.id == id {
            return Some(s);
        }
        if let Some(child) = s.children.iter_mut().find(|c| c.id == id) {
            return Some(child);
        }
    }
    None
}

fn format_slot_target_summary(action: &SlotAction) -> String {
    match action {
        SlotAction::LaunchApp { target, .. } => target.clone(),
        SlotAction::OpenPath { path } => path.clone(),
        SlotAction::ModuleAction { module_id, action, .. } => format!("模块:{module_id}/{action}"),
    }
}

fn open_slot_icon_dialog(owner: HWND) -> Option<String> {
    open_file_dialog_with_filter(
        owner,
        "图标与程序 (*.ico;*.png;*.jpg;*.exe)\0*.ico;*.png;*.jpg;*.exe\0所有文件 (*.*)\0*.*\0\0",
    )
}

fn open_stacky_config_dialog(owner: HWND) -> Option<String> {
    open_file_dialog_with_filter(
        owner,
        "Stacky 配置文件 (*.json)\0*.json\0所有文件 (*.*)\0*.*\0\0",
    )
}

fn open_filebutler_catalog_dir_dialog(owner: HWND) -> Option<String> {
    let picked = open_file_dialog_with_filter(
        owner,
        "FileButler 索引库 (catalog.db)\0catalog.db;*.db\0所有文件 (*.*)\0*.*\0\0",
    )?;
    let p = Path::new(&picked);
    if p.is_file() {
        p.parent().map(|d| d.to_string_lossy().into_owned())
    } else {
        Some(picked)
    }
}

fn open_filebutler_exe_dialog(owner: HWND) -> Option<String> {
    open_file_dialog_with_filter(
        owner,
        "FileButler 主程序 (*.exe)\0*.exe\0所有文件 (*.*)\0*.*\0\0",
    )
}

fn open_folder_dialog(owner: HWND, title_text: &str) -> Option<String> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().ok()?;
        dialog
            .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR)
            .ok()?;
        let title = HSTRING::from(title_text);
        let _ = dialog.SetTitle(&title);
        if dialog.Show(owner).is_err() {
            return None;
        }
        let item = dialog.GetResult().ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const c_void));
        path_str.filter(|s| !s.trim().is_empty())
    }
}

fn normalize_exempt_exe_input(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return None;
    }
    let name = std::path::Path::new(trimmed)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(trimmed)
        .trim()
        .to_ascii_lowercase();
    if name.is_empty() {
        return None;
    }
    if name.ends_with(".exe") {
        Some(name)
    } else if !name.contains('.') {
        Some(format!("{name}.exe"))
    } else {
        Some(name)
    }
}

fn open_exempt_exe_dialog(owner: HWND) -> Option<String> {
    open_file_dialog_with_filter(
        owner,
        "可执行程序 (*.exe)\0*.exe\0所有文件 (*.*)\0*.*\0\0",
    )
}

fn save_backup_dialog(owner: HWND) -> Option<String> {
    let mut file_buf = vec![0u16; 1024];
    let default_name: Vec<u16> = "OneRing-backup.json".encode_utf16().collect();
    let copy_len = default_name.len().min(file_buf.len().saturating_sub(1));
    file_buf[..copy_len].copy_from_slice(&default_name[..copy_len]);

    let filter: Vec<u16> = "JSON 配置文件 (*.json)\0*.json\0所有文件 (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrDefExt: w!("json"),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    let ok = unsafe { GetSaveFileNameW(&mut ofn).as_bool() };
    if ok {
        let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
        let s = String::from_utf16_lossy(&file_buf[..end]);
        if s.is_empty() { None } else { Some(s) }
    } else {
        None
    }
}

/// 解析配置文件所在目录；对纯相对文件名（`parent() == Some("")`）安全回退到 `.`。
fn resolve_config_dir(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StackyDotTone {
    Ok,
    Muted,
    Danger,
}

/// 生成「数据源联动 · Stacky」状态圆点与摘要文案，确保独立模式下未安装 Stacky 不误报红错。
fn format_stacky_status_presentation(
    is_stacky_mode: bool,
    has_custom_path: bool,
    status: Option<&StackyStatusSummary>,
) -> (StackyDotTone, String) {
    let Some(st) = status else {
        return (StackyDotTone::Muted, "未探测配置文件状态".to_string());
    };
    if let Some(ref err) = st.error {
        let is_not_found = err.contains("未找到 Stacky 配置文件");
        if !is_stacky_mode {
            let msg = if is_not_found && has_custom_path {
                "未找到指定的 Stacky 配置文件（独立模式不受影响）".to_string()
            } else if is_not_found {
                "未检测到 Stacky（可选联动，不影响独立使用）".to_string()
            } else {
                "Stacky 配置暂不可用（独立模式不受影响）".to_string()
            };
            return (StackyDotTone::Muted, msg);
        }
        let msg = if is_not_found && has_custom_path {
            "未找到指定的 Stacky 配置文件，请重新选择或恢复默认".to_string()
        } else if is_not_found {
            "未找到默认 Stacky 配置文件，请确认已安装或手动指定".to_string()
        } else {
            err.clone()
        };
        return (StackyDotTone::Danger, msg);
    }

    if is_stacky_mode {
        (
            StackyDotTone::Ok,
            format!(
                "已接入 · {} 个分类 / {} 个子项（呼出自动热同步）",
                st.category_count, st.item_count
            ),
        )
    } else {
        (
            StackyDotTone::Muted,
            format!("已就绪 · 检测到 {} 个分类 / {} 个子项", st.category_count, st.item_count),
        )
    }
}

/// 仅将「外观与材质」及「常规与触发」恢复为出厂默认值，完整保留用户的 `slots` 与 `modules`。
fn reset_appearance_and_trigger_defaults(cfg: &mut AppConfig) {
    cfg.appearance = AppearanceConfig::default();
    cfg.trigger = TriggerConfig::default();
    cfg.normalize();
}

/// 高 DPI 清晰 `Microsoft YaHei UI` 原生单行输入弹窗（支持完整中文 IME、`Enter` 提交、`Esc` 取消）。
fn prompt_rename_dialog(owner: HWND, current: &str) -> Option<String> {
    prompt_text_dialog(owner, "重命名槽位", current)
}

pub(crate) fn prompt_text_dialog(owner: HWND, title: &str, current: &str) -> Option<String> {
    struct DlgState {
        edit: HWND,
        result: Option<String>,
        done: bool,
    }
    thread_local! {
        static DLG: RefCell<Option<DlgState>> = const { RefCell::new(None) };
    }

    unsafe extern "system" fn dlg_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match msg {
            WM_SETCURSOR => {
                if wparam.0 == hwnd.0 as usize && ((lparam.0 & 0xFFFF) as u16 as u32) == HTCLIENT {
                    if let Ok(cur) = LoadCursorW(None, IDC_ARROW) {
                        SetCursor(cur);
                    }
                    LRESULT(1)
                } else {
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as usize;
                if id == IDOK.0 as usize {
                    DLG.with(|c| {
                        if let Some(st) = c.borrow_mut().as_mut() {
                            let len = GetWindowTextLengthW(st.edit);
                            let mut buf = vec![0u16; len.max(0) as usize + 1];
                            let got = GetWindowTextW(st.edit, &mut buf);
                            st.result = Some(String::from_utf16_lossy(&buf[..got.max(0) as usize]));
                            st.done = true;
                        }
                    });
                    let _ = DestroyWindow(hwnd);
                    return LRESULT(0);
                } else if id == 2 {
                    DLG.with(|c| {
                        if let Some(st) = c.borrow_mut().as_mut() {
                            st.done = true;
                        }
                    });
                    let _ = DestroyWindow(hwnd);
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_CLOSE => {
                DLG.with(|c| {
                    if let Some(st) = c.borrow_mut().as_mut() {
                        st.done = true;
                    }
                });
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe {
        let hinst = GetModuleHandleW(None).ok()?;
        let cls = w!("OneRingRenameDlg");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(dlg_proc),
            hInstance: hinst.into(),
            lpszClassName: cls,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(6 as *mut c_void), // COLOR_WINDOW+1
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let dpi = GetDpiForWindow(owner).max(96) as f32 / 96.0;
        let dw = (360.0 * dpi).round() as i32;
        let dh = (150.0 * dpi).round() as i32;

        let mut owner_rc = RECT::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(owner, &mut owner_rc);
        let dx = (owner_rc.left + owner_rc.right - dw) / 2;
        let dy = (owner_rc.top + owner_rc.bottom - dh) / 2;

        let title_w = HSTRING::from(title);
        let dlg = CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            cls,
            PCWSTR(title_w.as_ptr()),
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            dx,
            dy,
            dw,
            dh,
            owner,
            None,
            hinst,
            None,
        )
        .ok()?;

        let font: HFONT = CreateFontW(
            -(14.0 * dpi).round() as i32,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            w!("Microsoft YaHei UI"),
        );

        let edit = CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            (18.0 * dpi).round() as i32,
            (20.0 * dpi).round() as i32,
            (308.0 * dpi).round() as i32,
            (30.0 * dpi).round() as i32,
            dlg,
            None,
            hinst,
            None,
        )
        .ok()?;
        let _ = SendMessageW(edit, 0x0030, WPARAM(font.0 as usize), LPARAM(1)); // WM_SETFONT
        let init_w = HSTRING::from(current);
        let _ = SetWindowTextW(edit, PCWSTR(init_w.as_ptr()));

        let ok_btn = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("确定"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            (166.0 * dpi).round() as i32,
            (66.0 * dpi).round() as i32,
            (76.0 * dpi).round() as i32,
            (30.0 * dpi).round() as i32,
            dlg,
            windows::Win32::UI::WindowsAndMessaging::HMENU(IDOK.0 as usize as *mut c_void),
            hinst,
            None,
        )
        .ok()?;
        let cancel_btn = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("取消"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            (250.0 * dpi).round() as i32,
            (66.0 * dpi).round() as i32,
            (76.0 * dpi).round() as i32,
            (30.0 * dpi).round() as i32,
            dlg,
            windows::Win32::UI::WindowsAndMessaging::HMENU(2usize as *mut c_void),
            hinst,
            None,
        )
        .ok()?;
        let _ = SendMessageW(ok_btn, 0x0030, WPARAM(font.0 as usize), LPARAM(1));
        let _ = SendMessageW(cancel_btn, 0x0030, WPARAM(font.0 as usize), LPARAM(1));
        let _ = SetFocus(edit);
        let _ = SendMessageW(edit, 0x00B1, WPARAM(0), LPARAM(-1)); // EM_SETSEL

        DLG.with(|c| {
            *c.borrow_mut() = Some(DlgState {
                edit,
                result: None,
                done: false,
            });
        });

        let _ = EnableWindow(owner, false);
        let mut msg = MSG::default();
        loop {
            let done = DLG.with(|c| c.borrow().as_ref().is_none_or(|s| s.done));
            if done {
                break;
            }
            let gm = GetMessageW(&mut msg, None, 0, 0);
            if gm.0 <= 0 {
                if gm.0 == 0 {
                    PostQuitMessage(msg.wParam.0 as i32);
                }
                break;
            }
            if msg.message == WM_KEYDOWN && msg.wParam.0 == 0x0D {
                let _ = SendMessageW(dlg, WM_COMMAND, WPARAM(IDOK.0 as usize), LPARAM(0));
                continue;
            }
            if msg.message == WM_KEYDOWN && msg.wParam.0 == 0x1B {
                let _ = SendMessageW(dlg, WM_COMMAND, WPARAM(2), LPARAM(0));
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = EnableWindow(owner, true);
        let _ = SetForegroundWindow(owner);
        let _ = DeleteObject(font);
        DLG.with(|c| c.borrow_mut().take().and_then(|s| s.result))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsCursorKind {
    Arrow,
    Hand,
}

fn select_settings_cursor_kind(hit_test: u32, over_interactive: bool) -> Option<SettingsCursorKind> {
    if hit_test != HTCLIENT {
        return None;
    }
    Some(if over_interactive {
        SettingsCursorKind::Hand
    } else {
        SettingsCursorKind::Arrow
    })
}

unsafe fn apply_settings_cursor(kind: SettingsCursorKind) {
    let cursor_id = match kind {
        SettingsCursorKind::Arrow => IDC_ARROW,
        SettingsCursorKind::Hand => IDC_HAND,
    };
    if let Ok(cur) = LoadCursorW(None, cursor_id).or_else(|_| LoadCursorW(None, IDC_ARROW)) {
        SetCursor(cur);
    }
}

/// 在释放 `SETTINGS_HOST` `RefCell` 借用后执行模态对话框，彻底防止弹窗期间
/// `WM_PAINT` / `WM_ACTIVATE` / `WM_MOUSEMOVE` 重入触发 `BorrowMutError`。
/// 在释放 `SETTINGS_HOST` 借用后执行独立索引库存储目录变更（原子写盘 -> 失败回滚提示 -> 单次通知后台切换）。
fn apply_quick_search_index_dir_change(next_index_dir: Option<String>) {
    let prep = SETTINGS_HOST.with(|cell| {
        cell.try_borrow().ok().and_then(|guard| {
            guard.as_ref().map(|host| {
                let mut snap = host.ctx.config.lock().clone();
                let had_custom = snap.quick_search.index_dir.is_some();
                let prev_path = resolve_quick_index_path(snap.quick_search.index_dir.as_deref());
                snap.quick_search.index_dir = next_index_dir.clone();
                snap.normalize();
                let next_path = resolve_quick_index_path(snap.quick_search.index_dir.as_deref());
                let path_changed = normalize_root_path(&prev_path.to_string_lossy()).to_lowercase()
                    != normalize_root_path(&next_path.to_string_lossy()).to_lowercase();
                let next_dir = next_path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(default_data_dir);
                (
                    host.ctx.config_path.clone(),
                    snap,
                    had_custom,
                    path_changed,
                    next_dir,
                )
            })
        })
    });
    let Some((cfg_path, snap, had_custom, path_changed, next_dir)) = prep else {
        return;
    };

    let is_reset = next_index_dir.is_none();
    if is_reset && !had_custom {
        SETTINGS_HOST.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(host) = guard.as_mut() {
                    host.status_hint =
                        format!("当前已使用默认索引库存储目录：{}", next_dir.display());
                    host.request_paint();
                }
            }
        });
        return;
    }

    if let Err(e) = save_config_atomic(&cfg_path, &snap) {
        SETTINGS_HOST.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(host) = guard.as_mut() {
                    host.status_hint = format!("保存失败: {e}");
                    host.request_paint();
                }
            }
        });
        return;
    }

    let qcfg = snap.quick_search.clone();
    SETTINGS_HOST.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(host) = guard.as_mut() {
                host.ctx.config.lock().quick_search.index_dir = qcfg.index_dir.clone();
            }
        }
    });

    let verb = if is_reset {
        "已恢复默认索引库存储目录"
    } else if path_changed {
        "已切换索引库存储目录"
    } else {
        "已指定索引库存储目录"
    };

    if path_changed {
        notify_quick_index_dir_changed();
        let next_st = current_quick_search_status(&qcfg);
        SETTINGS_HOST.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(host) = guard.as_mut() {
                    host.status_hint = if next_st.scanning {
                        format!("{verb}：{}（正在后台重建索引…）", next_dir.display())
                    } else if next_st.loaded_from_snapshot {
                        format!(
                            "{verb}：{}（已加载 {} 项）",
                            next_dir.display(),
                            format_count_commas(next_st.indexed_count as u64)
                        )
                    } else {
                        format!("{verb}：{}", next_dir.display())
                    };
                    host.quick_search_status = Some(next_st);
                    host.request_paint();
                }
            }
        });
    } else {
        SETTINGS_HOST.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(host) = guard.as_mut() {
                    host.status_hint = format!("{verb}：{}", next_dir.display());
                    host.request_paint();
                }
            }
        });
    }
}

fn run_pending_settings_modal(modal: Option<PendingSettingsModal>) {
    let Some(modal) = modal else {
        return;
    };
    match modal {
        PendingSettingsModal::PickCenterImage { owner } => {
            if let Some(path) = open_center_image_dialog(owner) {
                let display = format_center_image_display(Some(&path));
                SETTINGS_HOST.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(host) = guard.as_mut() {
                            host.ctx.config.lock().appearance.center_image_path = Some(path);
                            host.status_hint = format!("已设置中心图案：{display}");
                            host.save_and_notify();
                        }
                    }
                });
            }
        }
        PendingSettingsModal::RenameSlot {
            owner,
            slot_id,
            current_label,
        } => {
            if let Some(new_name) = prompt_rename_dialog(owner, &current_label) {
                let trimmed = new_name.trim().to_string();
                if !trimmed.is_empty() && trimmed != current_label {
                    SETTINGS_HOST.with(|cell| {
                        if let Ok(mut guard) = cell.try_borrow_mut() {
                            if let Some(host) = guard.as_mut() {
                                let ok = rename_slot_recursive(
                                    &mut host.ctx.config.lock().slots,
                                    &slot_id,
                                    &trimmed,
                                );
                                if ok {
                                    host.status_hint = format!("已重命名为「{trimmed}」");
                                    host.save_and_notify();
                                }
                            }
                        }
                    });
                }
            }
        }
        PendingSettingsModal::AddSlot { owner } => {
            if let Some(path) = open_file_dialog(owner) {
                let slot = build_slot_from_path(&path);
                let lbl = slot.label.clone();
                SETTINGS_HOST.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(host) = guard.as_mut() {
                            host.ctx.config.lock().slots.push(slot);
                            host.status_hint = format!("已添加「{lbl}」");
                            host.save_and_notify();
                        }
                    }
                });
            }
        }
        PendingSettingsModal::AddChildSlot { owner, parent_id } => {
            if let Some(path) = open_file_dialog(owner) {
                let child = build_slot_from_path(&path);
                let child_id = child.id.clone();
                let lbl = child.label.clone();
                SETTINGS_HOST.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(host) = guard.as_mut() {
                            let added = {
                                let mut cfg = host.ctx.config.lock();
                                if let Some(parent) = cfg.slots.iter_mut().find(|s| s.id == parent_id) {
                                    parent.children.push(child);
                                    true
                                } else {
                                    false
                                }
                            };
                            if added {
                                host.expanded_parents.insert(parent_id.clone());
                                host.selected_slot_id = Some(child_id);
                                host.selected_parent_id = Some(parent_id);
                                host.status_hint = format!("已添加子应用「{lbl}」");
                                host.save_and_notify();
                            }
                        }
                    }
                });
            }
        }
        PendingSettingsModal::PickSlotIcon { owner, slot_id } => {
            if let Some(path) = open_slot_icon_dialog(owner) {
                let display = format_center_image_display(Some(&path));
                SETTINGS_HOST.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(host) = guard.as_mut() {
                            let updated = {
                                let mut cfg = host.ctx.config.lock();
                                if cfg.slot_source == SlotSourceMode::Stacky {
                                    if let Some(cat_name) = stacky_category_name_from_slot_id(&slot_id)
                                    {
                                        cfg.stacky
                                            .category_icons
                                            .insert(cat_name.to_string(), path);
                                        true
                                    } else {
                                        false
                                    }
                                } else if let Some(slot) =
                                    find_slot_in_list_mut(&mut cfg.slots, &slot_id)
                                {
                                    slot.icon_path = Some(path);
                                    true
                                } else {
                                    false
                                }
                            };
                            if updated {
                                host.status_hint = format!("已设置自定义图标：{display}");
                                host.save_and_notify();
                            }
                        }
                    }
                });
            }
        }
        PendingSettingsModal::PickExemptExe { owner } => {
            if let Some(path) = open_exempt_exe_dialog(owner) {
                SETTINGS_HOST.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(host) = guard.as_mut() {
                            host.add_exempt_exe_entry(&path);
                        }
                    }
                });
            }
        }
        PendingSettingsModal::AddExemptManual { owner } => {
            if let Some(input) = prompt_text_dialog(owner, "添加进程名（如 cs2.exe）", "") {
                SETTINGS_HOST.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(host) = guard.as_mut() {
                            host.add_exempt_exe_entry(&input);
                        }
                    }
                });
            }
        }
        PendingSettingsModal::OpenConfigDir { owner, dir } => {
            let _ = std::fs::create_dir_all(&dir);
            let dir_w = HSTRING::from(dir.to_string_lossy().as_ref());
            let res = unsafe {
                ShellExecuteW(
                    owner,
                    w!("open"),
                    PCWSTR(dir_w.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOW,
                )
            };
            SETTINGS_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        if (res.0 as isize) > 32 {
                            host.status_hint = format!("已打开配置目录：{}", dir.display());
                        } else {
                            host.status_hint = format!("打开配置目录失败：{}", dir.display());
                        }
                        host.request_paint();
                    }
                }
            });
        }
        PendingSettingsModal::PickStackyConfig { owner } => {
            if let Some(path) = open_stacky_config_dialog(owner) {
                SETTINGS_HOST.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(host) = guard.as_mut() {
                            {
                                let mut cfg = host.ctx.config.lock();
                                cfg.stacky.config_path = Some(path.clone());
                            }
                            host.status_hint = format!("已指定 Stacky 配置：{path}");
                            host.save_and_notify();
                        }
                    }
                });
            }
        }
        PendingSettingsModal::PickQuickSearchExtraRoot { owner } => {
            if let Some(dir) = open_folder_dialog(owner, "选择要追加索引的目录") {
                let norm_dir = normalize_root_path(&dir);
                if norm_dir.is_empty() {
                    return;
                }
                let outcome = SETTINGS_HOST.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(host) = guard.as_mut() {
                            let (is_dup, hash_changed) = {
                                let mut cfg = host.ctx.config.lock();
                                let key = norm_dir.to_lowercase();
                                if cfg
                                    .quick_search
                                    .extra_roots
                                    .iter()
                                    .any(|r| normalize_root_path(r).to_lowercase() == key)
                                {
                                    (true, false)
                                } else {
                                    let prev_roots =
                                        scan_roots_for_config(&cfg.quick_search);
                                    let prev_hash = compute_roots_signature_with_mode(
                                        &prev_roots,
                                        cfg.quick_search.max_depth.clamp(1, 12),
                                        cfg.quick_search.max_entries.clamp(5_000, 300_000),
                                        cfg.quick_search.include_default_roots,
                                    );
                                    cfg.quick_search.extra_roots.push(norm_dir.clone());
                                    let next_roots =
                                        scan_roots_for_config(&cfg.quick_search);
                                    let next_hash = compute_roots_signature_with_mode(
                                        &next_roots,
                                        cfg.quick_search.max_depth.clamp(1, 12),
                                        cfg.quick_search.max_entries.clamp(5_000, 300_000),
                                        cfg.quick_search.include_default_roots,
                                    );
                                    (false, prev_hash != next_hash)
                                }
                            };
                            if is_dup {
                                host.status_hint = format!("目录已在列表中：{norm_dir}");
                                host.request_paint();
                                return None;
                            }
                            host.status_hint = if hash_changed {
                                format!("已添加索引目录：{norm_dir}（正在后台重建索引…）")
                            } else {
                                format!("已添加索引目录：{norm_dir}（已包含在默认索引范围中）")
                            };
                            host.save_and_notify();
                            return Some(hash_changed);
                        }
                    }
                    None
                });
                if outcome == Some(true) {
                    SETTINGS_HOST.with(|cell| {
                        if let Ok(mut guard) = cell.try_borrow_mut() {
                            if let Some(host) = guard.as_mut() {
                                host.mark_quick_scanning();
                                host.request_paint();
                            }
                        }
                    });
                    notify_quick_roots_changed();
                }
            }
        }
        PendingSettingsModal::PickQuickSearchIndexDir { owner } => {
            if let Some(dir) = open_folder_dialog(owner, "选择独立索引库存储目录") {
                let norm_raw = normalize_root_path(&dir);
                if norm_raw.is_empty() {
                    return;
                }
                let final_dir = resolve_quick_index_path(Some(&norm_raw))
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(|p| normalize_root_path(&p.to_string_lossy()))
                    .unwrap_or(norm_raw);
                if final_dir.is_empty() {
                    return;
                }
                apply_quick_search_index_dir_change(Some(final_dir));
            }
        }
        PendingSettingsModal::ResetQuickSearchIndexDir => {
            apply_quick_search_index_dir_change(None);
        }
        PendingSettingsModal::PickFileButlerDataDir { owner } => {
            if let Some(dir) = open_filebutler_catalog_dir_dialog(owner) {
                SETTINGS_HOST.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(host) = guard.as_mut() {
                            {
                                let mut cfg = host.ctx.config.lock();
                                cfg.filebutler.data_dir = Some(dir.clone());
                            }
                            host.status_hint = format!("已指定 FileButler 数据目录：{dir}");
                            host.save_and_notify();
                            host.refresh_filebutler_cache();
                            host.request_paint();
                        }
                    }
                });
            }
        }
        PendingSettingsModal::PickFileButlerExe { owner } => {
            if let Some(exe) = open_filebutler_exe_dialog(owner) {
                SETTINGS_HOST.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(host) = guard.as_mut() {
                            {
                                let mut cfg = host.ctx.config.lock();
                                cfg.filebutler.exe_path = Some(exe.clone());
                            }
                            host.status_hint = format!("已指定 FileButler 主程序：{exe}");
                            host.save_and_notify();
                            host.refresh_filebutler_cache();
                            host.request_paint();
                        }
                    }
                });
            }
        }
        PendingSettingsModal::TestOpenFileButlerSearch => {
            let cb = SETTINGS_HOST.with(|cell| {
                cell.try_borrow()
                    .ok()
                    .and_then(|g| g.as_ref().map(|h| Arc::clone(&h.ctx.on_open_search)))
            });
            if let Some(open_fn) = cb {
                open_fn();
            }
        }
        PendingSettingsModal::CheckForUpdate => {
            let cb = SETTINGS_HOST.with(|cell| {
                cell.try_borrow()
                    .ok()
                    .and_then(|g| g.as_ref().map(|h| Arc::clone(&h.ctx.on_check_update)))
            });
            if let Some(check_fn) = cb {
                check_fn();
            }
        }
        PendingSettingsModal::OpenFolderPath { owner, path } => {
            let dir_w = HSTRING::from(path.to_string_lossy().as_ref());
            let res = unsafe {
                ShellExecuteW(
                    owner,
                    w!("open"),
                    PCWSTR(dir_w.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOW,
                )
            };
            SETTINGS_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        if (res.0 as isize) > 32 {
                            host.status_hint = format!("已打开目录：{}", path.display());
                        } else {
                            host.status_hint = format!("打开目录失败：{}", path.display());
                        }
                        host.request_paint();
                    }
                }
            });
        }
        PendingSettingsModal::BackupConfig { owner } => {
            if let Some(dest) = save_backup_dialog(owner) {
                let dest_path = PathBuf::from(&dest);
                let snap = SETTINGS_HOST.with(|cell| {
                    cell.try_borrow().ok().and_then(|g| {
                        g.as_ref().map(|host| {
                            let mut c = host.ctx.config.lock().clone();
                            c.normalize();
                            c
                        })
                    })
                });
                if let Some(cfg_snap) = snap {
                    let save_res = save_config_atomic(&dest_path, &cfg_snap);
                    SETTINGS_HOST.with(|cell| {
                        if let Ok(mut guard) = cell.try_borrow_mut() {
                            if let Some(host) = guard.as_mut() {
                                match save_res {
                                    Ok(()) => {
                                        let name = format_center_image_display(Some(&dest));
                                        host.status_hint = format!("已备份配置至：{name}");
                                    }
                                    Err(e) => {
                                        host.status_hint = format!("备份配置失败：{e}");
                                    }
                                }
                                host.request_paint();
                            }
                        }
                    });
                }
            }
        }
        PendingSettingsModal::ClearRecommendationHistory { owner } => {
            let text = HSTRING::from(
                "将清空 OneRing 本地推荐学习记录与已屏蔽应用列表。\n\n此操作不会影响您的槽位配置或外部 Stacky 数据。是否继续？",
            );
            let ans = unsafe {
                MessageBoxW(
                    owner,
                    PCWSTR(text.as_ptr()),
                    w!("清空推荐记录"),
                    MB_YESNO | MB_ICONQUESTION,
                )
            };
            if ans == IDYES {
                let cfg_path = SETTINGS_HOST.with(|cell| {
                    cell.try_borrow()
                        .ok()
                        .and_then(|g| g.as_ref().map(|h| h.ctx.config_path.clone()))
                });
                if let Some(config_path) = cfg_path {
                    let stats_path =
                        crate::recommendations::resolve_local_usage_stats_path(&config_path);
                    let res = crate::recommendations::reset_local_usage_stats(&stats_path);
                    SETTINGS_HOST.with(|cell| {
                        if let Ok(mut guard) = cell.try_borrow_mut() {
                            if let Some(host) = guard.as_mut() {
                                host.status_hint = match res {
                                    Ok(true) => "已清空本地推荐记录与已屏蔽应用".to_string(),
                                    Ok(false) => "当前没有可清空的本地推荐记录".to_string(),
                                    Err(e) => format!("清空推荐记录失败：{e}"),
                                };
                                host.request_paint();
                            }
                        }
                    });
                }
            }
        }
        PendingSettingsModal::ResetDefaults { owner } => {
            let text = HSTRING::from(
                "将恢复「外观与材质」及「常规与触发」为出厂默认设置。\n\n您的所有槽位、分组与扩展模块配置将被完整保留。是否继续？",
            );
            let ans = unsafe {
                MessageBoxW(
                    owner,
                    PCWSTR(text.as_ptr()),
                    w!("恢复默认设置"),
                    MB_YESNO | MB_ICONQUESTION,
                )
            };
            if ans == IDYES {
                SETTINGS_HOST.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(host) = guard.as_mut() {
                            {
                                let mut cfg = host.ctx.config.lock();
                                reset_appearance_and_trigger_defaults(&mut cfg);
                            }
                            host.status_hint =
                                "已恢复默认外观与触发设置（已保留全部槽位与分组）".to_string();
                            host.save_and_notify();
                        }
                    }
                });
            }
        }
    }
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_SETCURSOR => {
            let hit_test = (lparam.0 & 0xFFFF) as u16 as u32;
            let over_interactive = SETTINGS_HOST.with(|cell| {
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
            if let Some(kind) = select_settings_cursor_kind(hit_test, over_interactive) {
                apply_settings_cursor(kind);
                LRESULT(1)
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            SETTINGS_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.rt = None;
                        host.brush = None;
                        host.request_paint();
                    }
                }
            });
            LRESULT(0)
        }
        WM_PAINT => {
            SETTINGS_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.paint();
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            SETTINGS_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        let sc = host.scale();
                        let mx = (lparam.0 & 0xFFFF) as i16 as f32 / sc;
                        let my = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / sc;
                        let prev_hit = host
                            .hits
                            .iter()
                            .position(|h| pt_in_rect(host.hover_pos, h.rect));
                        let next_hit = host.hits.iter().position(|h| pt_in_rect((mx, my), h.rect));
                        host.hover_pos = (mx, my);
                        if prev_hit != next_hit {
                            apply_settings_cursor(if next_hit.is_some() {
                                SettingsCursorKind::Hand
                            } else {
                                SettingsCursorKind::Arrow
                            });
                            host.request_paint();
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let pending_modal = SETTINGS_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        let sc = host.scale();
                        let mx = (lparam.0 & 0xFFFF) as i16 as f32 / sc;
                        let my = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / sc;
                        return host.handle_click(mx, my);
                    }
                }
                None
            });
            run_pending_settings_modal(pending_modal);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as f32;
            SETTINGS_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        if host.tab == SettingsTab::Slots {
                            host.scroll_y = (host.scroll_y - delta * 0.35).max(0.0);
                            host.request_paint();
                        } else if host.tab == SettingsTab::Trigger {
                            host.trigger_scroll_y =
                                (host.trigger_scroll_y - delta * 0.35).max(0.0);
                            host.request_paint();
                        } else if host.tab == SettingsTab::Appearance {
                            host.appearance_scroll_y =
                                (host.appearance_scroll_y - delta * 0.35).max(0.0);
                            host.request_paint();
                        } else if host.tab == SettingsTab::Exempt {
                            if host.hover_pos.1 >= 390.0 {
                                host.running_scroll_y = (host.running_scroll_y - delta * 0.35).max(0.0);
                            } else {
                                host.exempt_scroll_y = (host.exempt_scroll_y - delta * 0.35).max(0.0);
                            }
                            host.request_paint();
                        } else if host.tab == SettingsTab::Modules {
                            host.modules_scroll_y = (host.modules_scroll_y - delta * 0.35).max(0.0);
                            host.request_paint();
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let mut handled = false;
            SETTINGS_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        if host.is_recording_any() {
                            host.handle_record_key(wparam.0 as u32);
                            handled = true;
                        }
                    }
                }
            });
            if handled {
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_ACTIVATE => {
            let state = (wparam.0 & 0xFFFF) as u32;
            if state == WA_INACTIVE {
                SETTINGS_HOST.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(host) = guard.as_mut() {
                            if host.is_recording_any() {
                                host.stop_recording();
                                host.status_hint = if host.ctx.hook.is_paused() {
                                    "窗口失焦，已自动取消热键录制（保持暂停监听状态）".to_string()
                                } else {
                                    "窗口失焦，已自动取消热键录制并恢复监听".to_string()
                                };
                                host.request_paint();
                            }
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            SETTINGS_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.stop_recording();
                        host.rt = None;
                        host.brush = None;
                        host.running_apps.clear();
                        host.stacky_preview_slots.clear();
                        host.hits.clear();
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                }
            });
            trim_process_working_set();
            LRESULT(0)
        }
        WM_SETTINGS_SEARCH_STATUS => {
            SETTINGS_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        let (mode, qcfg) = {
                            let cfg = host.ctx.config.lock();
                            (cfg.quick_search.engine, cfg.quick_search.clone())
                        };
                        let effective = host.effective_search_engine(mode);
                        let was_scanning = host
                            .quick_search_status
                            .as_ref()
                            .is_some_and(|s| s.scanning);
                        let next = current_quick_search_status(&qcfg);
                        if effective == EffectiveSearchEngine::Builtin
                            && was_scanning
                            && !next.scanning
                        {
                            host.status_hint = if let Some(ref err) = next.error {
                                format!("独立极速索引更新失败：{err}")
                            } else {
                                format!(
                                    "独立极速索引已更新：{} 项（{} 个根目录）",
                                    format_count_commas(next.indexed_count as u64),
                                    next.root_count
                                )
                            };
                        }
                        host.quick_search_status = Some(next);
                        host.request_paint();
                    }
                }
            });
            LRESULT(0)
        }
        WM_DESTROY => {
            SETTINGS_HWND_RAW.store(0, Ordering::Release);
            SETTINGS_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.stop_recording();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_cursor_returns_explicit_cursor_for_client_area() {
        assert_eq!(
            select_settings_cursor_kind(HTCLIENT, false),
            Some(SettingsCursorKind::Arrow)
        );
        assert_eq!(
            select_settings_cursor_kind(HTCLIENT, true),
            Some(SettingsCursorKind::Hand)
        );
        // 非客户区（如标题栏 HTCAPTION = 2）交由 DefWindowProcW 处理
        assert_eq!(select_settings_cursor_kind(2, false), None);
    }

    #[test]
    fn center_image_display_shows_filename_or_default_label() {
        assert_eq!(format_center_image_display(None), "默认 OneRing 几何环");
        assert_eq!(format_center_image_display(Some("   ")), "默认 OneRing 几何环");
        assert_eq!(
            format_center_image_display(Some(r"C:\Users\Demo\Pictures\avatar.png")),
            "avatar.png"
        );
    }

    #[test]
    fn normalize_exempt_exe_input_handles_paths_names_and_blanks() {
        assert_eq!(normalize_exempt_exe_input("   "), None);
        assert_eq!(
            normalize_exempt_exe_input(r#" "C:\Games\CS2\cs2.EXE" "#),
            Some("cs2.exe".to_string())
        );
        assert_eq!(
            normalize_exempt_exe_input("Valorant"),
            Some("valorant.exe".to_string())
        );
        assert_eq!(
            normalize_exempt_exe_input("notepad.exe"),
            Some("notepad.exe".to_string())
        );
    }

    #[test]
    fn reset_appearance_and_trigger_defaults_preserves_slots_and_modules() {
        let mut cfg = AppConfig::default();
        cfg.appearance.theme = ThemeMode::Dark;
        cfg.appearance.glass_mode = false;
        cfg.appearance.submenu_style = SubmenuStyle::DrilldownArc;
        cfg.appearance.inner_radius = 140;
        cfg.appearance.outer_gap = 72;
        cfg.appearance.slots_per_page = 14;
        cfg.appearance.show_hover_name = false;
        cfg.appearance.preview_enabled = false;

        cfg.trigger.kind = TriggerKind::XButton2;
        cfg.trigger.mode = TriggerMode::Hold;
        cfg.trigger.long_press_ms = 520;
        cfg.trigger.exempt_mode = "white".to_string();
        cfg.trigger.exempt_list = vec!["demo.exe".to_string()];
        cfg.trigger.click_outside_to_close = false;

        let mut parent = build_slot_from_path(r"C:\Apps\MainApp.exe");
        parent
            .children
            .push(build_slot_from_path(r"C:\Apps\ChildApp.lnk"));
        let expected_slots = vec![parent, build_slot_from_path(r"C:\Apps\SecondApp.exe")];
        cfg.slots = expected_slots.clone();
        let expected_modules = cfg.modules.clone();

        reset_appearance_and_trigger_defaults(&mut cfg);

        let mut expected_default = AppConfig::default();
        expected_default.normalize();
        assert_eq!(cfg.appearance, expected_default.appearance);
        assert_eq!(cfg.trigger, expected_default.trigger);
        assert_eq!(cfg.slots, expected_slots);
        assert_eq!(cfg.modules, expected_modules);
    }

    #[test]
    fn resolve_config_dir_handles_absolute_and_bare_filename() {
        assert_eq!(
            resolve_config_dir(Path::new(r"C:\Users\Test\AppData\Roaming\OneRing\config.json")),
            PathBuf::from(r"C:\Users\Test\AppData\Roaming\OneRing")
        );
        assert_eq!(
            resolve_config_dir(Path::new("config.json")),
            PathBuf::from(".")
        );
    }

    #[test]
    fn stacky_status_presentation_handles_standalone_and_stacky_modes() {
        // 1. 未探测
        assert_eq!(
            format_stacky_status_presentation(false, false, None),
            (StackyDotTone::Muted, "未探测配置文件状态".to_string())
        );

        let missing = StackyStatusSummary {
            config_path: PathBuf::from(r"C:\Users\Demo\AppData\Roaming\Stacky\config.json"),
            category_count: 0,
            item_count: 0,
            error: Some(r"未找到 Stacky 配置文件：C:\Users\Demo\AppData\Roaming\Stacky\config.json".to_string()),
        };
        // 2. 独立模式 + 未安装（默认路径）-> 柔和灰点中性提示
        assert_eq!(
            format_stacky_status_presentation(false, false, Some(&missing)),
            (
                StackyDotTone::Muted,
                "未检测到 Stacky（可选联动，不影响独立使用）".to_string()
            )
        );
        // 3. 独立模式 + 自定义路径不存在 -> 柔和灰点中性提示
        assert_eq!(
            format_stacky_status_presentation(false, true, Some(&missing)),
            (
                StackyDotTone::Muted,
                "未找到指定的 Stacky 配置文件（独立模式不受影响）".to_string()
            )
        );
        // 4. 独立模式 + 解析失败 -> 柔和灰点中性提示
        let parse_err = StackyStatusSummary {
            config_path: PathBuf::from("config.json"),
            category_count: 0,
            item_count: 0,
            error: Some("解析 Stacky 配置 JSON 失败：unexpected token".to_string()),
        };
        assert_eq!(
            format_stacky_status_presentation(false, false, Some(&parse_err)),
            (
                StackyDotTone::Muted,
                "Stacky 配置暂不可用（独立模式不受影响）".to_string()
            )
        );
        // 5. Stacky 模式 + 默认/自定义路径不存在 -> 标红简洁提示（不拼长路径）
        assert_eq!(
            format_stacky_status_presentation(true, false, Some(&missing)),
            (
                StackyDotTone::Danger,
                "未找到默认 Stacky 配置文件，请确认已安装或手动指定".to_string()
            )
        );
        assert_eq!(
            format_stacky_status_presentation(true, true, Some(&missing)),
            (
                StackyDotTone::Danger,
                "未找到指定的 Stacky 配置文件，请重新选择或恢复默认".to_string()
            )
        );
        // 6. Stacky 模式 + 解析失败 -> 标红原错误
        assert_eq!(
            format_stacky_status_presentation(true, false, Some(&parse_err)),
            (
                StackyDotTone::Danger,
                "解析 Stacky 配置 JSON 失败：unexpected token".to_string()
            )
        );
        // 7. 正常就绪 / 已接入
        let ok = StackyStatusSummary {
            config_path: PathBuf::from("config.json"),
            category_count: 4,
            item_count: 18,
            error: None,
        };
        assert_eq!(
            format_stacky_status_presentation(false, false, Some(&ok)),
            (
                StackyDotTone::Muted,
                "已就绪 · 检测到 4 个分类 / 18 个子项".to_string()
            )
        );
        assert_eq!(
            format_stacky_status_presentation(true, false, Some(&ok)),
            (
                StackyDotTone::Ok,
                "已接入 · 4 个分类 / 18 个子项（呼出自动热同步）".to_string()
            )
        );
    }

    #[test]
    fn render_offscreen_no_third_party_settings_previews() {
        use windows::Win32::Graphics::Gdi::{
            CreateCompatibleDC, CreateDIBSection, DeleteDC, SelectObject, BITMAPINFO,
            BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        };

        let out_dir = std::env::var_os("ONERING_SETTINGS_PREVIEW_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("onering_settings_preview_tmp"));
        let _ = std::fs::create_dir_all(&out_dir);

        let scale = 1.5f32;
        let pw = (WIN_BASE_W * scale).round() as usize;
        let ph = (WIN_BASE_H * scale).round() as usize;

        let make_host = |theme: ThemeMode, tab: SettingsTab, trigger_scroll: f32, modules_scroll: f32| {
            let mut cfg = AppConfig::default();
            cfg.appearance.theme = theme;
            cfg.slot_source = SlotSourceMode::Standalone;
            cfg.quick_search.engine = SearchEngineMode::Auto;
            cfg.recommendation.enabled = true;
            cfg.recommendation.source = RecommendationSourceMode::Auto;
            cfg.normalize();

            let shared_cfg = Arc::new(Mutex::new(cfg));
            let trigger_cfg = shared_cfg.lock().trigger.clone();
            let (hook, _rx) = HookController::start(trigger_cfg).expect("start hook for preview");
            let hook_arc = Arc::new(hook);

            let host = SettingsHost {
                hwnd: HWND::default(),
                ctx: SettingsContext {
                    config: shared_cfg,
                    config_path: PathBuf::from(r"C:\Demo\OneRing\config.json"),
                    hook: Arc::clone(&hook_arc),
                    on_config_changed: Box::new(|| {}),
                    on_pause_changed: Box::new(|_| {}),
                    on_open_search: Arc::new(|| {}),
                    on_check_update: Arc::new(|| {}),
                },
                res: Some(SettingsResources::create().expect("create SettingsResources")),
                rt: None,
                brush: None,
                tab,
                recording_hotkey: false,
                recording_wake_slot_id: None,
                paused_before_recording: None,
                status_hint: String::new(),
                scroll_y: 0.0,
                trigger_scroll_y: trigger_scroll,
                appearance_scroll_y: 0.0,
                exempt_scroll_y: 0.0,
                running_scroll_y: 0.0,
                modules_scroll_y: modules_scroll,
                stacky_status: Some(StackyStatusSummary {
                    config_path: PathBuf::from(r"C:\Users\Demo\AppData\Roaming\Stacky\config.json"),
                    category_count: 0,
                    item_count: 0,
                    error: Some(r"未找到 Stacky 配置文件：C:\Users\Demo\AppData\Roaming\Stacky\config.json".to_string()),
                }),
                stacky_preview_slots: Vec::new(),
                filebutler_status: Some(FileButlerStatusSummary {
                    data_dir: PathBuf::from(r"C:\Users\Demo\AppData\Roaming\FileButler"),
                    db_exists: false,
                    indexed_count: 0,
                    exe_path: None,
                    error: Some("未找到 FileButler 索引库".to_string()),
                }),
                quick_search_status: Some(QuickSearchStatusSummary {
                    snapshot_path: PathBuf::from(r"C:\Users\Demo\AppData\Roaming\OneRing\quick_index.bin"),
                    indexed_count: 4280,
                    root_count: 4,
                    scanning: false,
                    loaded_from_snapshot: true,
                    error: None,
                }),
                selected_exempt_exe: None,
                running_apps: Vec::new(),
                selected_slot_id: None,
                selected_parent_id: None,
                expanded_parents: std::collections::HashSet::new(),
                hover_pos: (-1.0, -1.0),
                hits: Vec::new(),
            };
            (host, hook_arc)
        };

        let render_one = |host: &mut SettingsHost, filename: &str| {
            unsafe {
                let mem_dc = CreateCompatibleDC(None);
                assert!(!mem_dc.0.is_null());
                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: pw as i32,
                        biHeight: -(ph as i32), // top-down
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut bits_ptr: *mut c_void = std::ptr::null_mut();
                let hbm = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
                    .expect("CreateDIBSection");
                let old_obj = SelectObject(mem_dc, hbm);

                let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                    pixelFormat: windows::Win32::Graphics::Direct2D::Common::D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    usage: D2D1_RENDER_TARGET_USAGE_NONE,
                    minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
                };
                let dc_rt = host
                    .res
                    .as_ref()
                    .unwrap()
                    .d2d_factory
                    .CreateDCRenderTarget(&rt_props)
                    .expect("CreateDCRenderTarget");
                let sub_rect = RECT {
                    left: 0,
                    top: 0,
                    right: pw as i32,
                    bottom: ph as i32,
                };
                dc_rt.BindDC(mem_dc, &sub_rect).expect("BindDC");
                dc_rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
                let brush = dc_rt
                    .CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None)
                    .expect("brush");

                host.paint_to_rt(&dc_rt, &brush, WIN_BASE_W, WIN_BASE_H, scale)
                    .expect("paint_to_rt");

                let bgra = std::slice::from_raw_parts(bits_ptr as *const u8, pw * ph * 4);
                let mut rgba_out = vec![0u8; pw * ph * 4];
                for (dst, src) in rgba_out.chunks_exact_mut(4).zip(bgra.chunks_exact(4)) {
                    dst[0] = src[2];
                    dst[1] = src[1];
                    dst[2] = src[0];
                    dst[3] = 255;
                }
                crate::engine::renderer::tests::write_rgba_png(
                    &out_dir.join(filename),
                    pw as u32,
                    ph as u32,
                    &rgba_out,
                )
                .expect("write_rgba_png");

                let _ = SelectObject(mem_dc, old_obj);
                let _ = DeleteObject(hbm);
                let _ = DeleteDC(mem_dc);
            }
        };

        let (mut h1, hk1) = make_host(ThemeMode::Dark, SettingsTab::Trigger, 140.0, 0.0);
        render_one(&mut h1, "settings_no_3p_trigger_dark.png");
        assert!(!h1.hits.iter().any(|h| matches!(
            h.action,
            WidgetAction::SetRecommendationSource(RecommendationSourceMode::StackyOnly)
        )));
        hk1.stop();

        let (mut h2, hk2) = make_host(ThemeMode::Dark, SettingsTab::Modules, 0.0, 0.0);
        render_one(&mut h2, "settings_no_3p_modules_top_dark.png");
        assert!(!h2.hits.iter().any(|h| matches!(
            h.action,
            WidgetAction::SetSlotSource(SlotSourceMode::Stacky)
                | WidgetAction::SetSearchEngineMode(SearchEngineMode::FileButler)
        )));
        hk2.stop();

        let (mut h3, hk3) = make_host(ThemeMode::Dark, SettingsTab::Modules, 0.0, 260.0);
        render_one(&mut h3, "settings_no_3p_modules_bottom_dark.png");
        assert!(!h3.hits.iter().any(|h| matches!(
            h.action,
            WidgetAction::SetSearchEngineMode(SearchEngineMode::FileButler)
        )));
        hk3.stop();

        let (mut h4, hk4) = make_host(ThemeMode::Light, SettingsTab::Modules, 0.0, 0.0);
        render_one(&mut h4, "settings_no_3p_modules_top_light.png");
        assert!(!h4.hits.iter().any(|h| matches!(
            h.action,
            WidgetAction::SetSlotSource(SlotSourceMode::Stacky)
                | WidgetAction::SetSearchEngineMode(SearchEngineMode::FileButler)
        )));
        hk4.stop();

        // 若指定了预览导出目录，额外输出 2 张供 README 双卡拼图使用的脱敏展示图（零真实路径）
        if std::env::var_os("ONERING_SETTINGS_PREVIEW_DIR").is_some() {
            let (mut sa, hk_a) = make_host(ThemeMode::Dark, SettingsTab::Appearance, 0.0, 0.0);
            render_one(&mut sa, "settings_showcase_appearance_020.png");
            hk_a.stop();

            let (mut sm, hk_m) = make_host(ThemeMode::Dark, SettingsTab::Modules, 0.0, 0.0);
            {
                let mut cfg = sm.ctx.config.lock();
                cfg.filebutler.data_dir = Some(r"D:\FileButlerData".to_string());
                cfg.filebutler.exe_path = Some(r"D:\Apps\FileButler\FileButler.exe".to_string());
            }
            sm.stacky_status = Some(StackyStatusSummary {
                config_path: PathBuf::from(r"%APPDATA%\Stacky\config.json"),
                category_count: 6,
                item_count: 28,
                error: None,
            });
            sm.filebutler_status = Some(FileButlerStatusSummary {
                data_dir: PathBuf::from(r"D:\FileButlerData"),
                db_exists: true,
                indexed_count: 142_680,
                exe_path: Some(PathBuf::from(r"D:\Apps\FileButler\FileButler.exe")),
                error: None,
            });
            render_one(&mut sm, "settings_showcase_modules_020.png");
            hk_m.stop();
        }

        if std::env::var_os("ONERING_SETTINGS_PREVIEW_DIR").is_none() {
            let _ = std::fs::remove_dir_all(&out_dir);
        }
    }
}
