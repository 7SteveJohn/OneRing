use crate::config::{normalize_root_path, AppConfig, QuickSearchConfig};
use crate::engine::window::{resolve_is_dark, trim_process_working_set};
use crate::filebutler::{
    compact_parent_path, file_fingerprint, format_file_size, launch_filebutler,
    mem_snapshot_path_for_db, open_file_path, resolve_catalog_db_path, reveal_in_explorer,
    CatalogInterruptHandle, MappedMemCatalog, ReadOnlyCatalog, SearchResponse, SearchResultItem,
};
use crate::quick_search::{
    compute_roots_signature_with_mode, inspect_quick_index_snapshot, resolve_effective_engine,
    resolve_quick_index_path, scan_roots_for_config, EffectiveSearchEngine, QuickIndex,
    QuickSearchStatusSummary,
};
use crate::win32::windows::{get_cursor_pos, get_monitor_info_at_point};
use parking_lot::{Condvar, Mutex};
use std::cell::RefCell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{HGLOBAL, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
    ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_CAP_STYLE_ROUND,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::Ime::{
    ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, ImmSetCandidateWindow,
    ImmSetCompositionWindow, CANDIDATEFORM, CFS_CANDIDATEPOS, CFS_POINT, COMPOSITIONFORM,
    GCS_COMPSTR, GCS_RESULTSTR,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_BACK, VK_CONTROL,
    VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, KillTimer, LoadCursorW,
    PostMessageW, RegisterClassW, SetCursor, SetForegroundWindow, SetTimer, SetWindowPos,
    ShowWindow, HTCLIENT, HWND_TOPMOST, IDC_ARROW, IDC_HAND, IDC_IBEAM, SWP_NOZORDER,
    SWP_SHOWWINDOW, SW_HIDE, SW_SHOW, WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_CHAR, WM_DESTROY,
    WM_ERASEBKGND, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONDOWN, WM_SETCURSOR, WM_TIMER,
    WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const DWMWA_USE_IMMERSIVE_DARK_MODE: i32 = 20;
const DWMWA_WINDOW_CORNER_PREFERENCE: i32 = 33;
const DWMWA_BORDER_COLOR: i32 = 34;
const DWMWCP_ROUND: u32 = 2;

const WM_SEARCH_RESULTS: u32 = WM_APP + 42;
const WM_QUICK_INDEX_STATUS: u32 = WM_APP + 43;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
const TIMER_CARET_ID: usize = 71;
const TIMER_CARET_MS: u32 = 530;
const CF_UNICODETEXT: u32 = 13;

// 统一像素网格系统（所有水平参考线严格由此派生）
const OVERLAY_WIDTH_LOGICAL: f32 = 620.0;
const PAD_X: f32 = 16.0;
const ICON_SIZE: f32 = 32.0;
const ICON_CENTER_X: f32 = PAD_X + ICON_SIZE * 0.5; // 32.0：顶栏放大镜中心 == 列表徽标中心
const CONTENT_LEFT: f32 = PAD_X + ICON_SIZE + 12.0; // 60.0：输入框左沿 == 列表文件名/路径左沿
const RIGHT_EDGE: f32 = OVERLAY_WIDTH_LOGICAL - PAD_X; // 604.0：清空按钮右沿 == 大小右沿 == 底栏按钮右沿
const CLEAR_BTN_SIZE: f32 = 24.0;
const FOOTER_BTN_W: f32 = 128.0;
const FOOTER_BTN_H: f32 = 26.0;

const INPUT_BAR_H: f32 = 56.0;
const ROW_H: f32 = 54.0;
const FOOTER_H: f32 = 42.0;
const LIST_PAD_Y: f32 = 8.0;
const MAX_VISIBLE_ROWS: usize = 8;
const EMPTY_BODY_H: f32 = 64.0;
const DEBOUNCE_BUILTIN_MS: u64 = 20;
const DEBOUNCE_FILEBUTLER_MEM_MS: u64 = 35;
const DEBOUNCE_FILEBUTLER_MS: u64 = 95;

#[derive(Clone)]
struct StoredQuickStatus {
    roots_hash: u64,
    snapshot_path: PathBuf,
    summary: QuickSearchStatusSummary,
}

fn quick_status_store() -> &'static Mutex<Option<StoredQuickStatus>> {
    static STORE: OnceLock<Mutex<Option<StoredQuickStatus>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(None))
}

/// 串行化二进制快照原子替换，并在持锁期间二次校验 cancel 标志，避免被取消的旧线程覆写新快照。
fn snapshot_write_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

struct StandaloneScanState {
    epoch: u64,
    running: bool,
    active_hash: Option<u64>,
    active_snapshot_path: Option<PathBuf>,
    active_cancel: Option<Arc<AtomicBool>>,
    pending_cfg: Option<QuickSearchConfig>,
}

fn standalone_scan_state() -> &'static Mutex<StandaloneScanState> {
    static STATE: OnceLock<Mutex<StandaloneScanState>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(StandaloneScanState {
            epoch: 0,
            running: false,
            active_hash: None,
            active_snapshot_path: None,
            active_cancel: None,
            pending_cfg: None,
        })
    })
}

fn paths_equal_icase(a: &std::path::Path, b: &std::path::Path) -> bool {
    normalize_root_path(&a.to_string_lossy()).to_lowercase()
        == normalize_root_path(&b.to_string_lossy()).to_lowercase()
}

fn quick_config_roots_and_hash(cfg: &QuickSearchConfig) -> (Vec<PathBuf>, u64) {
    let roots = scan_roots_for_config(cfg);
    let hash = compute_roots_signature_with_mode(
        &roots,
        cfg.max_depth.clamp(1, 12),
        cfg.max_entries.clamp(5_000, 300_000),
        cfg.include_default_roots,
    );
    (roots, hash)
}

fn cancel_standalone_scan() {
    let cancel_opt = {
        let mut st = standalone_scan_state().lock();
        st.epoch = st.epoch.wrapping_add(1);
        st.pending_cfg = None;
        st.active_hash = None;
        st.active_snapshot_path = None;
        st.active_cancel.take()
    };
    if let Some(flag) = cancel_opt {
        flag.store(true, Ordering::Release);
    }
}

fn save_snapshot_if_not_cancelled(
    idx: &QuickIndex,
    snapshot_path: &std::path::Path,
    cancel_flag: &AtomicBool,
) -> Option<String> {
    if cancel_flag.load(Ordering::Acquire) {
        return None;
    }
    let _guard = snapshot_write_lock().lock();
    if cancel_flag.load(Ordering::Acquire) {
        return None;
    }
    idx.save_snapshot(snapshot_path).err()
}

fn should_accept_cached_quick_status(
    cached_hash: u64,
    cached_path: &std::path::Path,
    cached: &QuickSearchStatusSummary,
    expected_hash: u64,
    expected_path: &std::path::Path,
) -> bool {
    let same_path = paths_equal_icase(cached_path, expected_path);
    (cached.scanning && same_path)
        || (cached_hash == expected_hash
            && same_path
            && (cached.loaded_from_snapshot || cached.error.is_some() || cached.indexed_count > 0))
}

fn should_replace_completed_scan(existing_epoch: Option<u64>, new_epoch: u64) -> bool {
    existing_epoch.is_none_or(|prev| new_epoch >= prev)
}

fn update_shared_quick_status(
    roots_hash: u64,
    status: QuickSearchStatusSummary,
    notify_hwnd: isize,
) {
    let snapshot_path = status.snapshot_path.clone();
    *quick_status_store().lock() = Some(StoredQuickStatus {
        roots_hash,
        snapshot_path,
        summary: status,
    });
    if notify_hwnd != 0 {
        unsafe {
            let _ = PostMessageW(
                HWND(notify_hwnd as *mut c_void),
                WM_QUICK_INDEX_STATUS,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
    crate::settings::post_refresh_search_status();
}

pub fn compute_effective_engine(cfg: &AppConfig) -> EffectiveSearchEngine {
    let fb_exists = resolve_catalog_db_path(cfg.filebutler.data_dir.as_deref()).is_file();
    resolve_effective_engine(cfg.quick_search.engine, fb_exists)
}

/// 读取当前独立极速检索状态（若检索线程未启动、配置签名或快照路径变更，仅读取 44 字节快照头，零 Arena 内存开销）。
pub fn current_quick_search_status(cfg: &QuickSearchConfig) -> QuickSearchStatusSummary {
    let (_, expected_hash) = quick_config_roots_and_hash(cfg);
    let expected_path = resolve_quick_index_path(cfg.index_dir.as_deref());
    if let Some(st) = quick_status_store().lock().clone() {
        if should_accept_cached_quick_status(
            st.roots_hash,
            &st.snapshot_path,
            &st.summary,
            expected_hash,
            &expected_path,
        ) {
            return st.summary;
        }
    }
    inspect_quick_index_snapshot(cfg)
}

/// 当用户在设置页切换检索引擎或修改根目录时同步通知后台 worker。
pub fn notify_search_engine_config_changed() {
    let cfg_opt = SEARCH_HOST.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().map(|h| h.ctx.config.lock().clone()))
    });
    let Some(cfg) = cfg_opt else {
        return;
    };
    let effective = compute_effective_engine(&cfg);
    if effective == EffectiveSearchEngine::FileButler {
        cancel_standalone_scan();
        *quick_status_store().lock() = None;
        crate::settings::post_refresh_search_status();
    } else {
        let expected_path = resolve_quick_index_path(cfg.quick_search.index_dir.as_deref());
        let path_changed = {
            let mut store = quick_status_store().lock();
            if let Some(st) = store.as_ref() {
                if !paths_equal_icase(&st.snapshot_path, &expected_path) {
                    *store = None;
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if path_changed {
            cancel_standalone_scan();
            SEARCH_HOST.with(|cell| {
                if let Ok(guard) = cell.try_borrow() {
                    if let Some(host) = guard.as_ref() {
                        if let Some(w) = host.worker.as_ref() {
                            w.cancel_running_scan();
                        }
                    }
                }
            });
            crate::settings::post_refresh_search_status();
        }
    }
    SEARCH_HOST.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(host) = guard.as_mut() {
                host.active_engine = effective;
                if let Some(w) = host.worker.as_ref() {
                    match effective {
                        EffectiveSearchEngine::FileButler => {
                            w.request_release_quick_index();
                            trim_process_working_set();
                        }
                        EffectiveSearchEngine::Builtin => {
                            w.sync_builtin_roots(cfg.quick_search);
                        }
                    }
                } else if effective == EffectiveSearchEngine::FileButler {
                    trim_process_working_set();
                }
                if host.visible {
                    host.request_paint();
                }
            }
        }
    });
}

/// 追加或清空自定义目录后触发索引更新：有 worker 时复用同签名去重同步，冷态时走带取消/队列的短命线程。
pub fn notify_quick_roots_changed() {
    let qcfg_opt = SEARCH_HOST.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().map(|h| h.ctx.config.lock().quick_search.clone()))
    });
    let Some(qcfg) = qcfg_opt else {
        return;
    };
    let dispatched_to_worker = SEARCH_HOST.with(|cell| {
        let Ok(guard) = cell.try_borrow() else {
            return false;
        };
        let Some(host) = guard.as_ref() else {
            return false;
        };
        if let Some(w) = host.worker.as_ref() {
            w.sync_builtin_roots(qcfg.clone());
            true
        } else {
            false
        }
    });
    if !dispatched_to_worker {
        spawn_or_queue_standalone_scan(qcfg, false);
    }
}

/// 切换独立索引库存储目录后：安全取消旧路径扫描、作废旧缓存并按新路径加载或重建快照。
pub fn notify_quick_index_dir_changed() {
    let cfg_opt = SEARCH_HOST.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().map(|h| h.ctx.config.lock().clone()))
    });
    let Some(cfg) = cfg_opt else {
        return;
    };
    let effective = compute_effective_engine(&cfg);
    let qcfg = cfg.quick_search;
    let expected_path = resolve_quick_index_path(qcfg.index_dir.as_deref());
    let (_, expected_hash) = quick_config_roots_and_hash(&qcfg);
    {
        let mut store = quick_status_store().lock();
        if let Some(st) = store.as_ref() {
            if !paths_equal_icase(&st.snapshot_path, &expected_path) {
                *store = None;
            }
        }
    }
    if effective == EffectiveSearchEngine::FileButler {
        cancel_standalone_scan();
        *quick_status_store().lock() = None;
        SEARCH_HOST.with(|cell| {
            if let Ok(guard) = cell.try_borrow() {
                if let Some(host) = guard.as_ref() {
                    if let Some(w) = host.worker.as_ref() {
                        w.request_release_quick_index();
                    }
                }
            }
        });
        crate::settings::post_refresh_search_status();
        return;
    }

    let has_worker = SEARCH_HOST.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().map(|h| h.worker.is_some()))
            .unwrap_or(false)
    });
    if has_worker {
        // 发送异步切换命令前先基于磁盘快照头更新状态（避免异步回写倒退覆盖已完成状态）。
        let inspected = inspect_quick_index_snapshot(&qcfg);
        if inspected.loaded_from_snapshot && inspected.error.is_none() {
            update_shared_quick_status(expected_hash, inspected, 0);
        } else {
            update_shared_quick_status(
                expected_hash,
                QuickSearchStatusSummary {
                    indexed_count: 0,
                    root_count: inspected.root_count,
                    scanning: true,
                    snapshot_path: expected_path,
                    error: None,
                    loaded_from_snapshot: false,
                },
                0,
            );
        }
        SEARCH_HOST.with(|cell| {
            if let Ok(guard) = cell.try_borrow() {
                if let Some(host) = guard.as_ref() {
                    if let Some(w) = host.worker.as_ref() {
                        w.cancel_running_scan();
                        w.sync_builtin_roots(qcfg.clone());
                    }
                }
            }
        });
    } else {
        cancel_standalone_scan();
        let inspected = inspect_quick_index_snapshot(&qcfg);
        if inspected.loaded_from_snapshot && inspected.error.is_none() {
            update_shared_quick_status(expected_hash, inspected, 0);
        } else {
            spawn_or_queue_standalone_scan(qcfg, false);
        }
    }
}

/// 触发后台强制重建独立极速索引快照（兼容浮层尚未打开的零开销冷态）。
pub fn request_quick_index_rebuild() {
    let qcfg_opt = SEARCH_HOST.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().map(|h| h.ctx.config.lock().quick_search.clone()))
    });
    let Some(qcfg) = qcfg_opt else {
        return;
    };
    let dispatched_to_worker = SEARCH_HOST.with(|cell| {
        let Ok(guard) = cell.try_borrow() else {
            return false;
        };
        let Some(host) = guard.as_ref() else {
            return false;
        };
        if let Some(w) = host.worker.as_ref() {
            w.request_rebuild_quick_index(qcfg.clone());
            true
        } else {
            false
        }
    });
    if !dispatched_to_worker {
        spawn_or_queue_standalone_scan(qcfg, true);
    }
}

fn spawn_or_queue_standalone_scan(qcfg: QuickSearchConfig, force: bool) {
    let (roots, req_hash) = quick_config_roots_and_hash(&qcfg);
    let req_snap = resolve_quick_index_path(qcfg.index_dir.as_deref());
    let (my_epoch, cancel_flag, root_count, snapshot_path) = {
        let mut st = standalone_scan_state().lock();
        if st.running {
            let same_path = st
                .active_snapshot_path
                .as_deref()
                .is_some_and(|p| paths_equal_icase(p, &req_snap));
            if !force && st.active_hash == Some(req_hash) && same_path && st.pending_cfg.is_none() {
                return;
            }
            st.epoch = st.epoch.wrapping_add(1);
            if let Some(flag) = st.active_cancel.as_ref() {
                flag.store(true, Ordering::Release);
            }
            st.pending_cfg = Some(qcfg);
            // 固定锁序（standalone_scan_state -> quick_status_store）原子发布排队扫描态，防止状态倒退覆盖。
            *quick_status_store().lock() = Some(StoredQuickStatus {
                roots_hash: req_hash,
                snapshot_path: req_snap.clone(),
                summary: QuickSearchStatusSummary {
                    indexed_count: 0,
                    root_count: roots.len(),
                    scanning: true,
                    snapshot_path: req_snap,
                    error: None,
                    loaded_from_snapshot: false,
                },
            });
            drop(st);
            crate::settings::post_refresh_search_status();
            return;
        }
        st.epoch = st.epoch.wrapping_add(1);
        st.running = true;
        st.active_hash = Some(req_hash);
        st.active_snapshot_path = Some(req_snap.clone());
        st.pending_cfg = None;
        let flag = Arc::new(AtomicBool::new(false));
        st.active_cancel = Some(Arc::clone(&flag));
        (st.epoch, flag, roots.len(), req_snap)
    };

    update_shared_quick_status(
        req_hash,
        QuickSearchStatusSummary {
            indexed_count: 0,
            root_count,
            scanning: true,
            snapshot_path: snapshot_path.clone(),
            error: None,
            loaded_from_snapshot: false,
        },
        0,
    );

    let spawn_res = thread::Builder::new()
        .name("onering-quick-scan".to_string())
        .spawn(move || {
            let mut cur_epoch = my_epoch;
            let mut cur_cfg = qcfg;
            let mut cur_flag = cancel_flag;

            loop {
                let (cur_roots, cur_hash) = quick_config_roots_and_hash(&cur_cfg);
                let cur_snap = resolve_quick_index_path(cur_cfg.index_dir.as_deref());
                let result = QuickIndex::build_with_mode(
                    &cur_roots,
                    cur_cfg.max_depth,
                    cur_cfg.max_entries,
                    cur_cfg.include_default_roots,
                    Some(&cur_flag),
                );
                let save_err = match &result {
                    Ok(idx) => save_snapshot_if_not_cancelled(idx, &cur_snap, &cur_flag),
                    Err(_) => None,
                };

                let (is_current, next_job) = {
                    let mut st = standalone_scan_state().lock();
                    let current = st.epoch == cur_epoch && !cur_flag.load(Ordering::Acquire);
                    if let Some(pending) = st.pending_cfg.take() {
                        let (_, next_hash) = quick_config_roots_and_hash(&pending);
                        let next_snap = resolve_quick_index_path(pending.index_dir.as_deref());
                        st.epoch = st.epoch.wrapping_add(1);
                        let next_flag = Arc::new(AtomicBool::new(false));
                        st.active_hash = Some(next_hash);
                        st.active_snapshot_path = Some(next_snap.clone());
                        st.active_cancel = Some(Arc::clone(&next_flag));
                        (
                            false,
                            Some((st.epoch, pending, next_flag, next_hash, next_snap)),
                        )
                    } else {
                        st.running = false;
                        st.active_hash = None;
                        st.active_snapshot_path = None;
                        st.active_cancel = None;
                        (current, None)
                    }
                };

                if is_current {
                    let status = match result {
                        Ok(idx) => QuickSearchStatusSummary {
                            indexed_count: idx.len(),
                            root_count: idx.root_count(),
                            scanning: false,
                            snapshot_path: cur_snap,
                            error: save_err.clone(),
                            loaded_from_snapshot: save_err.is_none(),
                        },
                        Err(e) => QuickSearchStatusSummary {
                            indexed_count: 0,
                            root_count: cur_roots.len(),
                            scanning: false,
                            snapshot_path: cur_snap,
                            error: if e == "扫描已取消" { None } else { Some(e) },
                            loaded_from_snapshot: false,
                        },
                    };
                    update_shared_quick_status(cur_hash, status, 0);
                }

                if let Some((next_epoch, next_cfg, next_flag, next_hash, next_snap)) = next_job {
                    let next_roots = scan_roots_for_config(&next_cfg);
                    update_shared_quick_status(
                        next_hash,
                        QuickSearchStatusSummary {
                            indexed_count: 0,
                            root_count: next_roots.len(),
                            scanning: true,
                            snapshot_path: next_snap,
                            error: None,
                            loaded_from_snapshot: false,
                        },
                        0,
                    );
                    cur_epoch = next_epoch;
                    cur_cfg = next_cfg;
                    cur_flag = next_flag;
                } else {
                    break;
                }
            }
        });
    if spawn_res.is_err() {
        let mut st = standalone_scan_state().lock();
        if st.epoch == my_epoch {
            st.running = false;
            st.active_hash = None;
            st.active_snapshot_path = None;
            st.active_cancel = None;
        }
        update_shared_quick_status(
            req_hash,
            QuickSearchStatusSummary {
                indexed_count: 0,
                root_count,
                scanning: false,
                snapshot_path,
                error: Some("无法创建后台索引扫描线程".to_string()),
                loaded_from_snapshot: false,
            },
            0,
        );
    }
}

pub struct SearchOverlayContext {
    pub config: Arc<Mutex<AppConfig>>,
}

struct SearchPalette {
    bg: D2D1_COLOR_F,
    row_selected: D2D1_COLOR_F,
    row_selected_border: D2D1_COLOR_F,
    footer_bg: D2D1_COLOR_F,
    divider: D2D1_COLOR_F,
    text: D2D1_COLOR_F,
    text_secondary: D2D1_COLOR_F,
    muted: D2D1_COLOR_F,
    accent: D2D1_COLOR_F,
    accent_soft: D2D1_COLOR_F,
    btn_bg: D2D1_COLOR_F,
    btn_border: D2D1_COLOR_F,
    btn_hover: D2D1_COLOR_F,
    keycap_bg: D2D1_COLOR_F,
    keycap_border: D2D1_COLOR_F,
    danger: D2D1_COLOR_F,
    scrollbar: D2D1_COLOR_F,
    on_accent: D2D1_COLOR_F,
    is_dark: bool,
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

impl SearchPalette {
    /// 与设置页一致的「柔雾暖纸亮色 / 纯中性炭黑深色」双色板，去拼贴感、重层次。
    fn for_dark(is_dark: bool) -> Self {
        if is_dark {
            Self {
                bg: rgba(0.110, 0.110, 0.118, 1.0),                 // #1C1C1E 统一主底色
                row_selected: rgba(1.0, 1.0, 1.0, 0.075),           // 柔和悬浮选中底
                row_selected_border: rgba(1.0, 1.0, 1.0, 0.10),     // 极细内描边
                footer_bg: rgba(0.094, 0.094, 0.102, 1.0),          // #18181A 微沉底栏
                divider: rgba(1.0, 1.0, 1.0, 0.075),
                text: rgba(0.945, 0.945, 0.953, 1.0),               // #F1F1F3
                text_secondary: rgba(0.680, 0.680, 0.706, 1.0),     // #ADADB4
                muted: rgba(0.545, 0.545, 0.568, 1.0),              // #8B8B91
                accent: rgba(0.039, 0.518, 1.0, 1.0),               // #0A84FF
                accent_soft: rgba(0.039, 0.518, 1.0, 0.20),
                btn_bg: rgba(1.0, 1.0, 1.0, 0.055),
                btn_border: rgba(1.0, 1.0, 1.0, 0.095),
                btn_hover: rgba(1.0, 1.0, 1.0, 0.11),
                keycap_bg: rgba(1.0, 1.0, 1.0, 0.055),
                keycap_border: rgba(1.0, 1.0, 1.0, 0.10),
                danger: rgba(1.0, 0.34, 0.30, 1.0),
                scrollbar: rgba(1.0, 1.0, 1.0, 0.16),
                on_accent: rgba(1.0, 1.0, 1.0, 1.0),
                is_dark: true,
            }
        } else {
            Self {
                bg: rgba(0.965, 0.961, 0.945, 1.0),                 // #F6F5F1 无光纸白
                row_selected: rgba(0.0, 0.443, 0.890, 0.085),       // 柔和系统蓝轻托底
                row_selected_border: rgba(0.0, 0.443, 0.890, 0.18),
                footer_bg: rgba(0.933, 0.929, 0.910, 1.0),          // #EEECE8 微沉暖底栏
                divider: rgba(0.114, 0.114, 0.106, 0.08),
                text: rgba(0.114, 0.114, 0.106, 1.0),               // #1D1D1B
                text_secondary: rgba(0.320, 0.316, 0.298, 1.0),
                muted: rgba(0.455, 0.451, 0.427, 1.0),              // #74736D
                accent: rgba(0.0, 0.443, 0.890, 1.0),               // #0071E3
                accent_soft: rgba(0.0, 0.443, 0.890, 0.15),
                btn_bg: rgba(0.114, 0.114, 0.106, 0.045),
                btn_border: rgba(0.114, 0.114, 0.106, 0.11),
                btn_hover: rgba(0.114, 0.114, 0.106, 0.09),
                keycap_bg: rgba(0.114, 0.114, 0.106, 0.055),
                keycap_border: rgba(0.114, 0.114, 0.106, 0.11),
                danger: rgba(0.839, 0.157, 0.157, 1.0),
                scrollbar: rgba(0.114, 0.114, 0.106, 0.18),
                on_accent: rgba(1.0, 1.0, 1.0, 1.0),
                is_dark: false,
            }
        }
    }

    /// 针对文件类型给出克制低饱和的语义徽标配色（底色, 边框色, 文字色）。
    fn badge_colors(
        &self,
        ext: &str,
        category: &str,
        is_selected: bool,
    ) -> (D2D1_COLOR_F, D2D1_COLOR_F, D2D1_COLOR_F) {
        let e = ext.trim().trim_start_matches('.').to_ascii_lowercase();
        let c = category.to_ascii_lowercase();
        let kind = if matches!(e.as_str(), "mp3" | "wav" | "flac" | "aac" | "ogg" | "m4a")
            || matches!(c.as_str(), "audio" | "music")
        {
            "audio"
        } else if matches!(e.as_str(), "mp4" | "mkv" | "mov" | "avi" | "webm") || c == "video" {
            "video"
        } else if matches!(e.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "bmp")
            || matches!(c.as_str(), "image" | "photo")
        {
            "image"
        } else if matches!(
            e.as_str(),
            "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "md" | "txt"
        ) || matches!(c.as_str(), "document" | "doc")
        {
            "doc"
        } else if matches!(e.as_str(), "zip" | "7z" | "rar" | "tar" | "gz") || c == "archive" {
            "archive"
        } else if matches!(
            e.as_str(),
            "rs" | "py" | "js" | "ts" | "tsx" | "json" | "toml" | "html" | "css" | "sql" | "c"
                | "cpp" | "go"
        ) || c == "code"
        {
            "code"
        } else {
            "neutral"
        };

        let boost = if is_selected { 0.04 } else { 0.0 };
        if self.is_dark {
            match kind {
                "audio" => (
                    rgba(0.24, 0.49, 0.96, 0.16 + boost),
                    rgba(0.38, 0.62, 1.0, 0.24),
                    rgba(0.55, 0.76, 1.0, 0.96),
                ),
                "video" => (
                    rgba(0.54, 0.36, 0.96, 0.16 + boost),
                    rgba(0.66, 0.50, 1.0, 0.24),
                    rgba(0.76, 0.65, 1.0, 0.96),
                ),
                "image" => (
                    rgba(0.18, 0.72, 0.54, 0.16 + boost),
                    rgba(0.28, 0.80, 0.62, 0.24),
                    rgba(0.45, 0.88, 0.72, 0.96),
                ),
                "doc" => (
                    rgba(0.92, 0.58, 0.22, 0.15 + boost),
                    rgba(0.96, 0.68, 0.34, 0.24),
                    rgba(0.98, 0.76, 0.48, 0.96),
                ),
                "archive" => (
                    rgba(0.84, 0.68, 0.28, 0.14 + boost),
                    rgba(0.90, 0.76, 0.38, 0.22),
                    rgba(0.94, 0.82, 0.50, 0.94),
                ),
                "code" => (
                    rgba(0.22, 0.68, 0.84, 0.15 + boost),
                    rgba(0.36, 0.78, 0.92, 0.22),
                    rgba(0.52, 0.86, 0.96, 0.95),
                ),
                _ => (
                    rgba(1.0, 1.0, 1.0, 0.075 + boost),
                    rgba(1.0, 1.0, 1.0, 0.11),
                    rgba(0.76, 0.76, 0.80, 0.95),
                ),
            }
        } else {
            match kind {
                "audio" => (
                    rgba(0.0, 0.44, 0.89, 0.11 + boost),
                    rgba(0.0, 0.44, 0.89, 0.20),
                    rgba(0.0, 0.36, 0.76, 1.0),
                ),
                "video" => (
                    rgba(0.42, 0.24, 0.82, 0.11 + boost),
                    rgba(0.42, 0.24, 0.82, 0.20),
                    rgba(0.36, 0.20, 0.72, 1.0),
                ),
                "image" => (
                    rgba(0.08, 0.55, 0.40, 0.11 + boost),
                    rgba(0.08, 0.55, 0.40, 0.20),
                    rgba(0.06, 0.46, 0.33, 1.0),
                ),
                "doc" => (
                    rgba(0.78, 0.42, 0.08, 0.11 + boost),
                    rgba(0.78, 0.42, 0.08, 0.20),
                    rgba(0.66, 0.34, 0.06, 1.0),
                ),
                "archive" => (
                    rgba(0.65, 0.48, 0.08, 0.11 + boost),
                    rgba(0.65, 0.48, 0.08, 0.20),
                    rgba(0.54, 0.40, 0.06, 1.0),
                ),
                "code" => (
                    rgba(0.06, 0.48, 0.64, 0.11 + boost),
                    rgba(0.06, 0.48, 0.64, 0.20),
                    rgba(0.04, 0.40, 0.54, 1.0),
                ),
                _ => (
                    rgba(0.114, 0.114, 0.106, 0.065 + boost),
                    rgba(0.114, 0.114, 0.106, 0.12),
                    rgba(0.32, 0.32, 0.30, 1.0),
                ),
            }
        }
    }
}

struct SearchResources {
    d2d_factory: ID2D1Factory,
    dwrite_factory: IDWriteFactory,
    round_stroke: Option<ID2D1StrokeStyle>,
    fmt_input: IDWriteTextFormat,
    fmt_name: IDWriteTextFormat,
    fmt_path: IDWriteTextFormat,
    fmt_empty: IDWriteTextFormat,
    fmt_meta: IDWriteTextFormat,
    fmt_badge: IDWriteTextFormat,
    fmt_keycap: IDWriteTextFormat,
    fmt_footer: IDWriteTextFormat,
    fmt_btn: IDWriteTextFormat,
}

impl SearchResources {
    fn create() -> Result<Self, String> {
        unsafe {
            let d2d_factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    .map_err(|e| format!("创建搜索浮层 D2D 工厂失败: {e}"))?;
            let dwrite_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("创建搜索浮层 DWrite 工厂失败: {e}"))?;

            let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                ..Default::default()
            };
            let round_stroke = d2d_factory.CreateStrokeStyle(&stroke_props, None).ok();

            let make_fmt = |size: f32, weight, align| -> Result<IDWriteTextFormat, String> {
                let fmt = dwrite_factory
                    .CreateTextFormat(
                        w!("Segoe UI Variable Text"),
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        w!("zh-CN"),
                    )
                    .or_else(|_| {
                        dwrite_factory.CreateTextFormat(
                            w!("Microsoft YaHei UI"),
                            None,
                            weight,
                            DWRITE_FONT_STYLE_NORMAL,
                            DWRITE_FONT_STRETCH_NORMAL,
                            size,
                            w!("zh-CN"),
                        )
                    })
                    .map_err(|e| format!("创建搜索浮层字体失败: {e}"))?;
                let _ = fmt.SetTextAlignment(align);
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let trim = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                if let Ok(ellipsis) = dwrite_factory.CreateEllipsisTrimmingSign(&fmt) {
                    let _ = fmt.SetTrimming(&trim, &ellipsis);
                }
                Ok(fmt)
            };

            Ok(Self {
                fmt_input: make_fmt(15.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                fmt_name: make_fmt(13.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                fmt_path: make_fmt(11.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                fmt_empty: make_fmt(12.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                fmt_meta: make_fmt(11.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
                fmt_badge: make_fmt(9.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                fmt_keycap: make_fmt(10.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                fmt_footer: make_fmt(11.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                fmt_btn: make_fmt(11.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                round_stroke,
                d2d_factory,
                dwrite_factory,
            })
        }
    }
}

#[derive(Debug, Clone)]
struct QueryTask {
    generation: u64,
    query: String,
    engine: EffectiveSearchEngine,
    db_path: PathBuf,
    quick_cfg: QuickSearchConfig,
    max_results: usize,
    enqueued_at: Instant,
}

struct ScanCompletion {
    epoch: u64,
    roots_hash: u64,
    result: Result<QuickIndex, String>,
    save_error: Option<String>,
    snapshot_path: PathBuf,
    root_count: usize,
}

struct WorkerState {
    notify_hwnd: isize,
    pending_query: Option<QueryTask>,
    ensure_builtin_cfg: Option<QuickSearchConfig>,
    sync_builtin_cfg: Option<QuickSearchConfig>,
    rebuild_builtin_cfg: Option<QuickSearchConfig>,
    completed_scan: Option<ScanCompletion>,
    release_quick_index: bool,
    clear_refresh_query: bool,
    close_db: bool,
    shutdown: bool,
    latest_result: Option<(u64, EffectiveSearchEngine, SearchResponse)>,
}

struct SearchWorker {
    shared: Arc<(Mutex<WorkerState>, Condvar)>,
    active_interrupt: Arc<Mutex<Option<CatalogInterruptHandle>>>,
    active_mem_cancel: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    active_scan_cancel: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    handle: Option<JoinHandle<()>>,
}

impl SearchWorker {
    fn start(hwnd: HWND) -> Result<Self, String> {
        let shared = Arc::new((
            Mutex::new(WorkerState {
                notify_hwnd: hwnd.0 as isize,
                pending_query: None,
                ensure_builtin_cfg: None,
                sync_builtin_cfg: None,
                rebuild_builtin_cfg: None,
                completed_scan: None,
                release_quick_index: false,
                clear_refresh_query: false,
                close_db: false,
                shutdown: false,
                latest_result: None,
            }),
            Condvar::new(),
        ));
        let active_interrupt = Arc::new(Mutex::new(None));
        let active_mem_cancel = Arc::new(Mutex::new(None));
        let active_scan_cancel = Arc::new(Mutex::new(None));
        let shared_bg = Arc::clone(&shared);
        let interrupt_bg = Arc::clone(&active_interrupt);
        let mem_cancel_bg = Arc::clone(&active_mem_cancel);
        let cancel_bg = Arc::clone(&active_scan_cancel);
        let handle = thread::Builder::new()
            .name("onering-search".to_string())
            .spawn(move || search_worker_loop(shared_bg, interrupt_bg, mem_cancel_bg, cancel_bg))
            .map_err(|e| format!("启动检索线程失败: {e}"))?;
        Ok(Self {
            shared,
            active_interrupt,
            active_mem_cancel,
            active_scan_cancel,
            handle: Some(handle),
        })
    }

    fn interrupt_running_query(&self) {
        let guard = self.active_interrupt.lock();
        if let Some(h) = *guard {
            h.interrupt();
        }
        if let Some(flag) = self.active_mem_cancel.lock().as_ref() {
            flag.store(true, Ordering::Release);
        }
    }

    fn cancel_running_scan(&self) {
        if let Some(flag) = self.active_scan_cancel.lock().as_ref() {
            flag.store(true, Ordering::Release);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn enqueue_query(
        &self,
        generation: u64,
        query: String,
        engine: EffectiveSearchEngine,
        db_path: PathBuf,
        quick_cfg: QuickSearchConfig,
        max_results: usize,
    ) {
        if engine == EffectiveSearchEngine::FileButler {
            self.interrupt_running_query();
        }
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock();
        st.close_db = false;
        st.clear_refresh_query = false;
        st.pending_query = Some(QueryTask {
            generation,
            query,
            engine,
            db_path,
            quick_cfg,
            max_results,
            enqueued_at: Instant::now(),
        });
        cv.notify_one();
    }

    fn ensure_builtin(&self, quick_cfg: QuickSearchConfig) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock();
        st.release_quick_index = false;
        st.ensure_builtin_cfg = Some(quick_cfg);
        cv.notify_one();
    }

    fn sync_builtin_roots(&self, quick_cfg: QuickSearchConfig) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock();
        st.release_quick_index = false;
        st.sync_builtin_cfg = Some(quick_cfg);
        cv.notify_one();
    }

    fn request_rebuild_quick_index(&self, quick_cfg: QuickSearchConfig) {
        self.cancel_running_scan();
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock();
        st.release_quick_index = false;
        st.rebuild_builtin_cfg = Some(quick_cfg);
        cv.notify_one();
    }

    fn request_release_quick_index(&self) {
        self.cancel_running_scan();
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock();
        st.ensure_builtin_cfg = None;
        st.sync_builtin_cfg = None;
        st.rebuild_builtin_cfg = None;
        st.completed_scan = None;
        st.release_quick_index = true;
        cv.notify_one();
    }

    fn clear_pending_query(&self) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock();
        st.pending_query = None;
        st.clear_refresh_query = true;
        cv.notify_one();
    }

    fn request_close_db(&self) {
        self.interrupt_running_query();
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock();
        st.pending_query = None;
        st.latest_result = None;
        st.clear_refresh_query = true;
        st.close_db = true;
        cv.notify_one();
    }

    fn take_latest_result(&self) -> Option<(u64, EffectiveSearchEngine, SearchResponse)> {
        let (lock, _) = &*self.shared;
        lock.lock().latest_result.take()
    }

    fn shutdown(&mut self) {
        self.interrupt_running_query();
        self.cancel_running_scan();
        let (lock, cv) = &*self.shared;
        {
            let mut st = lock.lock();
            st.shutdown = true;
            st.pending_query = None;
            st.ensure_builtin_cfg = None;
            st.sync_builtin_cfg = None;
            st.rebuild_builtin_cfg = None;
            st.notify_hwnd = 0;
            cv.notify_all();
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for SearchWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn close_cached_catalog(
    cached: &mut Option<(PathBuf, ReadOnlyCatalog)>,
    active_interrupt: &Mutex<Option<CatalogInterruptHandle>>,
) {
    // 先在锁保护下注销中断句柄，再关闭 SQLite 连接，确保绝无并发 use-after-free。
    {
        *active_interrupt.lock() = None;
    }
    *cached = None;
}

fn spawn_quick_scan_thread(
    shared: Arc<(Mutex<WorkerState>, Condvar)>,
    active_scan_cancel: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    epoch: u64,
    qcfg: QuickSearchConfig,
    notify_hwnd: isize,
) -> Option<(u64, PathBuf)> {
    // 接管扫描前先取消任何可能正在运行的冷态快照线程，杜绝双线程并行抢 IO 与互覆快照。
    cancel_standalone_scan();

    let (roots, roots_hash) = quick_config_roots_and_hash(&qcfg);
    let root_count = roots.len();
    let max_depth = qcfg.max_depth;
    let max_entries = qcfg.max_entries;
    let include_default_roots = qcfg.include_default_roots;
    let snapshot_path = resolve_quick_index_path(qcfg.index_dir.as_deref());
    let cancel_flag = Arc::new(AtomicBool::new(false));
    *active_scan_cancel.lock() = Some(Arc::clone(&cancel_flag));

    let (prev_count, prev_loaded) = {
        let guard = quick_status_store().lock();
        match guard.as_ref() {
            Some(s)
                if s.roots_hash == roots_hash
                    && paths_equal_icase(&s.snapshot_path, &snapshot_path) =>
            {
                (s.summary.indexed_count, s.summary.loaded_from_snapshot)
            }
            _ => (0, false),
        }
    };
    update_shared_quick_status(
        roots_hash,
        QuickSearchStatusSummary {
            indexed_count: prev_count,
            root_count,
            scanning: true,
            snapshot_path: snapshot_path.clone(),
            error: None,
            loaded_from_snapshot: prev_loaded,
        },
        notify_hwnd,
    );

    let spawn_snap_path = snapshot_path.clone();
    let spawn_res = thread::Builder::new()
        .name("onering-quick-scan".to_string())
        .spawn(move || {
            let result = QuickIndex::build_with_mode(
                &roots,
                max_depth,
                max_entries,
                include_default_roots,
                Some(&cancel_flag),
            );
            let save_error = match &result {
                Ok(idx) => save_snapshot_if_not_cancelled(idx, &spawn_snap_path, &cancel_flag),
                Err(_) => None,
            };
            let (lock, cv) = &*shared;
            let mut st = lock.lock();
            let existing_epoch = st.completed_scan.as_ref().map(|c| c.epoch);
            if !st.shutdown && should_replace_completed_scan(existing_epoch, epoch) {
                st.completed_scan = Some(ScanCompletion {
                    epoch,
                    roots_hash,
                    result,
                    save_error,
                    snapshot_path: spawn_snap_path,
                    root_count,
                });
                cv.notify_one();
            }
        });
    if spawn_res.is_ok() {
        Some((roots_hash, snapshot_path))
    } else {
        *active_scan_cancel.lock() = None;
        update_shared_quick_status(
            roots_hash,
            QuickSearchStatusSummary {
                indexed_count: prev_count,
                root_count,
                scanning: false,
                snapshot_path,
                error: Some("无法创建后台索引扫描线程".to_string()),
                loaded_from_snapshot: prev_loaded,
            },
            notify_hwnd,
        );
        None
    }
}

fn try_load_quick_snapshot(
    qcfg: &QuickSearchConfig,
    notify_hwnd: isize,
) -> Option<(QuickIndex, PathBuf)> {
    let (roots, expected_hash) = quick_config_roots_and_hash(qcfg);
    let snapshot_path = resolve_quick_index_path(qcfg.index_dir.as_deref());
    if !snapshot_path.is_file() {
        return None;
    }
    match QuickIndex::load_snapshot(&snapshot_path, expected_hash, roots.len()) {
        Ok(idx) => {
            update_shared_quick_status(
                expected_hash,
                QuickSearchStatusSummary {
                    indexed_count: idx.len(),
                    root_count: idx.root_count(),
                    scanning: false,
                    snapshot_path: snapshot_path.clone(),
                    error: None,
                    loaded_from_snapshot: true,
                },
                notify_hwnd,
            );
            Some((idx, snapshot_path))
        }
        Err(_) => None,
    }
}

enum WorkerEvent {
    ReleaseQuick,
    ScanDone(ScanCompletion),
    RebuildQuick(QuickSearchConfig),
    SyncQuick(QuickSearchConfig),
    EnsureQuick(QuickSearchConfig),
    RunQuery(QueryTask),
}

fn queue_pending_rescan(
    qcfg: QuickSearchConfig,
    pending_rescan_cfg: &mut Option<QuickSearchConfig>,
    active_scan_cancel: &Mutex<Option<Arc<AtomicBool>>>,
    quick_index: &Option<QuickIndex>,
    loaded_snapshot_path: Option<&std::path::Path>,
    notify_hwnd: isize,
) {
    if let Some(flag) = active_scan_cancel.lock().as_ref() {
        flag.store(true, Ordering::Release);
    }
    let (roots, req_hash) = quick_config_roots_and_hash(&qcfg);
    let req_snap = resolve_quick_index_path(qcfg.index_dir.as_deref());
    let same_loaded = loaded_snapshot_path.is_some_and(|p| paths_equal_icase(p, &req_snap));
    let (indexed_count, loaded_from_snapshot) = if same_loaded {
        let count = quick_index.as_ref().map(|i| i.len()).unwrap_or(0);
        (count, count > 0)
    } else {
        (0, false)
    };
    *pending_rescan_cfg = Some(qcfg);
    update_shared_quick_status(
        req_hash,
        QuickSearchStatusSummary {
            indexed_count,
            root_count: roots.len(),
            scanning: true,
            snapshot_path: req_snap,
            error: None,
            loaded_from_snapshot,
        },
        notify_hwnd,
    );
}

fn search_worker_loop(
    shared: Arc<(Mutex<WorkerState>, Condvar)>,
    active_interrupt: Arc<Mutex<Option<CatalogInterruptHandle>>>,
    active_mem_cancel: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    active_scan_cancel: Arc<Mutex<Option<Arc<AtomicBool>>>>,
) {
    let mut cached_catalog: Option<(PathBuf, ReadOnlyCatalog)> = None;
    let mut cached_mem_catalog: Option<(PathBuf, (u64, u64), MappedMemCatalog)> = None;
    let mut quick_index: Option<QuickIndex> = None;
    let mut loaded_snapshot_path: Option<PathBuf> = None;
    let mut scan_epoch: u64 = 0;
    let mut active_scan_epoch: Option<u64> = None;
    let mut scan_running = false;
    let mut active_scan_hash: Option<u64> = None;
    let mut active_scan_path: Option<PathBuf> = None;
    let mut pending_rescan_cfg: Option<QuickSearchConfig> = None;
    let mut last_builtin_task: Option<QueryTask> = None;
    let mut has_bg_refreshed_once = false;
    let (lock, cv) = &*shared;

    loop {
        let (notify_hwnd, event) = {
            let mut st = lock.lock();
            loop {
                if st.shutdown {
                    drop(st);
                    drop(cached_mem_catalog);
                    *active_mem_cancel.lock() = None;
                    close_cached_catalog(&mut cached_catalog, &active_interrupt);
                    return;
                }
                if st.clear_refresh_query {
                    st.clear_refresh_query = false;
                    last_builtin_task = None;
                }
                if st.close_db {
                    st.close_db = false;
                    drop(st);
                    cached_mem_catalog = None;
                    *active_mem_cancel.lock() = None;
                    close_cached_catalog(&mut cached_catalog, &active_interrupt);
                    st = lock.lock();
                    continue;
                }
                // 每次循环仅消费最高优先级的一个事件，杜绝同批到达的其他请求被 continue 吞没。
                if st.release_quick_index {
                    st.release_quick_index = false;
                    break (st.notify_hwnd, WorkerEvent::ReleaseQuick);
                }
                if let Some(done) = st.completed_scan.take() {
                    break (st.notify_hwnd, WorkerEvent::ScanDone(done));
                }
                if let Some(rcfg) = st.rebuild_builtin_cfg.take() {
                    break (st.notify_hwnd, WorkerEvent::RebuildQuick(rcfg));
                }
                if let Some(scfg) = st.sync_builtin_cfg.take() {
                    break (st.notify_hwnd, WorkerEvent::SyncQuick(scfg));
                }
                if let Some(ecfg) = st.ensure_builtin_cfg.take() {
                    break (st.notify_hwnd, WorkerEvent::EnsureQuick(ecfg));
                }
                if let Some(ref q) = st.pending_query {
                    let debounce_ms = match q.engine {
                        EffectiveSearchEngine::Builtin => DEBOUNCE_BUILTIN_MS,
                        EffectiveSearchEngine::FileButler => {
                            if mem_snapshot_path_for_db(&q.db_path).is_file() {
                                DEBOUNCE_FILEBUTLER_MEM_MS
                            } else {
                                DEBOUNCE_FILEBUTLER_MS
                            }
                        }
                    };
                    let elapsed = q.enqueued_at.elapsed();
                    let debounce = Duration::from_millis(debounce_ms);
                    if elapsed < debounce {
                        let remain = debounce - elapsed;
                        cv.wait_for(&mut st, remain);
                        continue;
                    }
                    let qtask = st.pending_query.take().unwrap();
                    break (st.notify_hwnd, WorkerEvent::RunQuery(qtask));
                }
                cv.wait(&mut st);
            }
        };

        let task = match event {
            WorkerEvent::ReleaseQuick => {
                scan_epoch = scan_epoch.wrapping_add(1);
                if let Some(flag) = active_scan_cancel.lock().take() {
                    flag.store(true, Ordering::Release);
                }
                quick_index = None;
                loaded_snapshot_path = None;
                has_bg_refreshed_once = false;
                pending_rescan_cfg = None;
                last_builtin_task = None;
                scan_running = false;
                active_scan_epoch = None;
                active_scan_hash = None;
                active_scan_path = None;
                cancel_standalone_scan();
                *quick_status_store().lock() = None;
                crate::settings::post_refresh_search_status();
                continue;
            }
            WorkerEvent::ScanDone(done) => {
                if active_scan_epoch == Some(done.epoch) {
                    scan_running = false;
                    active_scan_epoch = None;
                    active_scan_hash = None;
                    active_scan_path = None;
                    *active_scan_cancel.lock() = None;
                }
                if done.epoch == scan_epoch {
                    match done.result {
                        Ok(idx) => {
                            let status = QuickSearchStatusSummary {
                                indexed_count: idx.len(),
                                root_count: idx.root_count(),
                                scanning: false,
                                snapshot_path: done.snapshot_path.clone(),
                                error: done.save_error.clone(),
                                loaded_from_snapshot: done.save_error.is_none(),
                            };
                            quick_index = Some(idx);
                            loaded_snapshot_path = if done.save_error.is_none() {
                                Some(done.snapshot_path)
                            } else {
                                None
                            };
                            has_bg_refreshed_once = true;
                            update_shared_quick_status(done.roots_hash, status, notify_hwnd);
                            // 若浮层仍可见且有挂起查询，用新索引静默重跑一次以瞬时刷新列表。
                            if let (Some(ref qtask), Some(ref idx_ref)) =
                                (&last_builtin_task, &quick_index)
                            {
                                let resp = idx_ref.search(&qtask.query, qtask.max_results);
                                publish_worker_result(
                                    lock,
                                    qtask.generation,
                                    EffectiveSearchEngine::Builtin,
                                    resp,
                                );
                            }
                        }
                        Err(e) => {
                            // 被主动取消时保留原有内存索引（仅当快照路径一致）或等待重启扫描；真实错误写入状态栏。
                            if pending_rescan_cfg.is_none() {
                                let is_cancelled = e == "扫描已取消";
                                let store_points_elsewhere = is_cancelled
                                    && quick_status_store().lock().as_ref().is_some_and(|s| {
                                        !paths_equal_icase(&s.snapshot_path, &done.snapshot_path)
                                    });
                                if !store_points_elsewhere {
                                    let same_loaded_path = loaded_snapshot_path
                                        .as_deref()
                                        .is_some_and(|p| paths_equal_icase(p, &done.snapshot_path));
                                    let existing_count = if same_loaded_path {
                                        quick_index.as_ref().map(|i| i.len()).unwrap_or(0)
                                    } else {
                                        0
                                    };
                                    let existing_hash = if same_loaded_path {
                                        quick_index
                                            .as_ref()
                                            .map(|i| i.roots_hash())
                                            .unwrap_or(done.roots_hash)
                                    } else {
                                        done.roots_hash
                                    };
                                    update_shared_quick_status(
                                        existing_hash,
                                        QuickSearchStatusSummary {
                                            indexed_count: existing_count,
                                            root_count: done.root_count,
                                            scanning: false,
                                            snapshot_path: done.snapshot_path,
                                            error: if is_cancelled { None } else { Some(e) },
                                            loaded_from_snapshot: existing_count > 0,
                                        },
                                        notify_hwnd,
                                    );
                                }
                            }
                        }
                    }
                }
                if !scan_running {
                    if let Some(next_cfg) = pending_rescan_cfg.take() {
                        scan_epoch = scan_epoch.wrapping_add(1);
                        if let Some((h, p)) = spawn_quick_scan_thread(
                            Arc::clone(&shared),
                            Arc::clone(&active_scan_cancel),
                            scan_epoch,
                            next_cfg,
                            notify_hwnd,
                        ) {
                            active_scan_epoch = Some(scan_epoch);
                            active_scan_hash = Some(h);
                            active_scan_path = Some(p);
                            scan_running = true;
                        }
                    }
                }
                continue;
            }
            WorkerEvent::RebuildQuick(rcfg) => {
                has_bg_refreshed_once = false;
                scan_epoch = scan_epoch.wrapping_add(1);
                if scan_running {
                    queue_pending_rescan(
                        rcfg,
                        &mut pending_rescan_cfg,
                        &active_scan_cancel,
                        &quick_index,
                        loaded_snapshot_path.as_deref(),
                        notify_hwnd,
                    );
                } else if let Some((h, p)) = spawn_quick_scan_thread(
                    Arc::clone(&shared),
                    Arc::clone(&active_scan_cancel),
                    scan_epoch,
                    rcfg,
                    notify_hwnd,
                ) {
                    active_scan_epoch = Some(scan_epoch);
                    active_scan_hash = Some(h);
                    active_scan_path = Some(p);
                    scan_running = true;
                }
                continue;
            }
            WorkerEvent::SyncQuick(scfg) | WorkerEvent::EnsureQuick(scfg) => {
                let (_, expected_hash) = quick_config_roots_and_hash(&scfg);
                let expected_path = resolve_quick_index_path(scfg.index_dir.as_deref());
                let path_mismatch = loaded_snapshot_path
                    .as_deref()
                    .is_none_or(|p| !paths_equal_icase(p, &expected_path));
                let need_reload = quick_index
                    .as_ref()
                    .is_none_or(|idx| idx.roots_hash() != expected_hash)
                    || path_mismatch;
                if need_reload {
                    if let Some((idx, snap_path)) = try_load_quick_snapshot(&scfg, notify_hwnd) {
                        quick_index = Some(idx);
                        loaded_snapshot_path = Some(snap_path);
                    } else {
                        quick_index = None;
                        loaded_snapshot_path = None;
                    }
                    has_bg_refreshed_once = false;
                }
                let already_scanning_same = scan_running
                    && active_scan_hash == Some(expected_hash)
                    && active_scan_path
                        .as_deref()
                        .is_some_and(|p| paths_equal_icase(p, &expected_path));
                if (!has_bg_refreshed_once || quick_index.is_none()) && !already_scanning_same {
                    scan_epoch = scan_epoch.wrapping_add(1);
                    if scan_running {
                        queue_pending_rescan(
                            scfg,
                            &mut pending_rescan_cfg,
                            &active_scan_cancel,
                            &quick_index,
                            loaded_snapshot_path.as_deref(),
                            notify_hwnd,
                        );
                    } else if let Some((h, p)) = spawn_quick_scan_thread(
                        Arc::clone(&shared),
                        Arc::clone(&active_scan_cancel),
                        scan_epoch,
                        scfg,
                        notify_hwnd,
                    ) {
                        active_scan_epoch = Some(scan_epoch);
                        active_scan_hash = Some(h);
                        active_scan_path = Some(p);
                        scan_running = true;
                    }
                }
                continue;
            }
            WorkerEvent::RunQuery(qtask) => qtask,
        };

        if task.query.trim().is_empty() {
            if task.engine == EffectiveSearchEngine::Builtin {
                last_builtin_task = None;
            }
            publish_worker_result(
                lock,
                task.generation,
                task.engine,
                SearchResponse {
                    items: Vec::new(),
                    elapsed_ms: 0.0,
                    error: None,
                },
            );
            continue;
        }

        match task.engine {
            EffectiveSearchEngine::Builtin => {
                // 切到内置引擎时顺带释放 FileButler SQLite 连接与内存映射（若有）。
                if cached_catalog.is_some() {
                    close_cached_catalog(&mut cached_catalog, &active_interrupt);
                }
                cached_mem_catalog = None;
                *active_mem_cancel.lock() = None;
                let roots = scan_roots_for_config(&task.quick_cfg);
                let expected_hash = compute_roots_signature_with_mode(
                    &roots,
                    task.quick_cfg.max_depth.clamp(1, 12),
                    task.quick_cfg.max_entries.clamp(5_000, 300_000),
                    task.quick_cfg.include_default_roots,
                );
                let expected_path = resolve_quick_index_path(task.quick_cfg.index_dir.as_deref());
                let path_mismatch = loaded_snapshot_path
                    .as_deref()
                    .is_none_or(|p| !paths_equal_icase(p, &expected_path));
                let hash_mismatch = quick_index
                    .as_ref()
                    .is_some_and(|idx| idx.roots_hash() != expected_hash);
                if hash_mismatch || path_mismatch {
                    quick_index = None;
                    loaded_snapshot_path = None;
                    has_bg_refreshed_once = false;
                }
                if quick_index.is_none() {
                    if let Some((idx, snap_path)) =
                        try_load_quick_snapshot(&task.quick_cfg, notify_hwnd)
                    {
                        quick_index = Some(idx);
                        loaded_snapshot_path = Some(snap_path);
                    }
                }
                last_builtin_task = Some(task.clone());

                let resp = if let Some(ref idx) = quick_index {
                    idx.search(&task.query, task.max_results)
                } else {
                    SearchResponse {
                        items: Vec::new(),
                        elapsed_ms: 0.0,
                        error: None,
                    }
                };
                publish_worker_result(lock, task.generation, EffectiveSearchEngine::Builtin, resp);

                let already_scanning_same = scan_running
                    && active_scan_hash == Some(expected_hash)
                    && active_scan_path
                        .as_deref()
                        .is_some_and(|p| paths_equal_icase(p, &expected_path));
                if (!has_bg_refreshed_once || quick_index.is_none()) && !already_scanning_same {
                    scan_epoch = scan_epoch.wrapping_add(1);
                    if scan_running {
                        queue_pending_rescan(
                            task.quick_cfg,
                            &mut pending_rescan_cfg,
                            &active_scan_cancel,
                            &quick_index,
                            loaded_snapshot_path.as_deref(),
                            notify_hwnd,
                        );
                    } else if let Some((h, p)) = spawn_quick_scan_thread(
                        Arc::clone(&shared),
                        Arc::clone(&active_scan_cancel),
                        scan_epoch,
                        task.quick_cfg,
                        notify_hwnd,
                    ) {
                        active_scan_epoch = Some(scan_epoch);
                        active_scan_hash = Some(h);
                        active_scan_path = Some(p);
                        scan_running = true;
                    }
                }
            }
            EffectiveSearchEngine::FileButler => {
                last_builtin_task = None;

                // 优先走 FileButler 同级 `catalog_mem.bin` 零拷贝只读 mmap（2 字中文 ~10–30 ms，且不计私有内存）
                let mem_path = mem_snapshot_path_for_db(&task.db_path);
                let mem_fp = file_fingerprint(&mem_path);
                let mut used_mem = false;
                if let Some(fp) = mem_fp {
                    let need_reopen_mem = match &cached_mem_catalog {
                        Some((p, old_fp, _)) => p != &mem_path || *old_fp != fp,
                        None => true,
                    };
                    if need_reopen_mem {
                        cached_mem_catalog = None;
                        if let Ok(mcat) = MappedMemCatalog::open(&mem_path) {
                            if cached_catalog.is_some() {
                                close_cached_catalog(&mut cached_catalog, &active_interrupt);
                            }
                            cached_mem_catalog = Some((mem_path.clone(), fp, mcat));
                        }
                    }
                    if let Some((_, _, mcat)) = cached_mem_catalog.as_ref() {
                        let mem_cancel = Arc::new(AtomicBool::new(false));
                        let skip_cancelled = {
                            let st = lock.lock();
                            st.shutdown || st.close_db || st.pending_query.is_some()
                        };
                        if skip_cancelled {
                            continue;
                        }
                        *active_mem_cancel.lock() = Some(Arc::clone(&mem_cancel));
                        let mem_res = mcat.search(&task.query, task.max_results, Some(&mem_cancel));
                        *active_mem_cancel.lock() = None;
                        match mem_res {
                            Ok(resp) => {
                                used_mem = true;
                                publish_worker_result(
                                    lock,
                                    task.generation,
                                    EffectiveSearchEngine::FileButler,
                                    resp,
                                );
                            }
                            Err(e) if e == "查询已取消" => {
                                continue;
                            }
                            Err(_) => {
                                // 若映射读取异常则释放并回退 SQLite
                                cached_mem_catalog = None;
                            }
                        }
                    }
                } else {
                    cached_mem_catalog = None;
                }
                if used_mem {
                    continue;
                }

                // 缺失或快照损坏时无缝回退只读 SQLite `catalog.db`
                let need_reopen = match &cached_catalog {
                    Some((p, _)) => p != &task.db_path,
                    None => true,
                };
                if need_reopen {
                    close_cached_catalog(&mut cached_catalog, &active_interrupt);
                    match ReadOnlyCatalog::open_readonly(&task.db_path) {
                        Ok(cat) => {
                            *active_interrupt.lock() = cat.interrupt_handle();
                            cached_catalog = Some((task.db_path.clone(), cat));
                        }
                        Err(e) => {
                            let resp = SearchResponse {
                                items: Vec::new(),
                                elapsed_ms: 0.0,
                                error: Some(e),
                            };
                            publish_worker_result(
                                lock,
                                task.generation,
                                EffectiveSearchEngine::FileButler,
                                resp,
                            );
                            continue;
                        }
                    }
                }
                let response = match cached_catalog.as_ref() {
                    Some((_, cat)) => match cat.search(&task.query, task.max_results) {
                        Ok(resp) => resp,
                        Err(e) => {
                            // 出错时丢弃旧连接，下次自动重连
                            close_cached_catalog(&mut cached_catalog, &active_interrupt);
                            SearchResponse {
                                items: Vec::new(),
                                elapsed_ms: 0.0,
                                error: Some(e),
                            }
                        }
                    },
                    None => SearchResponse {
                        items: Vec::new(),
                        elapsed_ms: 0.0,
                        error: Some("无法连接 FileButler 索引库".to_string()),
                    },
                };
                publish_worker_result(
                    lock,
                    task.generation,
                    EffectiveSearchEngine::FileButler,
                    response,
                );
            }
        }
    }
}

fn publish_worker_result(
    lock: &Mutex<WorkerState>,
    generation: u64,
    engine: EffectiveSearchEngine,
    response: SearchResponse,
) {
    let hwnd_raw = {
        let mut st = lock.lock();
        if st.shutdown || st.close_db {
            return;
        }
        st.latest_result = Some((generation, engine, response));
        st.notify_hwnd
    };
    if hwnd_raw != 0 {
        unsafe {
            let _ = PostMessageW(
                HWND(hwnd_raw as *mut c_void),
                WM_SEARCH_RESULTS,
                WPARAM(generation as usize),
                LPARAM(0),
            );
        }
    }
}

struct SearchOverlayHost {
    hwnd: HWND,
    ctx: SearchOverlayContext,
    res: Option<SearchResources>,
    rt: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    worker: Option<SearchWorker>,

    visible: bool,
    shown_at: Instant,
    scale: f32,
    anchor_x: i32,
    anchor_y: i32,
    logical_h: f32,

    query: String,
    ime_comp: String,
    select_all: bool,
    caret_visible: bool,
    generation: u64,
    searching: bool,
    active_engine: EffectiveSearchEngine,
    quick_scanning: bool,
    quick_indexed_count: usize,
    quick_status_error: Option<String>,
    items: Vec<SearchResultItem>,
    elapsed_ms: f64,
    error_msg: Option<String>,
    selected_idx: usize,
    scroll_offset: usize,

    hover_pos: (f32, f32),
    last_mouse_pos: (f32, f32),
    tracking_mouse_leave: bool,
    clear_btn_rect: Option<D2D_RECT_F>,
    open_fb_btn_rect: D2D_RECT_F,
    list_top_y: f32,
}

thread_local! {
    static SEARCH_HOST: RefCell<Option<SearchOverlayHost>> = const { RefCell::new(None) };
}

pub fn init_search_overlay_host(ctx: SearchOverlayContext) {
    let host = SearchOverlayHost {
        hwnd: HWND::default(),
        ctx,
        res: None,
        rt: None,
        brush: None,
        worker: None,
        visible: false,
        shown_at: Instant::now(),
        scale: 1.0,
        anchor_x: 0,
        anchor_y: 0,
        logical_h: INPUT_BAR_H + EMPTY_BODY_H + FOOTER_H,
        query: String::new(),
        ime_comp: String::new(),
        select_all: false,
        caret_visible: true,
        generation: 0,
        searching: false,
        active_engine: EffectiveSearchEngine::Builtin,
        quick_scanning: false,
        quick_indexed_count: 0,
        quick_status_error: None,
        items: Vec::new(),
        elapsed_ms: 0.0,
        error_msg: None,
        selected_idx: 0,
        scroll_offset: 0,
        hover_pos: (-1.0, -1.0),
        last_mouse_pos: (-1.0, -1.0),
        tracking_mouse_leave: false,
        clear_btn_rect: None,
        open_fb_btn_rect: D2D_RECT_F::default(),
        list_top_y: INPUT_BAR_H,
    };
    SEARCH_HOST.with(|cell| {
        *cell.borrow_mut() = Some(host);
    });
}

pub fn open_search_overlay(initial_char: Option<char>) {
    SEARCH_HOST.with(|cell| {
        let Ok(mut guard) = cell.try_borrow_mut() else {
            return;
        };
        let Some(host) = guard.as_mut() else {
            return;
        };
        if host.ensure_initialized().is_err() {
            return;
        }
        // 轮盘快打连续按键时，浮层可能已处于打开状态：直接追加字符而不清空已有查询。
        if host.visible {
            if let Some(ch) = initial_char {
                if !ch.is_control() && host.query.chars().count() < 128 {
                    host.query.push(ch);
                    host.trigger_async_search();
                }
            }
            return;
        }
        host.show_with_initial(initial_char);
    });
}

pub fn hide_search_overlay() {
    SEARCH_HOST.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(host) = guard.as_mut() {
                host.hide();
            }
        }
    });
}

pub fn destroy_search_overlay() {
    cancel_standalone_scan();
    SEARCH_HOST.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(mut host) = guard.take() {
                host.visible = false;
                if let Some(mut w) = host.worker.take() {
                    w.shutdown();
                }
                host.brush = None;
                host.rt = None;
                host.res = None;
                if !host.hwnd.0.is_null() {
                    unsafe {
                        let _ = KillTimer(host.hwnd, TIMER_CARET_ID);
                        let _ = DestroyWindow(host.hwnd);
                    }
                    host.hwnd = HWND::default();
                }
            }
        }
    });
}

impl SearchOverlayHost {
    fn ensure_initialized(&mut self) -> Result<(), String> {
        if self.res.is_none() {
            self.res = Some(SearchResources::create()?);
        }
        if self.hwnd.0.is_null() {
            self.create_hwnd()?;
        }
        if self.worker.is_none() {
            self.worker = Some(SearchWorker::start(self.hwnd)?);
        }
        Ok(())
    }

    fn create_hwnd(&mut self) -> Result<(), String> {
        unsafe {
            let hinst = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW 失败: {e}"))?;
            let cls = w!("OneRingSearchOverlayWnd");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(search_wnd_proc),
                hInstance: hinst.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: cls,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                cls,
                w!("OneRing 文件检索"),
                WS_POPUP,
                0,
                0,
                OVERLAY_WIDTH_LOGICAL as i32,
                (INPUT_BAR_H + EMPTY_BODY_H + FOOTER_H) as i32,
                None,
                None,
                hinst,
                None,
            )
            .map_err(|e| format!("创建搜索浮层窗口失败: {e}"))?;
            self.hwnd = hwnd;
            Ok(())
        }
    }

    fn apply_dwm_style(&self, is_dark: bool) {
        if self.hwnd.0.is_null() {
            return;
        }
        unsafe {
            let dark_val: u32 = if is_dark { 1 } else { 0 };
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(DWMWA_USE_IMMERSIVE_DARK_MODE),
                &dark_val as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
            let corner = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(DWMWA_WINDOW_CORNER_PREFERENCE),
                &corner as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
            // COLORREF 格式 0x00BBGGRR：交由 Win11 DWM 原生绘制严丝合缝贴合圆角的 1px 边框。
            let border_color: u32 = if is_dark { 0x003A3A3A } else { 0x00C6CACD };
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(DWMWA_BORDER_COLOR),
                &border_color as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
    }

    fn compute_desired_logical_height(&self) -> f32 {
        if self.items.is_empty() {
            INPUT_BAR_H + EMPTY_BODY_H + FOOTER_H
        } else {
            let vis = self.items.len().min(MAX_VISIBLE_ROWS) as f32;
            INPUT_BAR_H + LIST_PAD_Y * 2.0 + vis * ROW_H + FOOTER_H
        }
    }

    fn position_and_resize(&mut self, recalculate_monitor: bool) {
        let (cx, cy) = if recalculate_monitor {
            let pos = get_cursor_pos();
            self.anchor_x = pos.0;
            self.anchor_y = pos.1;
            pos
        } else {
            (self.anchor_x, self.anchor_y)
        };
        let (work_rect, scale_f64) = get_monitor_info_at_point(cx, cy);
        let scale = scale_f64.max(1.0) as f32;
        self.scale = scale;

        let work_w = (work_rect.right - work_rect.left).max(400);
        let work_h = (work_rect.bottom - work_rect.top).max(300);
        let max_logical_h = ((work_h as f32 / scale) * 0.75).max(180.0);
        self.logical_h = self.compute_desired_logical_height().min(max_logical_h);

        let phys_w = (OVERLAY_WIDTH_LOGICAL * scale).round() as i32;
        let phys_h = (self.logical_h * scale).round() as i32;
        let left = work_rect.left + (work_w - phys_w) / 2;
        let top_offset = ((work_h as f32) * 0.18).min(150.0 * scale) as i32;
        let top = (work_rect.top + top_offset).min(work_rect.bottom - phys_h - 8);

        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                left.max(work_rect.left),
                top.max(work_rect.top),
                phys_w,
                phys_h,
                if self.visible { SWP_SHOWWINDOW } else { SWP_NOZORDER },
            );
            let dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
            self.scale = (dpi / 96.0).max(1.0);
            if let Some(rt) = self.rt.as_ref() {
                let _ = rt.Resize(&D2D_SIZE_U {
                    width: phys_w.max(1) as u32,
                    height: phys_h.max(1) as u32,
                });
                rt.SetDpi(dpi, dpi);
            }
        }
    }

    fn show_with_initial(&mut self, initial_char: Option<char>) {
        let (is_dark, effective, quick_cfg) = {
            let cfg = self.ctx.config.lock();
            (
                resolve_is_dark(&cfg.appearance.theme),
                compute_effective_engine(&cfg),
                cfg.quick_search.clone(),
            )
        };
        self.active_engine = effective;
        self.apply_dwm_style(is_dark);

        self.query.clear();
        self.ime_comp.clear();
        self.select_all = false;
        self.items.clear();
        self.error_msg = None;
        self.elapsed_ms = 0.0;
        self.selected_idx = 0;
        self.scroll_offset = 0;
        self.searching = false;
        self.caret_visible = true;
        self.hover_pos = (-1.0, -1.0);
        self.last_mouse_pos = (-1.0, -1.0);
        self.tracking_mouse_leave = false;
        self.sync_quick_status_fields();

        if let Some(w) = self.worker.as_ref() {
            match effective {
                EffectiveSearchEngine::Builtin => w.ensure_builtin(quick_cfg),
                EffectiveSearchEngine::FileButler => w.request_release_quick_index(),
            }
        }

        if let Some(ch) = initial_char {
            if !ch.is_control() {
                self.query.push(ch);
            }
        }

        self.visible = true;
        self.shown_at = Instant::now();
        self.position_and_resize(true);

        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(self.hwnd);
            let _ = SetTimer(self.hwnd, TIMER_CARET_ID, TIMER_CARET_MS, None);
        }

        if !self.query.is_empty() {
            self.trigger_async_search();
        }
        self.request_paint();
    }

    fn sync_quick_status_fields(&mut self) {
        let qcfg = self.ctx.config.lock().quick_search.clone();
        let expected_path = resolve_quick_index_path(qcfg.index_dir.as_deref());
        let (_, expected_hash) = quick_config_roots_and_hash(&qcfg);
        if let Some(st) = quick_status_store().lock().clone() {
            if should_accept_cached_quick_status(
                st.roots_hash,
                &st.snapshot_path,
                &st.summary,
                expected_hash,
                &expected_path,
            ) {
                self.quick_scanning = st.summary.scanning;
                self.quick_indexed_count = st.summary.indexed_count;
                self.quick_status_error = st.summary.error;
                return;
            }
        }
        self.quick_scanning = false;
        self.quick_indexed_count = 0;
        self.quick_status_error = None;
    }

    fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        self.generation = self.generation.wrapping_add(1);
        self.query.clear();
        self.ime_comp.clear();
        self.select_all = false;
        self.items.clear();
        self.error_msg = None;
        self.searching = false;
        self.selected_idx = 0;
        self.scroll_offset = 0;
        self.tracking_mouse_leave = false;
        self.hover_pos = (-1.0, -1.0);
        if let Some(w) = self.worker.as_ref() {
            w.request_close_db();
        }
        // 隐藏浮层时释放软件 Direct2D 渲染目标与画刷（保留 res 工厂与隐藏 hwnd，下次打开毫秒级重建）。
        self.brush = None;
        self.rt = None;
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_CARET_ID);
            if !self.hwnd.0.is_null() {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        trim_process_working_set();
    }

    fn trigger_async_search(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.caret_visible = true;
        let full_q = self.effective_query_text();
        if full_q.trim().is_empty() {
            self.searching = false;
            self.items.clear();
            self.error_msg = None;
            self.elapsed_ms = 0.0;
            self.selected_idx = 0;
            self.scroll_offset = 0;
            if let Some(w) = self.worker.as_ref() {
                w.clear_pending_query();
            }
            self.position_and_resize(false);
            self.request_paint();
            return;
        }

        let (effective, db_path, quick_cfg, max_results) = {
            let cfg = self.ctx.config.lock();
            (
                compute_effective_engine(&cfg),
                resolve_catalog_db_path(cfg.filebutler.data_dir.as_deref()),
                cfg.quick_search.clone(),
                cfg.filebutler.max_results.clamp(5, 30),
            )
        };
        self.active_engine = effective;
        self.searching = true;
        if let Some(w) = self.worker.as_ref() {
            if effective == EffectiveSearchEngine::FileButler {
                w.request_release_quick_index();
            }
            w.enqueue_query(
                self.generation,
                full_q,
                effective,
                db_path,
                quick_cfg,
                max_results,
            );
        }
        self.request_paint();
    }

    fn effective_query_text(&self) -> String {
        if self.ime_comp.is_empty() {
            self.query.clone()
        } else {
            format!("{}{}", self.query, self.ime_comp)
        }
    }

    fn handle_search_results(&mut self) {
        if !self.visible {
            return;
        }
        let Some((gen, engine, resp)) = self.worker.as_ref().and_then(|w| w.take_latest_result())
        else {
            return;
        };
        if gen != self.generation {
            return;
        }
        self.active_engine = engine;
        self.searching = false;
        self.items = resp.items;
        self.elapsed_ms = resp.elapsed_ms;
        self.error_msg = resp.error;
        self.selected_idx = 0;
        self.scroll_offset = 0;
        self.position_and_resize(false);
        self.request_paint();
    }

    fn handle_quick_index_status(&mut self) {
        self.sync_quick_status_fields();
        if self.visible {
            self.request_paint();
        }
    }

    fn request_paint(&self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = InvalidateRect(self.hwnd, None, false);
            }
        }
    }

    fn ensure_rt(&mut self) -> Result<(), String> {
        if self.rt.is_some() && self.brush.is_some() {
            return Ok(());
        }
        let res = self.res.as_ref().ok_or_else(|| "搜索资源未初始化".to_string())?;
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut rc);
            let w = (rc.right - rc.left).max(1) as u32;
            let h = (rc.bottom - rc.top).max(1) as u32;
            let dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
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
                pixelSize: D2D_SIZE_U { width: w, height: h },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            let rt = res
                .d2d_factory
                .CreateHwndRenderTarget(&props, &hwnd_props)
                .map_err(|e| format!("创建软件 D2D 渲染目标失败: {e}"))?;
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = rt
                .CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None)
                .map_err(|e| format!("创建画刷失败: {e}"))?;
            self.rt = Some(rt);
            self.brush = Some(brush);
            Ok(())
        }
    }

    fn measure_input_text_width(&self, text: &str) -> f32 {
        let Some(res) = self.res.as_ref() else {
            return 0.0;
        };
        self.measure_text_width(text, &res.fmt_input, RIGHT_EDGE - CONTENT_LEFT)
    }

    fn measure_text_width(&self, text: &str, fmt: &IDWriteTextFormat, max_w: f32) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let Some(res) = self.res.as_ref() else {
            return 0.0;
        };
        unsafe {
            let w_str = HSTRING::from(text);
            let Ok(layout) = res.dwrite_factory.CreateTextLayout(
                w_str.as_wide(),
                fmt,
                max_w.max(1.0),
                INPUT_BAR_H,
            ) else {
                return 0.0;
            };
            let mut metrics = Default::default();
            if layout.GetMetrics(&mut metrics).is_ok() {
                metrics.widthIncludingTrailingWhitespace
            } else {
                0.0
            }
        }
    }

    fn position_ime_window(&self) {
        if self.hwnd.0.is_null() {
            return;
        }
        let text_w = self.measure_input_text_width(&self.query);
        let x_phys =
            ((CONTENT_LEFT + text_w).min(RIGHT_EDGE - CLEAR_BTN_SIZE - 12.0) * self.scale) as i32;
        let y_phys = ((INPUT_BAR_H * 0.72) * self.scale) as i32;
        unsafe {
            let himc = ImmGetContext(self.hwnd);
            if !himc.0.is_null() {
                let comp = COMPOSITIONFORM {
                    dwStyle: CFS_POINT,
                    ptCurrentPos: windows::Win32::Foundation::POINT {
                        x: x_phys,
                        y: y_phys,
                    },
                    rcArea: RECT::default(),
                };
                let _ = ImmSetCompositionWindow(himc, &comp);
                let cand = CANDIDATEFORM {
                    dwIndex: 0,
                    dwStyle: CFS_CANDIDATEPOS,
                    ptCurrentPos: windows::Win32::Foundation::POINT {
                        x: x_phys,
                        y: y_phys + (6.0 * self.scale) as i32,
                    },
                    rcArea: RECT::default(),
                };
                let _ = ImmSetCandidateWindow(himc, &cand);
                let _ = ImmReleaseContext(self.hwnd, himc);
            }
        }
    }

    fn paint(&mut self) {
        if self.ensure_rt().is_err() {
            return;
        }
        let is_dark = {
            let cfg = self.ctx.config.lock();
            resolve_is_dark(&cfg.appearance.theme)
        };
        let pal = SearchPalette::for_dark(is_dark);

        let rt = self.rt.as_ref().unwrap().clone();
        let brush = self.brush.as_ref().unwrap().clone();
        let round_stroke = self.res.as_ref().and_then(|r| r.round_stroke.clone());
        let w = OVERLAY_WIDTH_LOGICAL;
        let h = self.logical_h;

        unsafe {
            rt.BeginDraw();
            rt.SetTransform(&Matrix3x2::identity());
            rt.Clear(Some(&pal.bg));

            // 1. 顶部搜索输入栏（与列表共享统一主底色，消除拼贴硬切感）
            let bar_cy = INPUT_BAR_H * 0.5;
            draw_search_icon(
                &rt,
                &brush,
                ICON_CENTER_X,
                bar_cy,
                pal.muted,
                round_stroke.as_ref(),
            );

            // 输入文本 / 占位符 / 选区 / 光标（左沿严格对齐 CONTENT_LEFT，右沿收齐 RIGHT_EDGE）
            let has_text = !self.query.is_empty() || !self.ime_comp.is_empty();
            let input_right = if has_text {
                RIGHT_EDGE - CLEAR_BTN_SIZE - 10.0
            } else {
                RIGHT_EDGE
            };
            let input_rect = D2D_RECT_F {
                left: CONTENT_LEFT,
                top: 0.0,
                right: input_right,
                bottom: INPUT_BAR_H,
            };

            if !has_text {
                self.draw_text(
                    &rt,
                    &brush,
                    "搜索文件（文件名 / 目录 / 拼音）",
                    &self.res.as_ref().unwrap().fmt_input,
                    input_rect,
                    pal.muted,
                );
                self.clear_btn_rect = None;
            } else {
                let full_text = self.effective_query_text();
                let full_w = self.measure_input_text_width(&full_text);
                if self.select_all {
                    let sel_r = D2D_RECT_F {
                        left: CONTENT_LEFT - 2.0,
                        top: bar_cy - 12.0,
                        right: (CONTENT_LEFT + full_w + 4.0).min(input_right),
                        bottom: bar_cy + 12.0,
                    };
                    brush.SetColor(&pal.accent_soft);
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: sel_r,
                            radiusX: 4.0,
                            radiusY: 4.0,
                        },
                        &brush,
                    );
                }
                self.draw_text(
                    &rt,
                    &brush,
                    &full_text,
                    &self.res.as_ref().unwrap().fmt_input,
                    input_rect,
                    pal.text,
                );
                // IME 组合串下划线
                if !self.ime_comp.is_empty() {
                    let base_w = self.measure_input_text_width(&self.query);
                    let x1 = (CONTENT_LEFT + base_w).min(input_right);
                    let x2 = (CONTENT_LEFT + full_w).min(input_right);
                    if x2 > x1 + 1.0 {
                        brush.SetColor(&pal.accent);
                        rt.DrawLine(
                            D2D_POINT_2F { x: x1, y: bar_cy + 11.5 },
                            D2D_POINT_2F { x: x2, y: bar_cy + 11.5 },
                            &brush,
                            1.5,
                            round_stroke.as_ref(),
                        );
                    }
                }
                // 右上角矢量清空按钮 ×（严格居中对齐 RIGHT_EDGE）
                let clear_r = clear_button_rect();
                let clear_hovered = pt_in_rect(self.hover_pos, clear_r);
                if clear_hovered {
                    brush.SetColor(&pal.btn_hover);
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: clear_r,
                            radiusX: CLEAR_BTN_SIZE * 0.5,
                            radiusY: CLEAR_BTN_SIZE * 0.5,
                        },
                        &brush,
                    );
                }
                draw_clear_icon(
                    &rt,
                    &brush,
                    (clear_r.left + clear_r.right) * 0.5,
                    (clear_r.top + clear_r.bottom) * 0.5,
                    if clear_hovered { pal.text } else { pal.muted },
                    round_stroke.as_ref(),
                );
                self.clear_btn_rect = Some(clear_r);
            }

            // 对称垂直居中的闪烁输入光标
            if self.caret_visible && !self.select_all {
                let caret_w = self.measure_input_text_width(&self.effective_query_text());
                let cx = (CONTENT_LEFT + caret_w + 1.5).min(input_right - 1.0);
                brush.SetColor(&pal.accent);
                rt.DrawLine(
                    D2D_POINT_2F { x: cx, y: bar_cy - 10.5 },
                    D2D_POINT_2F { x: cx, y: bar_cy + 10.5 },
                    &brush,
                    1.5,
                    round_stroke.as_ref(),
                );
            }

            // 输入栏底部分割线（半像素锐利 1px）
            brush.SetColor(&pal.divider);
            rt.DrawLine(
                D2D_POINT_2F { x: 0.0, y: INPUT_BAR_H - 0.5 },
                D2D_POINT_2F { x: w, y: INPUT_BAR_H - 0.5 },
                &brush,
                1.0,
                None,
            );

            // 2. 结果列表区
            let list_top = INPUT_BAR_H;
            let list_bottom = h - FOOTER_H;
            self.list_top_y = list_top + LIST_PAD_Y;

            if self.items.is_empty() {
                let no_builtin_roots = self.active_engine == EffectiveSearchEngine::Builtin && {
                    let cfg = self.ctx.config.lock();
                    !cfg.quick_search.include_default_roots && cfg.quick_search.extra_roots.is_empty()
                };
                let msg = if let Some(ref err) = self.error_msg {
                    err.as_str()
                } else if no_builtin_roots {
                    "未配置检索目录，请在设置页开启默认目录或添加目录"
                } else if self.query.trim().is_empty() && self.ime_comp.is_empty() {
                    if self.active_engine == EffectiveSearchEngine::Builtin {
                        if self.quick_scanning {
                            "正在建立本地极速索引…"
                        } else {
                            "输入关键词开始检索 · 支持文件名与父目录"
                        }
                    } else {
                        "输入关键词开始检索 · 支持文件名、父目录与拼音首字母"
                    }
                } else if self.active_engine == EffectiveSearchEngine::Builtin
                    && self.quick_scanning
                    && self.quick_indexed_count == 0
                {
                    "正在建立极速索引，完成后自动显示结果…"
                } else if self.searching {
                    "正在检索..."
                } else {
                    "未找到匹配文件"
                };
                let color = if self.error_msg.is_some() {
                    pal.danger
                } else {
                    pal.muted
                };
                self.draw_text(
                    &rt,
                    &brush,
                    msg,
                    &self.res.as_ref().unwrap().fmt_empty,
                    D2D_RECT_F {
                        left: PAD_X,
                        top: list_top,
                        right: RIGHT_EDGE,
                        bottom: list_bottom,
                    },
                    color,
                );
            } else {
                let has_scroll = self.items.len() > MAX_VISIBLE_ROWS;
                let size_right = if has_scroll { RIGHT_EDGE - 6.0 } else { RIGHT_EDGE };
                let text_right = size_right - 76.0;
                let vis_count = self.items.len().min(MAX_VISIBLE_ROWS);

                for vis_i in 0..vis_count {
                    let idx = self.scroll_offset + vis_i;
                    let Some(item) = self.items.get(idx) else {
                        break;
                    };
                    let row_top = list_top + LIST_PAD_Y + vis_i as f32 * ROW_H;
                    let row_cy = row_top + ROW_H * 0.5;
                    let row_r = D2D_RECT_F {
                        left: 8.0,
                        top: row_top + 2.0,
                        right: w - if has_scroll { 16.0 } else { 8.0 },
                        bottom: row_top + ROW_H - 2.0,
                    };
                    let is_sel = idx == self.selected_idx;
                    if is_sel {
                        let rr = D2D1_ROUNDED_RECT {
                            rect: row_r,
                            radiusX: 8.0,
                            radiusY: 8.0,
                        };
                        brush.SetColor(&pal.row_selected);
                        rt.FillRoundedRectangle(&rr, &brush);
                        brush.SetColor(&pal.row_selected_border);
                        rt.DrawRoundedRectangle(&rr, &brush, 1.0, None);
                    }

                    // 左侧 32x32 语义色圆角文件类型徽标（中心与顶栏放大镜严格共线于 ICON_CENTER_X）
                    let badge = file_badge_label(&item.ext, &item.category);
                    let (b_bg, b_border, b_text) =
                        pal.badge_colors(&item.ext, &item.category, is_sel);
                    let badge_r = D2D_RECT_F {
                        left: PAD_X,
                        top: row_cy - ICON_SIZE * 0.5,
                        right: PAD_X + ICON_SIZE,
                        bottom: row_cy + ICON_SIZE * 0.5,
                    };
                    let badge_rr = D2D1_ROUNDED_RECT {
                        rect: badge_r,
                        radiusX: 7.0,
                        radiusY: 7.0,
                    };
                    brush.SetColor(&b_bg);
                    rt.FillRoundedRectangle(&badge_rr, &brush);
                    brush.SetColor(&b_border);
                    rt.DrawRoundedRectangle(&badge_rr, &brush, 1.0, None);
                    self.draw_text(
                        &rt,
                        &brush,
                        &badge,
                        &self.res.as_ref().unwrap().fmt_badge,
                        badge_r,
                        b_text,
                    );

                    // 文件名与精简父目录双行块（左沿严格对齐 CONTENT_LEFT）
                    self.draw_text(
                        &rt,
                        &brush,
                        &item.name,
                        &self.res.as_ref().unwrap().fmt_name,
                        D2D_RECT_F {
                            left: CONTENT_LEFT,
                            top: row_cy - 19.0,
                            right: text_right,
                            bottom: row_cy + 2.0,
                        },
                        pal.text,
                    );
                    let parent_disp = compact_parent_path(&item.path, 66);
                    self.draw_text(
                        &rt,
                        &brush,
                        &parent_disp,
                        &self.res.as_ref().unwrap().fmt_path,
                        D2D_RECT_F {
                            left: CONTENT_LEFT,
                            top: row_cy + 2.0,
                            right: text_right,
                            bottom: row_cy + 19.0,
                        },
                        pal.muted,
                    );

                    // 右侧文件大小（右沿严格对齐 size_right / RIGHT_EDGE）
                    let size_text = format_file_size(item.size);
                    self.draw_text(
                        &rt,
                        &brush,
                        &size_text,
                        &self.res.as_ref().unwrap().fmt_meta,
                        D2D_RECT_F {
                            left: text_right + 8.0,
                            top: row_cy - 10.0,
                            right: size_right,
                            bottom: row_cy + 10.0,
                        },
                        if is_sel { pal.text_secondary } else { pal.muted },
                    );
                }

                // 超出可见行数时绘制右侧细滚动条
                if has_scroll {
                    let track_top = list_top + LIST_PAD_Y + 4.0;
                    let track_h = (list_bottom - list_top - LIST_PAD_Y * 2.0 - 8.0).max(20.0);
                    let ratio = MAX_VISIBLE_ROWS as f32 / self.items.len() as f32;
                    let thumb_h = (track_h * ratio).max(24.0);
                    let max_off = (self.items.len() - MAX_VISIBLE_ROWS) as f32;
                    let pos_ratio = self.scroll_offset as f32 / max_off.max(1.0);
                    let thumb_top = track_top + (track_h - thumb_h) * pos_ratio;
                    brush.SetColor(&pal.scrollbar);
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: w - 9.0,
                                top: thumb_top,
                                right: w - 5.0,
                                bottom: thumb_top + thumb_h,
                            },
                            radiusX: 2.0,
                            radiusY: 2.0,
                        },
                        &brush,
                    );
                }
            }

            // 3. 底部状态栏（轻沉底色 + 微型键帽提示 + 右侧克制按钮）
            let footer_top = h - FOOTER_H;
            let footer_cy = footer_top + FOOTER_H * 0.5;
            brush.SetColor(&pal.footer_bg);
            rt.FillRectangle(
                &D2D_RECT_F {
                    left: 0.0,
                    top: footer_top,
                    right: w,
                    bottom: h,
                },
                &brush,
            );
            brush.SetColor(&pal.divider);
            rt.DrawLine(
                D2D_POINT_2F { x: 0.0, y: footer_top + 0.5 },
                D2D_POINT_2F { x: w, y: footer_top + 0.5 },
                &brush,
                1.0,
                None,
            );

            let btn_r = footer_button_rect(h);
            self.open_fb_btn_rect = btn_r;
            let max_hint_x = btn_r.left - 12.0;
            let mut cursor_x = PAD_X;

            if let Some(stats) = footer_stats_text(
                self.active_engine,
                self.items.len(),
                self.elapsed_ms,
                self.quick_scanning,
                self.quick_status_error.as_deref(),
            ) {
                let is_err_stats = self.active_engine == EffectiveSearchEngine::Builtin
                    && self.items.is_empty()
                    && self.quick_status_error.is_some();
                let avail_w = (max_hint_x - cursor_x).max(0.0);
                let fmt_footer = self.res.as_ref().unwrap().fmt_footer.clone();
                let stats_w = self.measure_text_width(&stats, &fmt_footer, avail_w);
                if cursor_x + stats_w <= max_hint_x || (is_err_stats && avail_w >= 80.0) {
                    let draw_w = if is_err_stats {
                        (stats_w + 4.0).min(avail_w)
                    } else {
                        stats_w + 4.0
                    };
                    self.draw_text(
                        &rt,
                        &brush,
                        &stats,
                        &fmt_footer,
                        D2D_RECT_F {
                            left: cursor_x,
                            top: footer_top,
                            right: cursor_x + draw_w,
                            bottom: h,
                        },
                        if is_err_stats {
                            pal.danger
                        } else {
                            pal.muted
                        },
                    );
                    cursor_x += draw_w + 10.0;
                }
            }

            for (key, label) in [
                ("Enter", "打开"),
                ("Ctrl+Enter", "目录"),
                ("Esc", "关闭"),
            ] {
                if let Some(next_x) = self.draw_keycap_hint(
                    &rt,
                    &brush,
                    &pal,
                    cursor_x,
                    footer_cy,
                    max_hint_x,
                    key,
                    label,
                ) {
                    cursor_x = next_x;
                } else {
                    break;
                }
            }

            let btn_hovered = pt_in_rect(self.hover_pos, btn_r);
            let btn_rr = D2D1_ROUNDED_RECT {
                rect: btn_r,
                radiusX: 6.0,
                radiusY: 6.0,
            };
            brush.SetColor(&if btn_hovered { pal.accent } else { pal.btn_bg });
            rt.FillRoundedRectangle(&btn_rr, &brush);
            if !btn_hovered {
                brush.SetColor(&pal.btn_border);
                rt.DrawRoundedRectangle(&btn_rr, &brush, 1.0, None);
            }
            let btn_label = footer_button_label(self.active_engine, self.quick_scanning);
            self.draw_text(
                &rt,
                &brush,
                btn_label,
                &self.res.as_ref().unwrap().fmt_btn,
                btn_r,
                if btn_hovered { pal.on_accent } else { pal.text },
            );

            // 窗口外边框交由 Win11 DWMWA_BORDER_COLOR 原生圆角绘制，不再画直角 DrawRectangle。

            if rt.EndDraw(None, None).is_err() {
                self.brush = None;
                self.rt = None;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_keycap_hint(
        &self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &SearchPalette,
        x: f32,
        cy: f32,
        max_x: f32,
        key: &str,
        label: &str,
    ) -> Option<f32> {
        let res = self.res.as_ref()?;
        let key_text_w = self.measure_text_width(key, &res.fmt_keycap, 120.0);
        let label_w = self.measure_text_width(label, &res.fmt_footer, 80.0);
        let cap_w = (key_text_w + 10.0).max(20.0);
        let total_w = cap_w + 5.0 + label_w;
        if x + total_w > max_x {
            return None;
        }
        let cap_r = D2D_RECT_F {
            left: x,
            top: cy - 9.0,
            right: x + cap_w,
            bottom: cy + 9.0,
        };
        let cap_rr = D2D1_ROUNDED_RECT {
            rect: cap_r,
            radiusX: 4.0,
            radiusY: 4.0,
        };
        brush.SetColor(&pal.keycap_bg);
        rt.FillRoundedRectangle(&cap_rr, brush);
        brush.SetColor(&pal.keycap_border);
        rt.DrawRoundedRectangle(&cap_rr, brush, 1.0, None);
        self.draw_text(rt, brush, key, &res.fmt_keycap, cap_r, pal.text_secondary);

        self.draw_text(
            rt,
            brush,
            label,
            &res.fmt_footer,
            D2D_RECT_F {
                left: cap_r.right + 5.0,
                top: cy - 11.0,
                right: cap_r.right + 5.0 + label_w + 4.0,
                bottom: cy + 11.0,
            },
            pal.muted,
        );
        Some(cap_r.right + 5.0 + label_w + 12.0)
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
        let wide = HSTRING::from(text);
        rt.DrawText(
            wide.as_wide(),
            fmt,
            &rect,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }

    fn hit_test_row(&self, mx: f32, my: f32) -> Option<usize> {
        if self.items.is_empty() || mx < 8.0 || mx > OVERLAY_WIDTH_LOGICAL - 8.0 {
            return None;
        }
        let list_bottom = self.logical_h - FOOTER_H;
        if my < self.list_top_y || my >= list_bottom {
            return None;
        }
        let vis_idx = ((my - self.list_top_y) / ROW_H).floor() as usize;
        if vis_idx >= MAX_VISIBLE_ROWS {
            return None;
        }
        let idx = self.scroll_offset + vis_idx;
        if idx < self.items.len() {
            Some(idx)
        } else {
            None
        }
    }

    fn ensure_selection_visible(&mut self) {
        if self.items.is_empty() {
            self.selected_idx = 0;
            self.scroll_offset = 0;
            return;
        }
        self.selected_idx = self.selected_idx.min(self.items.len() - 1);
        if self.selected_idx < self.scroll_offset {
            self.scroll_offset = self.selected_idx;
        } else if self.selected_idx >= self.scroll_offset + MAX_VISIBLE_ROWS {
            self.scroll_offset = self.selected_idx + 1 - MAX_VISIBLE_ROWS;
        }
    }

    fn activate_item(&mut self, idx: usize, reveal_dir: bool) {
        let Some(path) = self.items.get(idx).map(|i| i.path.clone()) else {
            return;
        };
        self.hide();
        let res = if reveal_dir {
            reveal_in_explorer(&path)
        } else {
            open_file_path(&path)
        };
        if let Err(e) = res {
            eprintln!("[OneRing] {e}");
        }
    }

    fn handle_footer_button_click(&mut self) {
        match self.active_engine {
            EffectiveSearchEngine::FileButler => self.handle_open_in_filebutler(),
            EffectiveSearchEngine::Builtin => self.handle_refresh_quick_index(),
        }
    }

    fn handle_refresh_quick_index(&mut self) {
        if self.quick_scanning {
            return;
        }
        let qcfg = self.ctx.config.lock().quick_search.clone();
        let (roots, roots_hash) = quick_config_roots_and_hash(&qcfg);
        self.quick_scanning = true;
        self.quick_status_error = None;
        update_shared_quick_status(
            roots_hash,
            QuickSearchStatusSummary {
                indexed_count: self.quick_indexed_count,
                root_count: roots.len(),
                scanning: true,
                snapshot_path: resolve_quick_index_path(qcfg.index_dir.as_deref()),
                error: None,
                loaded_from_snapshot: self.quick_indexed_count > 0,
            },
            0,
        );
        if let Some(w) = self.worker.as_ref() {
            w.request_rebuild_quick_index(qcfg);
        } else {
            spawn_or_queue_standalone_scan(qcfg, true);
        }
        self.request_paint();
    }

    fn handle_open_in_filebutler(&mut self) {
        let (exe_cfg, data_cfg) = {
            let cfg = self.ctx.config.lock();
            (cfg.filebutler.exe_path.clone(), cfg.filebutler.data_dir.clone())
        };
        match launch_filebutler(exe_cfg.as_deref(), data_cfg.as_deref()) {
            Ok(()) => self.hide(),
            Err(e) => {
                self.items.clear();
                self.error_msg = Some(e);
                self.position_and_resize(false);
                self.request_paint();
            }
        }
    }

    fn handle_keydown(&mut self, vk: u32) {
        let ctrl_down = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };

        if vk == VK_ESCAPE.0 as u32 {
            self.hide();
            return;
        }
        if vk == VK_UP.0 as u32 {
            if !self.items.is_empty() {
                if self.selected_idx == 0 {
                    self.selected_idx = self.items.len() - 1;
                } else {
                    self.selected_idx -= 1;
                }
                self.ensure_selection_visible();
                self.request_paint();
            }
            return;
        }
        if vk == VK_DOWN.0 as u32 {
            if !self.items.is_empty() {
                self.selected_idx = (self.selected_idx + 1) % self.items.len();
                self.ensure_selection_visible();
                self.request_paint();
            }
            return;
        }
        if vk == VK_RETURN.0 as u32 {
            if !self.items.is_empty() {
                self.activate_item(self.selected_idx, ctrl_down);
            }
            return;
        }
        if vk == VK_BACK.0 as u32 {
            if !self.ime_comp.is_empty() {
                return;
            }
            if ctrl_down || self.select_all {
                self.query.clear();
                self.select_all = false;
            } else {
                self.query.pop();
            }
            self.trigger_async_search();
            return;
        }
        if ctrl_down && vk == 0x41 {
            // Ctrl+A
            if !self.query.is_empty() {
                self.select_all = true;
                self.request_paint();
            }
            return;
        }
        if ctrl_down && vk == 0x56 {
            // Ctrl+V 粘贴剪贴板文本
            if let Some(pasted) = read_clipboard_text(self.hwnd) {
                let clean: String = pasted
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(128)
                    .collect();
                if !clean.is_empty() {
                    if self.select_all {
                        self.query.clear();
                        self.select_all = false;
                    }
                    self.query.push_str(&clean);
                    self.trigger_async_search();
                }
            }
        }
    }

    fn handle_char(&mut self, code: u32) {
        // 控制字符（含 Backspace 0x08 / Return 0x0D / Esc 0x1B / Ctrl 组合键）由 WM_KEYDOWN 统一处理
        if code < 0x20 || code == 0x7F {
            return;
        }
        let Some(ch) = char::from_u32(code) else {
            return;
        };
        if self.select_all {
            self.query.clear();
            self.select_all = false;
        }
        if self.query.chars().count() < 128 {
            self.query.push(ch);
            self.trigger_async_search();
        }
    }

    fn handle_ime_composition(&mut self, lparam: isize) {
        let lp = lparam as u32;
        if lp == 0 {
            if !self.ime_comp.is_empty() {
                self.ime_comp.clear();
                self.request_paint();
            }
            return;
        }
        unsafe {
            let himc = ImmGetContext(self.hwnd);
            if himc.0.is_null() {
                return;
            }
            let has_result = (lp & GCS_RESULTSTR.0) != 0;
            let has_comp = (lp & GCS_COMPSTR.0) != 0;
            let mut need_search = false;
            let mut need_paint = false;

            if has_result {
                let bytes = ImmGetCompositionStringW(himc, GCS_RESULTSTR, None, 0);
                if bytes > 0 {
                    let mut buf = vec![0u16; (bytes as usize) / 2];
                    let _ = ImmGetCompositionStringW(
                        himc,
                        GCS_RESULTSTR,
                        Some(buf.as_mut_ptr() as *mut c_void),
                        bytes as u32,
                    );
                    let committed = String::from_utf16_lossy(&buf);
                    let clean: String = committed.chars().filter(|c| !c.is_control()).collect();
                    if !has_comp {
                        self.ime_comp.clear();
                    }
                    if !clean.is_empty() {
                        if self.select_all {
                            self.query.clear();
                            self.select_all = false;
                        }
                        let remain = 128usize.saturating_sub(self.query.chars().count());
                        if remain > 0 {
                            self.query.extend(clean.chars().take(remain));
                            need_search = true;
                        }
                    }
                    need_paint = true;
                }
            }
            if has_comp {
                let bytes = ImmGetCompositionStringW(himc, GCS_COMPSTR, None, 0);
                if bytes > 0 {
                    let mut buf = vec![0u16; (bytes as usize) / 2];
                    let _ = ImmGetCompositionStringW(
                        himc,
                        GCS_COMPSTR,
                        Some(buf.as_mut_ptr() as *mut c_void),
                        bytes as u32,
                    );
                    self.ime_comp = String::from_utf16_lossy(&buf);
                } else {
                    self.ime_comp.clear();
                }
                self.position_ime_window();
                need_paint = true;
            }
            let _ = ImmReleaseContext(self.hwnd, himc);

            if need_search {
                self.trigger_async_search();
            } else if need_paint {
                self.request_paint();
            }
        }
    }

    fn handle_ime_end_composition(&mut self) {
        if !self.ime_comp.is_empty() {
            self.ime_comp.clear();
            self.request_paint();
        }
    }

    fn handle_mouse_move(&mut self, mx: f32, my: f32) {
        let moved = (mx - self.last_mouse_pos.0).abs() > 0.5 || (my - self.last_mouse_pos.1).abs() > 0.5;
        self.hover_pos = (mx, my);
        if moved {
            self.last_mouse_pos = (mx, my);
            if let Some(idx) = self.hit_test_row(mx, my) {
                self.selected_idx = idx;
            }
        }
        self.request_paint();
    }

    fn handle_left_click(&mut self, mx: f32, my: f32) {
        if let Some(clear_r) = self.clear_btn_rect {
            if pt_in_rect((mx, my), clear_r) {
                self.query.clear();
                self.ime_comp.clear();
                self.select_all = false;
                self.trigger_async_search();
                return;
            }
        }
        if pt_in_rect((mx, my), self.open_fb_btn_rect) {
            self.handle_footer_button_click();
            return;
        }
        if let Some(idx) = self.hit_test_row(mx, my) {
            self.activate_item(idx, false);
        }
    }

    fn handle_right_click(&mut self, mx: f32, my: f32) {
        if let Some(idx) = self.hit_test_row(mx, my) {
            self.activate_item(idx, true);
        }
    }

    fn handle_wheel(&mut self, delta: i32) {
        if self.items.len() <= MAX_VISIBLE_ROWS {
            return;
        }
        let max_off = self.items.len() - MAX_VISIBLE_ROWS;
        if delta > 0 {
            self.scroll_offset = self.scroll_offset.saturating_sub(1);
        } else if delta < 0 {
            self.scroll_offset = (self.scroll_offset + 1).min(max_off);
        }
        self.request_paint();
    }
}

fn clear_button_rect() -> D2D_RECT_F {
    let bar_cy = INPUT_BAR_H * 0.5;
    D2D_RECT_F {
        left: RIGHT_EDGE - CLEAR_BTN_SIZE,
        top: bar_cy - CLEAR_BTN_SIZE * 0.5,
        right: RIGHT_EDGE,
        bottom: bar_cy + CLEAR_BTN_SIZE * 0.5,
    }
}

fn footer_button_rect(total_h: f32) -> D2D_RECT_F {
    let footer_top = total_h - FOOTER_H;
    let footer_cy = footer_top + FOOTER_H * 0.5;
    D2D_RECT_F {
        left: RIGHT_EDGE - FOOTER_BTN_W,
        top: footer_cy - FOOTER_BTN_H * 0.5,
        right: RIGHT_EDGE,
        bottom: footer_cy + FOOTER_BTN_H * 0.5,
    }
}

fn pt_in_rect(pt: (f32, f32), r: D2D_RECT_F) -> bool {
    pt.0 >= r.left && pt.0 <= r.right && pt.1 >= r.top && pt.1 <= r.bottom
}

fn footer_stats_text(
    engine: EffectiveSearchEngine,
    item_count: usize,
    elapsed_ms: f64,
    quick_scanning: bool,
    quick_error: Option<&str>,
) -> Option<String> {
    match engine {
        EffectiveSearchEngine::Builtin => {
            if item_count > 0 {
                Some(format!("极速 · {item_count} 项 · {elapsed_ms:.0} ms"))
            } else if quick_scanning {
                Some("极速 · 索引中…".to_string())
            } else if let Some(err) = quick_error {
                if !err.is_empty() {
                    Some(format!("极速 · {err}"))
                } else {
                    None
                }
            } else {
                None
            }
        }
        EffectiveSearchEngine::FileButler => {
            if item_count > 0 {
                Some(format!("FileButler · {item_count} 项 · {elapsed_ms:.0} ms"))
            } else {
                None
            }
        }
    }
}

fn footer_button_label(engine: EffectiveSearchEngine, quick_scanning: bool) -> &'static str {
    match engine {
        EffectiveSearchEngine::FileButler => "在 FileButler 中打开",
        EffectiveSearchEngine::Builtin => {
            if quick_scanning {
                "正在刷新…"
            } else {
                "刷新索引"
            }
        }
    }
}

fn file_badge_label(ext: &str, category: &str) -> String {
    let clean_ext = ext.trim().trim_start_matches('.');
    if !clean_ext.is_empty() && clean_ext.len() <= 4 && clean_ext.is_ascii() {
        return clean_ext.to_ascii_uppercase();
    }
    match category.to_ascii_lowercase().as_str() {
        "document" | "doc" => "DOC".to_string(),
        "image" | "photo" => "IMG".to_string(),
        "video" => "VID".to_string(),
        "audio" | "music" => "AUD".to_string(),
        "archive" => "ZIP".to_string(),
        "code" => "CODE".to_string(),
        "executable" | "app" => "APP".to_string(),
        _ => "FILE".to_string(),
    }
}

unsafe fn draw_search_icon(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    color: D2D1_COLOR_F,
    round_stroke: Option<&ID2D1StrokeStyle>,
) {
    brush.SetColor(&color);
    // 精确计算几何外框中心落在 (cx, cy)：镜圈与手柄整体包围盒对称。
    let r = 5.6;
    let lens_cx = cx - 1.5;
    let lens_cy = cy - 1.5;
    rt.DrawEllipse(
        &D2D1_ELLIPSE {
            point: D2D_POINT_2F {
                x: lens_cx,
                y: lens_cy,
            },
            radiusX: r,
            radiusY: r,
        },
        brush,
        1.65,
        round_stroke,
    );
    let d = r * std::f32::consts::FRAC_1_SQRT_2;
    rt.DrawLine(
        D2D_POINT_2F {
            x: lens_cx + d,
            y: lens_cy + d,
        },
        D2D_POINT_2F {
            x: cx + 6.3,
            y: cy + 6.3,
        },
        brush,
        1.75,
        round_stroke,
    );
}

unsafe fn draw_clear_icon(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    color: D2D1_COLOR_F,
    round_stroke: Option<&ID2D1StrokeStyle>,
) {
    brush.SetColor(&color);
    let d = 3.8;
    rt.DrawLine(
        D2D_POINT_2F { x: cx - d, y: cy - d },
        D2D_POINT_2F { x: cx + d, y: cy + d },
        brush,
        1.5,
        round_stroke,
    );
    rt.DrawLine(
        D2D_POINT_2F { x: cx + d, y: cy - d },
        D2D_POINT_2F { x: cx - d, y: cy + d },
        brush,
        1.5,
        round_stroke,
    );
}

fn read_clipboard_text(hwnd: HWND) -> Option<String> {
    unsafe {
        if OpenClipboard(hwnd).is_err() {
            return None;
        }
        let result = (|| -> Option<String> {
            let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
            let hglobal = HGLOBAL(handle.0);
            let ptr = GlobalLock(hglobal) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while len < 4096 && *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let s = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(hglobal);
            Some(s)
        })();
        let _ = CloseClipboard();
        result
    }
}

unsafe extern "system" fn search_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_SETCURSOR => {
            if ((lparam.0 & 0xFFFF) as u16 as u32) == HTCLIENT {
                let cur_id = SEARCH_HOST.with(|cell| {
                    cell.try_borrow()
                        .ok()
                        .and_then(|g| {
                            g.as_ref().map(|h| {
                                if h.hover_pos.1 >= 0.0 && h.hover_pos.1 < INPUT_BAR_H {
                                    if h.clear_btn_rect
                                        .is_some_and(|r| pt_in_rect(h.hover_pos, r))
                                    {
                                        IDC_HAND
                                    } else {
                                        IDC_IBEAM
                                    }
                                } else if pt_in_rect(h.hover_pos, h.open_fb_btn_rect)
                                    || h.hit_test_row(h.hover_pos.0, h.hover_pos.1).is_some()
                                {
                                    IDC_HAND
                                } else {
                                    IDC_ARROW
                                }
                            })
                        })
                        .unwrap_or(IDC_ARROW)
                });
                if let Ok(cur) = LoadCursorW(None, cur_id) {
                    SetCursor(cur);
                }
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            SEARCH_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.paint();
                    }
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_CARET_ID {
                SEARCH_HOST.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(host) = guard.as_mut() {
                            if host.visible {
                                host.caret_visible = !host.caret_visible;
                                host.request_paint();
                            }
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_SEARCH_RESULTS => {
            SEARCH_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.handle_search_results();
                    }
                }
            });
            LRESULT(0)
        }
        WM_QUICK_INDEX_STATUS => {
            SEARCH_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.handle_quick_index_status();
                    }
                }
            });
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                SEARCH_HOST.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(host) = guard.as_mut() {
                            if host.visible && host.shown_at.elapsed() > Duration::from_millis(120)
                            {
                                host.hide();
                            }
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            SEARCH_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.handle_keydown(wparam.0 as u32);
                    }
                }
            });
            LRESULT(0)
        }
        WM_CHAR => {
            SEARCH_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.handle_char(wparam.0 as u32);
                    }
                }
            });
            LRESULT(0)
        }
        WM_IME_STARTCOMPOSITION => {
            SEARCH_HOST.with(|cell| {
                if let Ok(guard) = cell.try_borrow() {
                    if let Some(host) = guard.as_ref() {
                        host.position_ime_window();
                    }
                }
            });
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_IME_COMPOSITION => {
            SEARCH_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.handle_ime_composition(lparam.0);
                    }
                }
            });
            LRESULT(0)
        }
        WM_IME_ENDCOMPOSITION => {
            SEARCH_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.handle_ime_end_composition();
                    }
                }
            });
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let x_phys = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_phys = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            SEARCH_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        if !host.tracking_mouse_leave {
                            let mut tme = TRACKMOUSEEVENT {
                                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                                dwFlags: TME_LEAVE,
                                hwndTrack: hwnd,
                                dwHoverTime: 0,
                            };
                            if TrackMouseEvent(&mut tme).is_ok() {
                                host.tracking_mouse_leave = true;
                            }
                        }
                        let s = host.scale.max(0.5);
                        host.handle_mouse_move(x_phys / s, y_phys / s);
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE_MSG => {
            SEARCH_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.tracking_mouse_leave = false;
                        host.hover_pos = (-1.0, -1.0);
                        host.request_paint();
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x_phys = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_phys = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            SEARCH_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        let s = host.scale.max(0.5);
                        host.handle_left_click(x_phys / s, y_phys / s);
                    }
                }
            });
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let x_phys = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_phys = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            SEARCH_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        let s = host.scale.max(0.5);
                        host.handle_right_click(x_phys / s, y_phys / s);
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as i32;
            SEARCH_HOST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(host) = guard.as_mut() {
                        host.handle_wheel(delta);
                    }
                }
            });
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, TIMER_CARET_ID);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SearchEngineMode;
    use tempfile::tempdir;

    #[test]
    fn file_badge_label_handles_ext_and_category_fallbacks() {
        assert_eq!(file_badge_label(".pdf", "document"), "PDF");
        assert_eq!(file_badge_label("docx", "document"), "DOCX");
        assert_eq!(file_badge_label(".longextension", "image"), "IMG");
        assert_eq!(file_badge_label("", "archive"), "ZIP");
        assert_eq!(file_badge_label("", ""), "FILE");
    }

    #[test]
    fn layout_grid_alignment_invariants() {
        assert_eq!(ICON_CENTER_X, PAD_X + ICON_SIZE * 0.5);
        assert_eq!(CONTENT_LEFT, PAD_X + ICON_SIZE + 12.0);
        assert_eq!(RIGHT_EDGE, OVERLAY_WIDTH_LOGICAL - PAD_X);

        let clear_r = clear_button_rect();
        assert_eq!(clear_r.right, RIGHT_EDGE);
        assert_eq!((clear_r.top + clear_r.bottom) * 0.5, INPUT_BAR_H * 0.5);

        let total_h = INPUT_BAR_H + LIST_PAD_Y * 2.0 + 3.0 * ROW_H + FOOTER_H;
        let btn_r = footer_button_rect(total_h);
        assert_eq!(btn_r.right, RIGHT_EDGE);
        assert_eq!(
            (btn_r.top + btn_r.bottom) * 0.5,
            total_h - FOOTER_H + FOOTER_H * 0.5
        );
    }

    #[test]
    fn footer_labels_adapt_to_active_engine() {
        assert_eq!(
            footer_stats_text(EffectiveSearchEngine::Builtin, 8, 2.3, false, None).as_deref(),
            Some("极速 · 8 项 · 2 ms")
        );
        assert_eq!(
            footer_stats_text(EffectiveSearchEngine::Builtin, 0, 0.0, true, None).as_deref(),
            Some("极速 · 索引中…")
        );
        assert_eq!(
            footer_stats_text(EffectiveSearchEngine::Builtin, 0, 0.0, false, None),
            None
        );
        assert_eq!(
            footer_stats_text(EffectiveSearchEngine::FileButler, 12, 14.8, false, None).as_deref(),
            Some("FileButler · 12 项 · 15 ms")
        );
        assert_eq!(
            footer_button_label(EffectiveSearchEngine::FileButler, false),
            "在 FileButler 中打开"
        );
        assert_eq!(
            footer_button_label(EffectiveSearchEngine::Builtin, false),
            "刷新索引"
        );
        assert_eq!(
            footer_button_label(EffectiveSearchEngine::Builtin, true),
            "正在刷新…"
        );
    }

    #[test]
    fn quick_status_cache_and_scan_epoch_guard_work() {
        let path_a = PathBuf::from(r"X:\DirA\quick_index.bin");
        let path_b = PathBuf::from(r"X:\DirB\quick_index.bin");
        let ready = QuickSearchStatusSummary {
            indexed_count: 42,
            root_count: 5,
            scanning: false,
            snapshot_path: path_a.clone(),
            error: None,
            loaded_from_snapshot: true,
        };
        assert!(should_accept_cached_quick_status(100, &path_a, &ready, 100, &path_a));
        assert!(should_accept_cached_quick_status(
            100,
            std::path::Path::new(r"x:/dira/quick_index.bin"),
            &ready,
            100,
            &path_a
        ));
        assert!(!should_accept_cached_quick_status(100, &path_a, &ready, 200, &path_a));
        assert!(!should_accept_cached_quick_status(100, &path_a, &ready, 100, &path_b));

        let mut scanning = ready.clone();
        scanning.scanning = true;
        // 同路径扫描中仍可复用显示；切换了索引库存储目录后绝不串用旧路径扫描态
        assert!(should_accept_cached_quick_status(100, &path_a, &scanning, 200, &path_a));
        assert!(!should_accept_cached_quick_status(100, &path_a, &scanning, 100, &path_b));

        assert!(should_replace_completed_scan(None, 1));
        assert!(should_replace_completed_scan(Some(1), 2));
        assert!(should_replace_completed_scan(Some(2), 2));
        assert!(!should_replace_completed_scan(Some(2), 1));

        assert!(paths_equal_icase(
            std::path::Path::new(r"X:\Café\quick_index.bin"),
            std::path::Path::new(r"x:/café/quick_index.bin")
        ));
    }

    #[test]
    fn cancelled_snapshot_save_never_writes_old_dir_and_worker_switches_cleanly() {
        let dir = tempdir().unwrap();
        let root_a = dir.path().join("RootA");
        let root_b = dir.path().join("RootB");
        let snap_dir_a = dir.path().join("SnapA");
        let snap_dir_b = dir.path().join("SnapB");
        std::fs::create_dir_all(&root_a).unwrap();
        std::fs::create_dir_all(&root_b).unwrap();
        std::fs::write(root_a.join("alpha.txt"), b"a").unwrap();
        std::fs::write(root_b.join("beta.txt"), b"b").unwrap();

        let idx_a = QuickIndex::build(&[root_a], 2, 100, None).unwrap();
        let snap_a = snap_dir_a.join("quick_index.bin");
        let snap_b = snap_dir_b.join("quick_index.bin");

        // 1. 已取消标志下 save_snapshot_if_not_cancelled 绝不向旧目录写盘（也不创建旧目录）
        let cancelled = AtomicBool::new(true);
        assert!(save_snapshot_if_not_cancelled(&idx_a, &snap_a, &cancelled).is_none());
        assert!(!snap_a.exists());
        assert!(!snap_dir_a.exists());

        // 2. 并发切换：持锁期间取消旧线程，验证旧路径绝不落盘、新路径正常落盘
        let hold_flag = Arc::new(AtomicBool::new(false));
        let hold_flag_bg = Arc::clone(&hold_flag);
        let idx_clone = idx_a.clone();
        let snap_a_bg = snap_a.clone();
        let write_guard = snapshot_write_lock().lock();
        let handle = thread::spawn(move || {
            save_snapshot_if_not_cancelled(&idx_clone, &snap_a_bg, &hold_flag_bg)
        });
        thread::sleep(Duration::from_millis(25));
        hold_flag.store(true, Ordering::Release);
        drop(write_guard);
        assert!(handle.join().unwrap().is_none());
        assert!(!snap_a.exists(), "cancelled writer must not persist snapshot to old dir");

        let idx_b = QuickIndex::build(&[root_b], 2, 100, None).unwrap();
        let active_flag = AtomicBool::new(false);
        assert!(save_snapshot_if_not_cancelled(&idx_b, &snap_b, &active_flag).is_none());
        assert!(snap_b.is_file(), "active writer must persist snapshot to new dir");

        // 3. queue_pending_rescan 在等待旧扫描期间立即将新路径标记为 scanning: true
        let active_cancel = Mutex::new(Some(Arc::new(AtomicBool::new(false))));
        let mut pending = None;
        let prev_status = quick_status_store().lock().clone();
        let qcfg_b = QuickSearchConfig {
            engine: SearchEngineMode::Builtin,
            include_default_roots: true,
            index_dir: Some(snap_dir_b.to_string_lossy().into_owned()),
            extra_roots: Vec::new(),
            max_depth: 2,
            max_entries: 5_000,
        };
        queue_pending_rescan(qcfg_b, &mut pending, &active_cancel, &Some(idx_a), Some(&snap_a), 0);
        assert!(active_cancel.lock().as_ref().unwrap().load(Ordering::Acquire));
        assert!(pending.is_some());
        let st_now = quick_status_store().lock().clone().unwrap();
        assert!(st_now.summary.scanning);
        assert!(paths_equal_icase(&st_now.snapshot_path, &snap_b));
        assert_eq!(st_now.summary.indexed_count, 0);
        assert!(!st_now.summary.loaded_from_snapshot);
        *quick_status_store().lock() = prev_status;
    }
}
