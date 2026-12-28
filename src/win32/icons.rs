use crate::launcher::{
    expand_env_vars, normalize_path_key, relocate_missing_shortcut_path,
    relocate_versioned_file_path, resolve_shortcut_cached,
};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::UNIX_EPOCH;
use windows::core::{s, Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};
use windows::Win32::UI::Controls::IImageList;
use windows::Win32::UI::Shell::{
    ExtractIconExW, IShellItemImageFactory, IShellLinkW, SHCreateItemFromParsingName,
    SHGetFileInfoW, SHGetImageList, SHGetNameFromIDList, ShellLink, SHFILEINFOW, SHGFI_ICON,
    SHGFI_LARGEICON, SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES, SHIL_EXTRALARGE, SHIL_JUMBO,
    SIGDN_DESKTOPABSOLUTEPARSING, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

const ILD_TRANSPARENT: u32 = 0x0000_0001;
/// 高分屏超采样目标边长：96x96 对 20~44px 绘制提供 2x~4x 面积平均抗锯齿，边缘极度锐利。
const ICON_SUPERSAMPLE_DIM: u32 = 96;

/// 直接供 Direct2D 零编解码秒绘的 Premultiplied BGRA 像素缓冲。
#[derive(Debug, Clone)]
pub struct IconBitmap {
    pub width: u32,
    pub height: u32,
    pub premul_bgra: Vec<u8>,
    /// 是否为「纯白单色线稿图标」（如 Windows Store 浅/暗色纯白 UWP 图标 ChatGPT/Codex）：
    /// 在浅色白底磁贴上纯白图标会隐身，渲染器据此自动为浅色主题生成/使用炭黑反色版本或精致暗色圆底徽章，
    /// 彻底解决纯白 UWP 图标在浅色模式下看不见的痛点！
    pub is_monochrome_white: bool,
}

/// 检测已归一化的 Premultiplied BGRA 图标是否为「高亮度纯白单色图标」（无明显彩色且不透明区域几乎全白）。
pub fn detect_monochrome_white(premul_bgra: &[u8]) -> bool {
    let mut visible = 0usize;
    let mut near_white = 0usize;
    let mut colorful = 0usize;
    for px in premul_bgra.chunks_exact(4) {
        let a = px[3];
        if a < 48 {
            continue;
        }
        visible += 1;
        let af = a as f32 / 255.0;
        let b = (px[0] as f32 / af).min(255.0);
        let g = (px[1] as f32 / af).min(255.0);
        let r = (px[2] as f32 / af).min(255.0);
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        if max_c - min_c > 28.0 {
            colorful += 1;
        }
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        if luma >= 224.0 {
            near_white += 1;
        }
    }
    visible >= 24 && colorful * 25 < visible && near_white * 100 >= visible * 88
}

/// 生成单色纯白图标的深炭黑版本（用于浅色白底主题，保持原 Alpha 轮廓抗锯齿 100% 锐利！）。
pub fn tint_icon_monochrome_dark(src: &IconBitmap) -> IconBitmap {
    let mut out = src.premul_bgra.clone();
    // 炭黑 #18181B（B=27, G=24, R=24），按原 Alpha 预乘
    for px in out.chunks_exact_mut(4) {
        let a = px[3] as u32;
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
        } else {
            px[0] = ((27 * a + 127) / 255) as u8;
            px[1] = ((24 * a + 127) / 255) as u8;
            px[2] = ((24 * a + 127) / 255) as u8;
        }
    }
    IconBitmap {
        width: src.width,
        height: src.height,
        premul_bgra: out,
        is_monochrome_white: false,
    }
}

/// 测试/诊断用的提取元信息（记录提取来源与原始尺寸，便于全量图标检视）。
#[cfg(test)]
#[derive(Debug, Clone)]
pub struct IconExtractReport {
    pub source: String,
    pub raw_width: u32,
    pub raw_height: u32,
    pub bitmap: IconBitmap,
}

/// 进程内懒初始化并常驻一个轻量 COM guard（调用方线程若尚未初始化 STA 则安全配对释放）。
struct ComScope {
    should_uninit: bool,
}

impl ComScope {
    fn enter() -> Option<Self> {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            if hr.is_ok() {
                Some(Self { should_uninit: true })
            } else if hr == RPC_E_CHANGED_MODE {
                Some(Self {
                    should_uninit: false,
                })
            } else {
                None
            }
        }
    }
}

impl Drop for ComScope {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// 加载用户自定义中心图片（支持 PNG/JPG/BMP/GIF/ICO 等全部格式，零额外 crate 依赖）。
/// 自动按目标尺寸居中 Cover 裁剪为正方形并执行面积平均超采样与 Premultiplied BGRA 转换，
/// 供 Direct2D 圆形裁剪直接高质量绘制。
pub fn load_center_image_bitmap(raw_path: &str, target_dim: u32) -> Option<IconBitmap> {
    let expanded = expand_env_vars(raw_path.trim().trim_matches('"'));
    if expanded.is_empty() || !Path::new(&expanded).exists() {
        return None;
    }

    let raw = decode_image_via_gdiplus(&expanded)?;
    let side = raw.width.min(raw.height).max(1);
    let ox = (raw.width - side) / 2;
    let oy = (raw.height - side) / 2;
    let cropped = if ox == 0 && oy == 0 && raw.width == side && raw.height == side {
        raw
    } else {
        let mut sq = vec![0u8; (side * side * 4) as usize];
        let src_stride = (raw.width * 4) as usize;
        let dst_stride = (side * 4) as usize;
        for y in 0..(side as usize) {
            let s_off = (oy as usize + y) * src_stride + (ox as usize) * 4;
            let d_off = y * dst_stride;
            sq[d_off..d_off + dst_stride]
                .copy_from_slice(&raw.premul_bgra[s_off..s_off + dst_stride]);
        }
        IconBitmap {
            width: side,
            height: side,
            premul_bgra: sq,
            is_monochrome_white: false,
        }
    };

    let dst = target_dim.clamp(64, 256);
    if cropped.width > dst || cropped.height > dst {
        Some(area_downsample_premul_bgra(&cropped, dst, dst))
    } else {
        Some(cropped)
    }
}

fn decode_image_via_gdiplus(path: &str) -> Option<IconBitmap> {
    #[repr(C)]
    struct GdiplusStartupInput {
        gdiplus_version: u32,
        debug_event_callback: *mut c_void,
        suppress_background_thread: i32,
        suppress_external_codecs: i32,
    }
    #[repr(C)]
    struct GpRect {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    }
    #[repr(C)]
    struct GpBitmapData {
        width: u32,
        height: u32,
        stride: i32,
        pixel_format: i32,
        scan0: *mut c_void,
        reserved: usize,
    }

    // PixelFormat32bppPARGB = 0x000E200B (直接输出 Premultiplied BGRA)
    const PIXEL_FORMAT_32BPP_PARGB: i32 = 0x000E_200B;
    const IMAGE_LOCK_MODE_READ: u32 = 1;

    type FnStartup =
        unsafe extern "system" fn(*mut usize, *const GdiplusStartupInput, *mut c_void) -> i32;
    type FnShutdown = unsafe extern "system" fn(usize);
    type FnCreateBitmapFromFile = unsafe extern "system" fn(*const u16, *mut *mut c_void) -> i32;
    type FnDisposeImage = unsafe extern "system" fn(*mut c_void) -> i32;
    type FnGetWidth = unsafe extern "system" fn(*mut c_void, *mut u32) -> i32;
    type FnGetHeight = unsafe extern "system" fn(*mut c_void, *mut u32) -> i32;
    type FnLockBits =
        unsafe extern "system" fn(*mut c_void, *const GpRect, u32, i32, *mut GpBitmapData) -> i32;
    type FnUnlockBits = unsafe extern "system" fn(*mut c_void, *mut GpBitmapData) -> i32;

    unsafe {
        let hmod = LoadLibraryA(s!("gdiplus.dll")).ok()?;
        let p_startup = GetProcAddress(hmod, s!("GdiplusStartup"))?;
        let p_shutdown = GetProcAddress(hmod, s!("GdiplusShutdown"))?;
        let p_create = GetProcAddress(hmod, s!("GdipCreateBitmapFromFile"))?;
        let p_dispose = GetProcAddress(hmod, s!("GdipDisposeImage"))?;
        let p_width = GetProcAddress(hmod, s!("GdipGetImageWidth"))?;
        let p_height = GetProcAddress(hmod, s!("GdipGetImageHeight"))?;
        let p_lock = GetProcAddress(hmod, s!("GdipBitmapLockBits"))?;
        let p_unlock = GetProcAddress(hmod, s!("GdipBitmapUnlockBits"))?;

        let gdip_startup: FnStartup = std::mem::transmute(p_startup);
        let gdip_shutdown: FnShutdown = std::mem::transmute(p_shutdown);
        let gdip_create: FnCreateBitmapFromFile = std::mem::transmute(p_create);
        let gdip_dispose: FnDisposeImage = std::mem::transmute(p_dispose);
        let gdip_width: FnGetWidth = std::mem::transmute(p_width);
        let gdip_height: FnGetHeight = std::mem::transmute(p_height);
        let gdip_lock: FnLockBits = std::mem::transmute(p_lock);
        let gdip_unlock: FnUnlockBits = std::mem::transmute(p_unlock);

        let input = GdiplusStartupInput {
            gdiplus_version: 1,
            debug_event_callback: std::ptr::null_mut(),
            suppress_background_thread: 0,
            suppress_external_codecs: 0,
        };
        let mut token: usize = 0;
        if gdip_startup(&mut token, &input, std::ptr::null_mut()) != 0 {
            return None;
        }

        let wide = HSTRING::from(path);
        let mut bitmap: *mut c_void = std::ptr::null_mut();
        let result = if gdip_create(wide.as_ptr(), &mut bitmap) == 0 && !bitmap.is_null() {
            let mut w: u32 = 0;
            let mut h: u32 = 0;
            if gdip_width(bitmap, &mut w) == 0
                && gdip_height(bitmap, &mut h) == 0
                && w > 0
                && h > 0
                && w <= 4096
                && h <= 4096
            {
                let rect = GpRect {
                    x: 0,
                    y: 0,
                    width: w as i32,
                    height: h as i32,
                };
                let mut data = GpBitmapData {
                    width: 0,
                    height: 0,
                    stride: 0,
                    pixel_format: 0,
                    scan0: std::ptr::null_mut(),
                    reserved: 0,
                };
                if gdip_lock(
                    bitmap,
                    &rect,
                    IMAGE_LOCK_MODE_READ,
                    PIXEL_FORMAT_32BPP_PARGB,
                    &mut data,
                ) == 0
                    && !data.scan0.is_null()
                {
                    let row_bytes = (w * 4) as usize;
                    let mut out = vec![0u8; row_bytes * (h as usize)];
                    let stride = data.stride;
                    for y in 0..(h as usize) {
                        let src_row = if stride >= 0 {
                            (data.scan0 as *const u8).add(y * (stride as usize))
                        } else {
                            (data.scan0 as *const u8).offset((y as isize) * (stride as isize))
                        };
                        std::ptr::copy_nonoverlapping(
                            src_row,
                            out.as_mut_ptr().add(y * row_bytes),
                            row_bytes,
                        );
                    }
                    let _ = gdip_unlock(bitmap, &mut data);
                    Some(IconBitmap {
                        width: w,
                        height: h,
                        premul_bgra: out,
                        is_monochrome_white: false,
                    })
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        if !bitmap.is_null() {
            let _ = gdip_dispose(bitmap);
        }
        gdip_shutdown(token);
        result
    }
}

fn icon_mem_cache() -> &'static Mutex<HashMap<String, Option<Arc<IconBitmap>>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Arc<IconBitmap>>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn cache_key_for_path(path: &str) -> String {
    let effective = if Path::new(path).exists() {
        path.to_string()
    } else {
        relocate_versioned_file_path(path)
            .or_else(|| relocate_missing_shortcut_path(path))
            .unwrap_or_else(|| path.to_string())
    };
    let norm = normalize_path_key(&effective);
    let p = Path::new(&norm);
    let (mtime, size) = p
        .metadata()
        .ok()
        .map(|m| {
            let t = m
                .modified()
                .ok()
                .and_then(|v| v.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            (t, m.len())
        })
        .unwrap_or((0, 0));

    let composite = format!("{norm}|{mtime}|{size}");
    format!("{:016x}", fnv1a_64(composite.as_bytes()))
}

/// 获取指定路径对应的 Premultiplied BGRA 内存图标缓存（不存在则提取并缓存）。
pub fn get_icon_bitmap(raw_path: &str) -> Option<Arc<IconBitmap>> {
    let expanded = expand_env_vars(raw_path.trim().trim_matches('"'));
    if expanded.is_empty() {
        return None;
    }

    let key = cache_key_for_path(&expanded);
    if let Some(cached) = icon_mem_cache().lock().get(&key) {
        return cached.clone();
    }

    let extracted = extract_icon_bitmap(&expanded).map(Arc::new);
    icon_mem_cache().lock().insert(key, extracted.clone());
    extracted
}

/// 仅查内存缓存（渲染热路径可避免磁盘阻塞）。
#[cfg(test)]
pub fn get_cached_icon_bitmap(raw_path: &str) -> Option<Arc<IconBitmap>> {
    let expanded = expand_env_vars(raw_path.trim().trim_matches('"'));
    if expanded.is_empty() {
        return None;
    }
    let key = cache_key_for_path(&expanded);
    icon_mem_cache().lock().get(&key).cloned().flatten()
}

/// 带来源与原始尺寸诊断信息的提取入口（供全量 24 图标检视图测试核验）。
#[cfg(test)]
pub fn extract_icon_with_report(raw_path: &str) -> Option<IconExtractReport> {
    let expanded = expand_env_vars(raw_path.trim().trim_matches('"'));
    if expanded.is_empty() {
        return None;
    }
    let (source, raw) = extract_icon_raw(&expanded)?;
    let raw_w = raw.width;
    let raw_h = raw.height;
    let normalized = normalize_icon_canvas(raw, ICON_SUPERSAMPLE_DIM);
    Some(IconExtractReport {
        source,
        raw_width: raw_w,
        raw_height: raw_h,
        bitmap: normalized,
    })
}

/// 在后台线程批量预热槽位图标到内存缓存（初始化 STA COM 确保 Shell 图标扩展稳定）。
pub fn prewarm_icons(paths: Vec<String>) {
    if paths.is_empty() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("onering-icon-warm".to_string())
        .spawn(move || {
            let _com = ComScope::enter();
            for path in paths {
                let _ = get_icon_bitmap(&path);
            }
        });
}

fn extract_icon_bitmap(path: &str) -> Option<IconBitmap> {
    let (_source, raw) = extract_icon_raw(path)?;
    Some(normalize_icon_canvas(raw, ICON_SUPERSAMPLE_DIM))
}

/// 分级高清无箭头图标提取主流程：
/// - 对 `.lnk` 先解析元数据，严禁直接把 `.lnk` 喂给容易返回空白纸张或带小箭头的 `SHGetFileInfoW`：
///   1. 优先尊重 `.lnk` 的有效 `icon_location`（支持独立 `.ico` 与 `exe,index`，避免把 `Antigravity` 错取成 `wscript.exe`）；
///   2. 其次解析非空 `target_path`，直接提取目标可执行文件/文件的高清无箭头原图；
///   3. 若为 UWP / MSIX 快捷方式（`target_path` 为空，如 `ChatGPT.lnk` / `Kazumi.lnk`）：
///      通过 `IShellLinkW::GetIDList` -> `SHGetNameFromIDList` 解析出 AUMID，
///      构造 `shell:AppsFolder\<AUMID>` 调 `IShellItemImageFactory::GetImage(256, SIIGBF_ICONONLY)` 取 256×256 真原版高清图标！
/// - 对非 `.lnk`（`.ico` / `.exe` / 文件夹 / 普通文件 / 不存在路径）：优先无箭头高清提取，逐级安全兜底。
fn extract_icon_raw(path: &str) -> Option<(String, IconBitmap)> {
    let trimmed = path.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("ms-settings:") {
        if let Some(bmp) = extract_via_shell_item_factory(
            r"shell:AppsFolder\windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel",
            true,
        ) {
            return Some(("uri.ms-settings:AppsFolder".to_string(), bmp));
        }
        if let Some((src, bmp)) =
            extract_icon_from_resource(r"C:\Windows\System32\imageres.dll", 109)
        {
            return Some((format!("uri.ms-settings:{src}"), bmp));
        }
    }
    if lower.starts_with(r"shell:appsfolder\") {
        if let Some(bmp) = extract_via_shell_item_factory(trimmed, true) {
            return Some(("uri.appsfolder".to_string(), bmp));
        }
    }

    let p = Path::new(trimmed);
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");

    if ext.eq_ignore_ascii_case("lnk") {
        if p.exists() {
            return extract_lnk_icon_raw(trimmed);
        }
        if let Some(relocated_lnk) = relocate_missing_shortcut_path(trimmed) {
            return extract_lnk_icon_raw(&relocated_lnk);
        }
    }

    if ext.eq_ignore_ascii_case("url") && p.exists() {
        if let Some(res) = extract_url_icon_raw(trimmed) {
            return Some(res);
        }
    }

    extract_non_lnk_icon_raw(trimmed, 0)
}

#[cfg(windows)]
fn decode_gbk_strict(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    const CP_GBK: u32 = 936;
    const MB_ERR_INVALID_CHARS: u32 = 0x0000_0008;
    extern "system" {
        fn MultiByteToWideChar(
            code_page: u32,
            dw_flags: u32,
            lp_multi_byte_str: *const u8,
            cb_multi_byte: i32,
            lp_wide_char_str: *mut u16,
            cch_wide_char: i32,
        ) -> i32;
    }
    unsafe {
        let len = i32::try_from(bytes.len()).ok()?;
        let needed = MultiByteToWideChar(
            CP_GBK,
            MB_ERR_INVALID_CHARS,
            bytes.as_ptr(),
            len,
            std::ptr::null_mut(),
            0,
        );
        if needed <= 0 {
            return None;
        }
        let mut wide = vec![0u16; needed as usize];
        let written = MultiByteToWideChar(
            CP_GBK,
            MB_ERR_INVALID_CHARS,
            bytes.as_ptr(),
            len,
            wide.as_mut_ptr(),
            needed,
        );
        if written <= 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&wide[..written as usize]))
    }
}

/// 解码文本字节流：优先 UTF-8 / UTF-8 BOM，其次 Windows CP936 (GBK)，最后 lossy 兜底。
pub(crate) fn decode_text_bytes_utf8_or_gbk(bytes: &[u8]) -> String {
    let trimmed = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if let Ok(s) = std::str::from_utf8(trimmed) {
        return s.to_string();
    }
    #[cfg(windows)]
    if let Some(gbk) = decode_gbk_strict(trimmed) {
        return gbk;
    }
    String::from_utf8_lossy(trimmed).into_owned()
}

/// 解析 Windows InternetShortcut (`.url`) 的 `IconFile` 与 `IconIndex`（常见于 Steam / Epic 游戏快捷方式）。
/// 直接从目标 `.ico`/`.exe` 提取原始无边框图标，避免 32×32 小图标被 Windows Shell 套上 256×256 细灰外框缩成小红点。
fn parse_url_icon_location(raw_bytes: &[u8]) -> Option<(String, i32)> {
    let text = decode_text_bytes_utf8_or_gbk(raw_bytes);
    let mut icon_file: Option<String> = None;
    let mut icon_index: i32 = 0;
    for line in text.lines() {
        let trimmed = line.trim().trim_start_matches('\u{feff}');
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            let val = v.trim().trim_matches('"');
            if key.eq_ignore_ascii_case("IconFile") && !val.is_empty() {
                icon_file = Some(expand_env_vars(val));
            } else if key.eq_ignore_ascii_case("IconIndex") {
                if let Ok(idx) = val.parse::<i32>() {
                    icon_index = idx;
                }
            }
        }
    }
    icon_file.map(|f| (f, icon_index))
}

fn extract_url_icon_raw(url_path: &str) -> Option<(String, IconBitmap)> {
    let bytes = std::fs::read(url_path).ok()?;
    let (icon_file, icon_index) = parse_url_icon_location(&bytes)?;
    if !icon_file.is_empty() && Path::new(&icon_file).exists() {
        if let Some((src, bmp)) = extract_icon_from_resource(&icon_file, icon_index) {
            return Some((format!("url.iconFile:{src}"), bmp));
        }
    }
    None
}

fn extract_lnk_icon_raw(lnk_path: &str) -> Option<(String, IconBitmap)> {
    extract_lnk_icon_raw_inner(lnk_path, true)
}

fn extract_lnk_icon_raw_inner(lnk_path: &str, allow_relocate_shortcut: bool) -> Option<(String, IconBitmap)> {
    if let Some(resolved) = resolve_shortcut_cached(lnk_path) {
        // 1. 优先尊重快捷方式自定义的 icon_location（如 Antigravity -> Antigravity.exe,0；豆包/MuMu -> 独立 .ico）
        if let Some(ref loc) = resolved.icon_location {
            let clean_loc = expand_env_vars(loc.trim().trim_matches('"'));
            let effective_loc = if !clean_loc.is_empty() && Path::new(&clean_loc).exists() {
                Some(clean_loc)
            } else {
                relocate_versioned_file_path(&clean_loc)
            };
            if let Some(loc_path) = effective_loc {
                if let Some((src, bmp)) = extract_icon_from_resource(&loc_path, resolved.icon_index)
                {
                    return Some((format!("lnk.iconLoc:{src}"), bmp));
                }
            }
        }

        // 2. 其次提取快捷方式真实目标 target_path（100% 跳过快捷方式左下角小箭头）
        let target = resolved.target_path.trim();
        let effective_target = if !target.is_empty() && Path::new(target).exists() {
            Some(target.to_string())
        } else {
            relocate_versioned_file_path(target)
        };
        if let Some(target_path) = effective_target {
            if let Some((src, bmp)) = extract_non_lnk_icon_raw(&target_path, 0) {
                return Some((format!("lnk.target:{src}"), bmp));
            }
        }
    }

    // 3. UWP / MSIX / Store 应用快捷方式（target_path 为空，靠内部 PIDL 指向 AppsFolder\<AUMID>）
    if let Some(aumid_or_parsing) = resolve_lnk_pidl_parsing_name(lnk_path) {
        if let Some(apps_uri) = build_uwp_apps_uri(&aumid_or_parsing) {
            if let Some(bmp) = extract_via_shell_item_factory(&apps_uri, true) {
                return Some(("lnk.uwp:AppsFolder".to_string(), bmp));
            }
        }
    }

    // 3.5 若原快捷方式内部指向已彻底失效，从同目录或系统开始菜单找回同名最新有效快捷方式（防死循环仅一次）
    if allow_relocate_shortcut {
        if let Some(relocated_lnk) = relocate_missing_shortcut_path(lnk_path) {
            if let Some((src, bmp)) = extract_lnk_icon_raw_inner(&relocated_lnk, false) {
                return Some((format!("lnk.relocated:{src}"), bmp));
            }
        }
    }

    // 4. 直接对 .lnk 尝试 IShellItemImageFactory（优先 ICONONLY，回退默认）
    if let Some(bmp) = extract_via_shell_item_factory(lnk_path, true) {
        return Some(("lnk.shellItem".to_string(), bmp));
    }

    // 5. 最终兜底：系统图标列表
    acquire_via_system_imagelist(lnk_path).map(|(src, bmp)| (format!("lnk.fallback:{src}"), bmp))
}

fn extract_non_lnk_icon_raw(path: &str, icon_index: i32) -> Option<(String, IconBitmap)> {
    let relocated;
    let effective_path = if Path::new(path).exists() {
        path
    } else if let Some(new_path) = relocate_versioned_file_path(path) {
        relocated = new_path;
        relocated.as_str()
    } else {
        path
    };
    let p = Path::new(effective_path);
    let exists = p.exists();
    let is_dir = exists && p.is_dir();

    if exists && !is_dir {
        if let Some((src, bmp)) = extract_icon_from_resource(effective_path, icon_index) {
            return Some((src, bmp));
        }
        if let Some(bmp) = extract_via_shell_item_factory(effective_path, false) {
            return Some(("shellItem".to_string(), bmp));
        }
    } else if exists && is_dir {
        if let Some(bmp) = extract_via_shell_item_factory(effective_path, false) {
            return Some(("dir.shellItem".to_string(), bmp));
        }
    }

    acquire_via_system_imagelist(effective_path)
}

/// 从资源文件（`.ico` / `.exe` / `.dll`）提取最高清晰度原生帧（最高 256×256）。
fn extract_icon_from_resource(path: &str, index: i32) -> Option<(String, IconBitmap)> {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    let is_pe_or_ico = ext.eq_ignore_ascii_case("exe")
        || ext.eq_ignore_ascii_case("dll")
        || ext.eq_ignore_ascii_case("ico");
    if !is_pe_or_ico {
        return None;
    }

    // 1. 优先调用 user32!PrivateExtractIconsW 请求 256×256 原生最高帧（不会像 ExtractIconExW 强制缩到 32px）
    for &req_dim in &[256i32, 128, 64, 48] {
        if let Some(hicon) = private_extract_icon(path, index, req_dim) {
            let bmp = hicon_to_premul_bgra(hicon);
            unsafe {
                let _ = DestroyIcon(hicon);
            }
            if let Some(b) = bmp {
                if has_visible_pixels(&b) {
                    return Some((format!("privateExtract({req_dim})"), b));
                }
            }
        }
    }

    // 2. 对独立 .ico 文件回退 GDI+ 直接解码
    if ext.eq_ignore_ascii_case("ico") {
        if let Some(b) = decode_image_via_gdiplus(path) {
            if has_visible_pixels(&b) {
                return Some(("gdiplus.ico".to_string(), b));
            }
        }
    }

    // 3. 回退标准 ExtractIconExW
    if let Some(hicon) = extract_icon_by_index(path, index) {
        let bmp = hicon_to_premul_bgra(hicon);
        unsafe {
            let _ = DestroyIcon(hicon);
        }
        if let Some(b) = bmp {
            if has_visible_pixels(&b) {
                return Some(("extractIconEx".to_string(), b));
            }
        }
    }

    None
}

/// 动态调用 `user32.dll!PrivateExtractIconsW` 获取指定分辨率（最高 256×256）原生图标帧。
fn private_extract_icon(path: &str, index: i32, dim: i32) -> Option<HICON> {
    type FnPrivateExtractIconsW = unsafe extern "system" fn(
        sz_file_name: *const u16,
        n_icon_index: i32,
        cx_icon: i32,
        cy_icon: i32,
        phicon: *mut HICON,
        piconid: *mut u32,
        n_icons: u32,
        flags: u32,
    ) -> u32;

    static FN_CACHE: OnceLock<Option<FnPrivateExtractIconsW>> = OnceLock::new();
    let func = (*FN_CACHE.get_or_init(|| unsafe {
        let hmod = LoadLibraryA(s!("user32.dll")).ok()?;
        let proc = GetProcAddress(hmod, s!("PrivateExtractIconsW"))?;
        Some(std::mem::transmute::<_, FnPrivateExtractIconsW>(proc))
    }))?;

    let wide = HSTRING::from(path);
    let mut hicon = HICON::default();
    let mut icon_id: u32 = 0;
    let count = unsafe {
        func(
            wide.as_ptr(),
            index,
            dim,
            dim,
            &mut hicon,
            &mut icon_id,
            1,
            0,
        )
    };
    if count > 0 && count != u32::MAX && !hicon.0.is_null() {
        Some(hicon)
    } else {
        None
    }
}

/// 将 `.lnk` 内部 PIDL 解析名归一化为 `IShellItemImageFactory` 可识别的 `AppsFolder` URI。
fn build_uwp_apps_uri(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains('\\') || trimmed.contains(':') {
        Some(trimmed.to_string())
    } else {
        Some(format!(r"shell:AppsFolder\{trimmed}"))
    }
}

/// 解析 `.lnk` 内部 PIDL 的绝对解析名（对 UWP / Store 快捷方式直接得到 AUMID，如 `OpenAI.Codex_...!App`）。
fn resolve_lnk_pidl_parsing_name(lnk_path: &str) -> Option<String> {
    let _com = ComScope::enter()?;
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist: IPersistFile = link.cast().ok()?;
        let wide_path = HSTRING::from(lnk_path);
        persist.Load(PCWSTR(wide_path.as_ptr()), STGM_READ).ok()?;

        let pidl = link.GetIDList().ok()?;
        if pidl.is_null() {
            return None;
        }
        let name_res = SHGetNameFromIDList(pidl, SIGDN_DESKTOPABSOLUTEPARSING);
        CoTaskMemFree(Some(pidl as *const c_void));

        let pwstr = name_res.ok()?;
        if pwstr.0.is_null() {
            return None;
        }
        let s = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const c_void));
        s
    }
}

/// 通过 `IShellItemImageFactory::GetImage` 获取 256×256 高清图标（支持 `shell:AppsFolder\<AUMID>` 与普通路径）。
/// 实测关键细节：UWP `AppsFolder` 项目同时传 `SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK` 会返回 `E_PENDING` (`0x8000000A`)，
/// 而单独传 `SIIGBF_ICONONLY` 稳定返回 256×256 原版透明高清图标！
fn extract_via_shell_item_factory(parsing_name: &str, is_uwp_or_lnk: bool) -> Option<IconBitmap> {
    let _com = ComScope::enter()?;
    unsafe {
        let wide = HSTRING::from(parsing_name);
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        let sz = SIZE { cx: 256, cy: 256 };

        let flag_attempts = if is_uwp_or_lnk {
            [
                SIIGBF_ICONONLY,
                windows::Win32::UI::Shell::SIIGBF(0),
                SIIGBF_BIGGERSIZEOK,
            ]
        } else {
            [
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
                SIIGBF_ICONONLY,
                SIIGBF_BIGGERSIZEOK,
            ]
        };

        for flags in flag_attempts {
            if let Ok(hbm) = factory.GetImage(sz, flags) {
                if !hbm.0.is_null() {
                    let bmp = hbitmap_to_premul_bgra(hbm);
                    let _ = DeleteObject(hbm);
                    if let Some(b) = bmp {
                        if has_visible_pixels(&b) {
                            return Some(b);
                        }
                    }
                }
            }
        }
        None
    }
}

fn acquire_via_system_imagelist(path: &str) -> Option<(String, IconBitmap)> {
    let _com = ComScope::enter();
    let p = Path::new(path);
    let exists = p.exists();
    let is_dir = exists && p.is_dir();
    let wide = HSTRING::from(path);
    let attrs = if is_dir {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        FILE_ATTRIBUTE_NORMAL
    };

    let sys_flags = if !exists {
        SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES
    } else {
        SHGFI_SYSICONINDEX
    };
    unsafe {
        let mut sfi_idx = SHFILEINFOW::default();
        let res = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            attrs,
            Some(&mut sfi_idx),
            size_of::<SHFILEINFOW>() as u32,
            sys_flags,
        );
        if res != 0 {
            if let Ok(jumbo_list) = SHGetImageList::<IImageList>(SHIL_JUMBO as i32) {
                if let Ok(hicon) = jumbo_list.GetIcon(sfi_idx.iIcon, ILD_TRANSPARENT) {
                    if !hicon.0.is_null() {
                        let bmp = hicon_to_premul_bgra(hicon);
                        let _ = DestroyIcon(hicon);
                        if let Some(b) = bmp {
                            if !is_jumbo_corner_padded(&b) && has_visible_pixels(&b) {
                                return Some(("sys.jumbo".to_string(), b));
                            }
                        }
                    }
                }
            }
            if let Ok(img_list) = SHGetImageList::<IImageList>(SHIL_EXTRALARGE as i32) {
                if let Ok(hicon) = img_list.GetIcon(sfi_idx.iIcon, ILD_TRANSPARENT) {
                    if !hicon.0.is_null() {
                        let bmp = hicon_to_premul_bgra(hicon);
                        let _ = DestroyIcon(hicon);
                        if let Some(b) = bmp {
                            if has_visible_pixels(&b) {
                                return Some(("sys.extralarge".to_string(), b));
                            }
                        }
                    }
                }
            }
        }
    }

    let mut sfi = SHFILEINFOW::default();
    let flags = if !exists {
        SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES
    } else {
        SHGFI_ICON | SHGFI_LARGEICON
    };
    unsafe {
        let res = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            attrs,
            Some(&mut sfi),
            size_of::<SHFILEINFOW>() as u32,
            flags,
        );
        if res != 0 && !sfi.hIcon.0.is_null() {
            let bmp = hicon_to_premul_bgra(sfi.hIcon);
            let _ = DestroyIcon(sfi.hIcon);
            if let Some(b) = bmp {
                if has_visible_pixels(&b) {
                    return Some(("sys.large".to_string(), b));
                }
            }
        }
    }
    None
}

fn extract_icon_by_index(path: &str, index: i32) -> Option<HICON> {
    let wide = HSTRING::from(path);
    let mut large = [HICON::default(); 1];
    unsafe {
        let count = ExtractIconExW(
            PCWSTR(wide.as_ptr()),
            index,
            Some(large.as_mut_ptr()),
            None,
            1,
        );
        if count > 0 && !large[0].0.is_null() {
            Some(large[0])
        } else {
            None
        }
    }
}

fn has_visible_pixels(bmp: &IconBitmap) -> bool {
    bmp.premul_bgra.chunks_exact(4).any(|px| px[3] > 14)
}

/// 检测 256×256 JUMBO 图标是否实际为老式 32/48px 小图标贴在画布左上角。
fn is_jumbo_corner_padded(bmp: &IconBitmap) -> bool {
    if bmp.width < 128 || bmp.height < 128 {
        return false;
    }
    let w = bmp.width as usize;
    let h = bmp.height as usize;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut visible = 0usize;
    for y in 0..h {
        let row = y * w * 4;
        for x in 0..w {
            if bmp.premul_bgra[row + x * 4 + 3] > 16 {
                visible += 1;
                if x > max_x {
                    max_x = x;
                }
                if y > max_y {
                    max_y = y;
                }
            }
        }
    }
    if visible == 0 {
        return true;
    }
    // 严格判定：若所有主体落在左上角 50% 象限内（常见 48px/64px 贴在 256px 左上角），丢弃回退 48px
    max_x < w / 2 && max_y < h / 2
}

/// 智能紧边界归一化 + 面积平均超采样（Premultiplied BGRA）：
/// 1. 扫描主体有效像素（`alpha > 14`），自动剔除四周多余透明留白与 1~2px 离群杂点；
/// 2. 区分满幅圆角方形图标（占满率 > 0.78，按 85% 安全框摆放防显胖）与异形轮廓图标（如 Steam/Antigravity/ChatGPT，按 90% 安全框居中对齐）；
/// 3. 等比面积平均超采样绘制到统一 `target_dim × target_dim` 画布，使全盘 24 个图标视觉体量与重心达到苹果级整齐统一！
pub fn normalize_icon_canvas(src: IconBitmap, target_dim: u32) -> IconBitmap {
    let dst_dim = target_dim.clamp(32, 256);
    let sw = src.width as usize;
    let sh = src.height as usize;
    if sw == 0 || sh == 0 || src.premul_bgra.len() < sw * sh * 4 {
        return src;
    }

    // 统计每行/每列有效像素数，滤除极稀疏离群噪点（单行/单列有效像素 <= 1 且总量很大时忽略）
    let mut row_counts = vec![0usize; sh];
    let mut col_counts = vec![0usize; sw];
    let mut total_visible = 0usize;
    for y in 0..sh {
        let row = y * sw * 4;
        for x in 0..sw {
            if src.premul_bgra[row + x * 4 + 3] > 14 {
                row_counts[y] += 1;
                col_counts[x] += 1;
                total_visible += 1;
            }
        }
    }

    if total_visible == 0 {
        return area_downsample_premul_bgra(&src, dst_dim, dst_dim);
    }

    let noise_thresh = if total_visible > 200 { 2usize } else { 1usize };
    let min_x = col_counts
        .iter()
        .position(|&c| c >= noise_thresh)
        .unwrap_or(0);
    let max_x = col_counts
        .iter()
        .rposition(|&c| c >= noise_thresh)
        .unwrap_or(sw - 1);
    let min_y = row_counts
        .iter()
        .position(|&c| c >= noise_thresh)
        .unwrap_or(0);
    let max_y = row_counts
        .iter()
        .rposition(|&c| c >= noise_thresh)
        .unwrap_or(sh - 1);

    if max_x <= min_x || max_y <= min_y {
        return area_downsample_premul_bgra(&src, dst_dim, dst_dim);
    }

    let bw = (max_x - min_x + 1) as f32;
    let bh = (max_y - min_y + 1) as f32;
    let bbox_area = (bw * bh).max(1.0);
    let fill_ratio = (total_visible as f32 / bbox_area).clamp(0.0, 1.0);

    // 满幅圆角方块（如 WorkBuddy / 豆包 / QQ音乐 / Kazumi）视觉体量偏重，收至 85% 比例；
    // 异形/镂空图标（如 Antigravity / ChatGPT / Edge / Steam）放至 90% 比例，使全盘视觉重量完全平衡！
    let target_ratio = if fill_ratio > 0.78 { 0.85f32 } else { 0.90f32 };
    let max_side = bw.max(bh);
    let draw_scale = (dst_dim as f32 * target_ratio) / max_side;
    let out_w = (bw * draw_scale).max(1.0);
    let out_h = (bh * draw_scale).max(1.0);
    let off_x = (dst_dim as f32 - out_w) * 0.5;
    let off_y = (dst_dim as f32 - out_h) * 0.5;

    let d_u = dst_dim as usize;
    let mut dst = vec![0u8; d_u * d_u * 4];

    for dy in 0..d_u {
        let py0 = dy as f32;
        let py1 = py0 + 1.0;
        let oy0 = py0.max(off_y);
        let oy1 = py1.min(off_y + out_h);
        if oy1 <= oy0 {
            continue;
        }
        let sy_f0 = min_y as f32 + (oy0 - off_y) / draw_scale;
        let sy_f1 = (min_y as f32 + (oy1 - off_y) / draw_scale).min(sh as f32);
        let sy0 = sy_f0.floor().max(0.0) as usize;
        let sy1 = (sy_f1.ceil() as usize).min(sh);

        for dx in 0..d_u {
            let px0 = dx as f32;
            let px1 = px0 + 1.0;
            let ox0 = px0.max(off_x);
            let ox1 = px1.min(off_x + out_w);
            if ox1 <= ox0 {
                continue;
            }
            let sx_f0 = min_x as f32 + (ox0 - off_x) / draw_scale;
            let sx_f1 = (min_x as f32 + (ox1 - off_x) / draw_scale).min(sw as f32);
            let sx0 = sx_f0.floor().max(0.0) as usize;
            let sx1 = (sx_f1.ceil() as usize).min(sw);

            let mut acc_b = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_r = 0.0f32;
            let mut acc_a = 0.0f32;
            let mut w_sum = 0.0f32;

            for sy in sy0..sy1 {
                let wy = (sy_f1.min((sy + 1) as f32) - sy_f0.max(sy as f32)).max(0.0);
                if wy <= 0.0 {
                    continue;
                }
                let row = sy * sw * 4;
                for sx in sx0..sx1 {
                    let wx = (sx_f1.min((sx + 1) as f32) - sx_f0.max(sx as f32)).max(0.0);
                    let w = wx * wy;
                    if w <= 0.0 {
                        continue;
                    }
                    let idx = row + sx * 4;
                    acc_b += src.premul_bgra[idx] as f32 * w;
                    acc_g += src.premul_bgra[idx + 1] as f32 * w;
                    acc_r += src.premul_bgra[idx + 2] as f32 * w;
                    acc_a += src.premul_bgra[idx + 3] as f32 * w;
                    w_sum += w;
                }
            }

            if w_sum > 1e-6 {
                // 边缘部分覆盖像素按目标像素内实际覆盖比例调制，保证外沿抗锯齿平滑
                let cell_cov = ((ox1 - ox0) * (oy1 - oy0)).clamp(0.0, 1.0);
                let inv = cell_cov / w_sum;
                let a = (acc_a * inv).round().clamp(0.0, 255.0) as u8;
                let out = (dy * d_u + dx) * 4;
                dst[out] = (acc_b * inv).round().clamp(0.0, a as f32) as u8;
                dst[out + 1] = (acc_g * inv).round().clamp(0.0, a as f32) as u8;
                dst[out + 2] = (acc_r * inv).round().clamp(0.0, a as f32) as u8;
                dst[out + 3] = a;
            }
        }
    }

    let is_mono_white = detect_monochrome_white(&dst);
    IconBitmap {
        width: dst_dim,
        height: dst_dim,
        premul_bgra: dst,
        is_monochrome_white: is_mono_white,
    }
}

/// 高质量面积平均降采样（Premultiplied BGRA）：用于自定义中心图与无裁剪场景。
fn area_downsample_premul_bgra(src: &IconBitmap, dst_w: u32, dst_h: u32) -> IconBitmap {
    let sw = src.width as f32;
    let sh = src.height as f32;
    let dw = dst_w.max(1) as usize;
    let dh = dst_h.max(1) as usize;
    let sw_u = src.width as usize;
    let mut dst = vec![0u8; dw * dh * 4];
    let scale_x = sw / dw as f32;
    let scale_y = sh / dh as f32;

    for y in 0..dh {
        let fy0 = y as f32 * scale_y;
        let fy1 = ((y + 1) as f32 * scale_y).min(sh);
        let y0 = fy0.floor() as usize;
        let y1 = (fy1.ceil() as usize).min(src.height as usize);
        for x in 0..dw {
            let fx0 = x as f32 * scale_x;
            let fx1 = ((x + 1) as f32 * scale_x).min(sw);
            let x0 = fx0.floor() as usize;
            let x1 = (fx1.ceil() as usize).min(sw_u);

            let mut acc_b = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_r = 0.0f32;
            let mut acc_a = 0.0f32;
            let mut w_sum = 0.0f32;

            for sy in y0..y1 {
                let wy = (fy1.min((sy + 1) as f32) - fy0.max(sy as f32)).max(0.0);
                if wy <= 0.0 {
                    continue;
                }
                let row = sy * sw_u * 4;
                for sx in x0..x1 {
                    let wx = (fx1.min((sx + 1) as f32) - fx0.max(sx as f32)).max(0.0);
                    let w = wx * wy;
                    if w <= 0.0 {
                        continue;
                    }
                    let idx = row + sx * 4;
                    acc_b += src.premul_bgra[idx] as f32 * w;
                    acc_g += src.premul_bgra[idx + 1] as f32 * w;
                    acc_r += src.premul_bgra[idx + 2] as f32 * w;
                    acc_a += src.premul_bgra[idx + 3] as f32 * w;
                    w_sum += w;
                }
            }

            let out = (y * dw + x) * 4;
            if w_sum > 1e-6 {
                let inv = 1.0 / w_sum;
                let a = (acc_a * inv).round().clamp(0.0, 255.0) as u8;
                dst[out] = (acc_b * inv).round().clamp(0.0, a as f32) as u8;
                dst[out + 1] = (acc_g * inv).round().clamp(0.0, a as f32) as u8;
                dst[out + 2] = (acc_r * inv).round().clamp(0.0, a as f32) as u8;
                dst[out + 3] = a;
            }
        }
    }

    let is_mono_white = detect_monochrome_white(&dst);
    IconBitmap {
        width: dst_w,
        height: dst_h,
        premul_bgra: dst,
        is_monochrome_white: is_mono_white,
    }
}

/// 将直通 alpha 的 BGRA 缓冲原地预乘，供 Direct2D `PREMULTIPLIED` 位图直接绘制。
pub fn ensure_premultiplied_bgra(bgra: &mut [u8]) {
    let needs_premul = bgra.chunks_exact(4).any(|px| {
        let a = px[3];
        a < 255 && (px[0] > a || px[1] > a || px[2] > a)
    });
    if !needs_premul {
        return;
    }
    for px in bgra.chunks_exact_mut(4) {
        let a = px[3] as u32;
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
        } else if a < 255 {
            px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
            px[1] = ((px[1] as u32 * a + 127) / 255) as u8;
            px[2] = ((px[2] as u32 * a + 127) / 255) as u8;
        }
    }
}

/// 读取 `IShellItemImageFactory::GetImage` 返回的 32bpp `HBITMAP` 为 top-down Premultiplied BGRA。
unsafe fn hbitmap_to_premul_bgra(hbm: HBITMAP) -> Option<IconBitmap> {
    let mut bm = BITMAP::default();
    if GetObjectW(
        hbm,
        size_of::<BITMAP>() as i32,
        Some(&mut bm as *mut BITMAP as *mut _),
    ) == 0
    {
        return None;
    }
    let width = bm.bmWidth.max(1) as u32;
    let height = bm.bmHeight.abs().max(1) as u32;
    if width > 512 || height > 512 {
        return None;
    }

    let mut bgra = read_bitmap_bgra(hbm, width, height)?;
    let all_zero_alpha = bgra.chunks_exact(4).all(|px| px[3] == 0);
    if all_zero_alpha {
        // 无 alpha 通道的 32bpp RGB 位图：按不透明处理
        for px in bgra.chunks_exact_mut(4) {
            px[3] = 255;
        }
    } else {
        ensure_premultiplied_bgra(&mut bgra);
    }

    Some(IconBitmap {
        width,
        height,
        premul_bgra: bgra,
        is_monochrome_white: false,
    })
}

fn hicon_to_premul_bgra(hicon: HICON) -> Option<IconBitmap> {
    unsafe {
        let mut icon_info = ICONINFO::default();
        if GetIconInfo(hicon, &mut icon_info).is_err() {
            return None;
        }

        let res = (|| -> Option<IconBitmap> {
            let color_bm = icon_info.hbmColor;
            if color_bm.0.is_null() {
                return None;
            }

            let mut bm = BITMAP::default();
            if GetObjectW(
                color_bm,
                size_of::<BITMAP>() as i32,
                Some(&mut bm as *mut BITMAP as *mut _),
            ) == 0
            {
                return None;
            }

            let width = bm.bmWidth.max(1) as u32;
            let height = bm.bmHeight.abs().max(1) as u32;
            if width > 512 || height > 512 {
                return None;
            }

            let mut bgra = read_bitmap_bgra(color_bm, width, height)?;

            let all_zero_alpha = bgra.chunks_exact(4).all(|px| px[3] == 0);
            if all_zero_alpha && !icon_info.hbmMask.0.is_null() {
                let mut mask_bm = BITMAP::default();
                let mask_h = if GetObjectW(
                    icon_info.hbmMask,
                    size_of::<BITMAP>() as i32,
                    Some(&mut mask_bm as *mut BITMAP as *mut _),
                ) != 0
                    && mask_bm.bmHeight > 0
                {
                    (mask_bm.bmHeight as u32).min(1024)
                } else {
                    height
                };

                if let Some(mask_bgra) = read_bitmap_bgra(icon_info.hbmMask, width, mask_h) {
                    let row_bytes = (width * 4) as usize;
                    let and_mask = &mask_bgra[..(height as usize * row_bytes).min(mask_bgra.len())];
                    for (px, mpx) in bgra.chunks_exact_mut(4).zip(and_mask.chunks_exact(4)) {
                        if mpx[0] > 128 && mpx[1] > 128 && mpx[2] > 128 {
                            px[0] = 0;
                            px[1] = 0;
                            px[2] = 0;
                            px[3] = 0;
                        } else {
                            px[3] = 255;
                        }
                    }
                } else {
                    for px in bgra.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                }
            } else {
                ensure_premultiplied_bgra(&mut bgra);
            }

            Some(IconBitmap {
                width,
                height,
                premul_bgra: bgra,
                is_monochrome_white: false,
            })
        })();

        if !icon_info.hbmColor.0.is_null() {
            let _ = DeleteObject(icon_info.hbmColor);
        }
        if !icon_info.hbmMask.0.is_null() {
            let _ = DeleteObject(icon_info.hbmMask);
        }

        res
    }
}

unsafe fn read_bitmap_bgra(hbm: HBITMAP, width: u32, height: u32) -> Option<Vec<u8>> {
    let hdc = CreateCompatibleDC(None);
    if hdc.0.is_null() {
        return None;
    }

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32), // 强制 top-down 行序
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut pixels = vec![0u8; (width * height * 4) as usize];
    let rows = GetDIBits(
        hdc,
        hbm,
        0,
        height,
        Some(pixels.as_mut_ptr() as *mut _),
        &mut bmi,
        DIB_RGB_COLORS,
    );
    let _ = DeleteDC(hdc);

    if rows == 0 {
        None
    } else {
        Some(pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_extraction_handles_exe_dir_and_missing_file_fallback() {
        let notepad = get_icon_bitmap(r"C:\Windows\System32\notepad.exe");
        assert!(
            notepad.as_ref().is_some_and(|b| b.width == ICON_SUPERSAMPLE_DIM
                && b.height == ICON_SUPERSAMPLE_DIM
                && b.premul_bgra.len() == (b.width * b.height * 4) as usize),
            "expected normalized premultiplied BGRA icon for notepad.exe"
        );

        let win_dir = get_icon_bitmap(r"C:\Windows");
        assert!(win_dir.is_some(), "expected icon bitmap for C:\\Windows");

        let missing_txt = get_icon_bitmap(r"C:\__onering_nonexistent_dir__\sample.txt");
        assert!(
            missing_txt.is_some(),
            "expected fallback icon bitmap for nonexistent .txt"
        );

        assert!(get_cached_icon_bitmap(r"C:\Windows\System32\notepad.exe").is_some());
    }

    #[test]
    fn ensure_premultiplied_bgra_handles_straight_and_already_premul() {
        let mut straight = vec![200, 100, 50, 128];
        ensure_premultiplied_bgra(&mut straight);
        assert!(straight[0] <= 128 && straight[1] <= 128 && straight[2] <= 128);
        assert_eq!(straight[3], 128);

        let mut premul = vec![64, 32, 16, 128];
        ensure_premultiplied_bgra(&mut premul);
        assert_eq!(premul, vec![64, 32, 16, 128]);
    }

    #[test]
    fn normalize_icon_canvas_centers_offcenter_subject_cleanly() {
        // 构造一个偏在左上角 20..60 的小方块，验证归一化后被等比居中放置
        let mut bgra = vec![0u8; 100 * 100 * 4];
        for y in 10..30 {
            for x in 10..30 {
                let i = (y * 100 + x) * 4;
                bgra[i] = 200;
                bgra[i + 1] = 120;
                bgra[i + 2] = 60;
                bgra[i + 3] = 255;
            }
        }
        let norm = normalize_icon_canvas(
            IconBitmap {
                width: 100,
                height: 100,
                premul_bgra: bgra,
                is_monochrome_white: false,
            },
            96,
        );
        assert_eq!((norm.width, norm.height), (96, 96));
        // 中心点必然不透明，四个角必然透明
        let center = (48 * 96 + 48) * 4;
        assert_eq!(norm.premul_bgra[center + 3], 255);
        assert_eq!(norm.premul_bgra[3], 0);
        assert_eq!(norm.premul_bgra[(95 * 96 + 95) * 4 + 3], 0);
    }

    #[test]
    fn uwp_uri_normalization_and_synthetic_lnk_handling() {
        assert_eq!(
            build_uwp_apps_uri("Demo.Package_12345!App").as_deref(),
            Some(r"shell:AppsFolder\Demo.Package_12345!App")
        );
        assert_eq!(
            build_uwp_apps_uri(r"shell:AppsFolder\Demo.Package_12345!App").as_deref(),
            Some(r"shell:AppsFolder\Demo.Package_12345!App")
        );
        assert_eq!(
            build_uwp_apps_uri(r"AppsFolder\Demo.Package_12345!App").as_deref(),
            Some(r"AppsFolder\Demo.Package_12345!App")
        );
        assert_eq!(build_uwp_apps_uri(""), None);
        assert_eq!(build_uwp_apps_uri("   "), None);

        let dir = tempfile::tempdir().expect("create tempdir");
        let missing_lnk = dir.path().join("DemoApp.lnk");
        assert!(resolve_lnk_pidl_parsing_name(&missing_lnk.to_string_lossy()).is_none());

        let invalid_lnk = dir.path().join("Broken.lnk");
        std::fs::write(&invalid_lnk, b"not a valid lnk").expect("write broken lnk");
        assert!(resolve_lnk_pidl_parsing_name(&invalid_lnk.to_string_lossy()).is_none());
        let rep = extract_icon_with_report(&invalid_lnk.to_string_lossy())
            .expect("broken .lnk should gracefully fall back to a valid icon");
        assert!(has_visible_pixels(&rep.bitmap));
    }

    #[test]
    fn parse_url_icon_location_extracts_steam_icon_file_and_index() {
        let sample = b"[InternetShortcut]\r\nURL=steam://rungameid/1293830\r\nIconIndex=2\r\nIconFile=C:\\Program Files (x86)\\Steam\\steam\\games\\demo.ico\r\n";
        let (file, idx) = parse_url_icon_location(sample).expect("must parse IconFile");
        assert_eq!(file, r"C:\Program Files (x86)\Steam\steam\games\demo.ico");
        assert_eq!(idx, 2);

        // GBK 编码的 .url 中文路径应能通过 parse_url_icon_location 正确解析
        let mut gbk_url = Vec::new();
        gbk_url.extend_from_slice(b"[InternetShortcut]\r\nIconIndex=1\r\nIconFile=C:\\");
        gbk_url.extend_from_slice(&[0xD1, 0xDD, 0xCA, 0xBE]); // "演示"
        gbk_url.extend_from_slice(b"\\");
        gbk_url.extend_from_slice(&[0xD3, 0xCE, 0xCF, 0xB7]); // "游戏"
        gbk_url.extend_from_slice(b".ico\r\n");
        let (gbk_file, gbk_idx) =
            parse_url_icon_location(&gbk_url).expect("must parse GBK IconFile");
        assert_eq!(gbk_file, r"C:\演示\游戏.ico");
        assert_eq!(gbk_idx, 1);

        let dir = tempfile::tempdir().expect("create tempdir");
        let demo_url = dir.path().join("DemoGame.url");
        let url_content = "[InternetShortcut]\r\nURL=steam://rungameid/100\r\nIconIndex=0\r\nIconFile=C:\\Windows\\System32\\notepad.exe\r\n";
        std::fs::write(&demo_url, url_content).expect("write demo .url");
        let rep = extract_icon_with_report(&demo_url.to_string_lossy())
            .expect("synthetic .url must extract raw icon");
        assert!(
            rep.source.starts_with("url.iconFile:"),
            "expected direct url.iconFile extraction without shell border, got {}",
            rep.source
        );
        assert!(has_visible_pixels(&rep.bitmap));
    }

    #[cfg(windows)]
    #[test]
    fn decode_text_bytes_utf8_or_gbk_supports_utf8_bom_and_gbk_chinese() {
        let utf8_bom = "\u{feff}[InternetShortcut]\nIconFile=演示路径\\图标.ico\n";
        let decoded_utf8 = decode_text_bytes_utf8_or_gbk(utf8_bom.as_bytes());
        assert!(decoded_utf8.starts_with("[InternetShortcut]"));
        assert!(decoded_utf8.contains("演示路径\\图标.ico"));

        // "[设置]\n名称=检索\n" 的 GBK (CP936) 字节序列
        let gbk_bytes: &[u8] = &[
            b'[', 0xC9, 0xE8, 0xD6, 0xC3, b']', b'\n',
            0xC3, 0xFB, 0xB3, 0xC6, b'=',
            0xBC, 0xEC, 0xCB, 0xF7, b'\n',
        ];
        let decoded_gbk = decode_text_bytes_utf8_or_gbk(gbk_bytes);
        assert_eq!(decoded_gbk, "[设置]\n名称=检索\n");

        assert_eq!(decode_text_bytes_utf8_or_gbk(b""), "");

        // 非法 UTF-8 且非法 GBK 序列应安全回退 lossy UTF-8，不 panic
        let invalid_bytes: &[u8] = &[0xFF, 0xFE, 0x80];
        let decoded_invalid = decode_text_bytes_utf8_or_gbk(invalid_bytes);
        assert!(!decoded_invalid.is_empty());
    }

    #[test]
    fn versioned_exe_relocation_recovers_icon_and_ms_settings_has_visible_icon() {
        let dir = tempfile::tempdir().expect("create tempdir");
        let root = dir.path().join("DemoMusic");
        let upgraded = root.join("DemoMusic2.0.1");
        std::fs::create_dir_all(&upgraded).expect("create upgraded dir");
        let new_exe = upgraded.join("DemoMusic.exe");
        std::fs::copy(r"C:\Windows\System32\notepad.exe", &new_exe).expect("copy sample exe");

        let stale_exe = root.join("DemoMusic1.0.0").join("DemoMusic.exe");
        let rep = extract_icon_with_report(&stale_exe.to_string_lossy())
            .expect("stale versioned exe must relocate and extract icon");
        assert!(
            rep.source.starts_with("privateExtract") || rep.source == "extractIconEx",
            "expected relocated exe resource icon, got {}",
            rep.source
        );
        assert!(has_visible_pixels(&rep.bitmap));

        let settings_rep = extract_icon_with_report("ms-settings:")
            .expect("ms-settings: should resolve a real settings icon");
        assert!(settings_rep.source.starts_with("uri.ms-settings:"));
        assert!(has_visible_pixels(&settings_rep.bitmap));

        // 模拟失效的「QQ音乐 2.lnk」（磁盘不存在）通过开始菜单定位恢复高清图标
        let missing_qq_lnk = r"C:\NonExistentOneRingDesktop\QQ音乐 2.lnk";
        if let Some(relocated) = relocate_missing_shortcut_path(missing_qq_lnk) {
            let qq_rep = extract_icon_with_report(missing_qq_lnk)
                .expect("relocated QQ shortcut must yield a real icon");
            assert!(qq_rep.source.starts_with("lnk."));
            assert!(has_visible_pixels(&qq_rep.bitmap));
            assert!(std::path::Path::new(&relocated).exists());
        }
    }
}
