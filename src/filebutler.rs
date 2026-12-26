use crate::launcher::{expand_env_vars, resolve_shortcut_cached, shell_open};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Instant, UNIX_EPOCH};
use windows::core::{w, HSTRING, PCSTR, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_MORE_DATA, ERROR_SUCCESS, GENERIC_READ, HANDLE, WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, GetFileSizeEx, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_READ,
    MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READONLY,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY, REG_EXPAND_SZ, REG_SAM_FLAGS,
    REG_SZ, REG_VALUE_TYPE,
};

const SQLITE_OK: c_int = 0;
const SQLITE_INTERRUPT: c_int = 9;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const SQLITE_OPEN_READONLY: c_int = 0x0000_0001;
const SQLITE_OPEN_URI: c_int = 0x0000_0040;
const SQLITE_TRANSIENT: isize = -1;

/// FTS5 候选截断上限：避免极宽泛 3 字符关键词（如 `exe`）扫描全表排序导致卡顿。
const FTS_CANDIDATE_CAP: i64 = 2500;
/// 1–2 字符短词降级候选上限：按 `mtime DESC` 索引倒序收集近期匹配项，避免百万行全表排序卡顿。
const SHORT_CANDIDATE_CAP: i64 = 120;

type FnSqlite3OpenV2 = unsafe extern "C" fn(
    filename: *const c_char,
    pp_db: *mut *mut c_void,
    flags: c_int,
    z_vfs: *const c_char,
) -> c_int;
type FnSqlite3Close = unsafe extern "C" fn(db: *mut c_void) -> c_int;
type FnSqlite3Exec = unsafe extern "C" fn(
    db: *mut c_void,
    sql: *const c_char,
    cb: *const c_void,
    arg: *mut c_void,
    errmsg: *mut *mut c_char,
) -> c_int;
type FnSqlite3Free = unsafe extern "C" fn(ptr: *mut c_void);
type FnSqlite3PrepareV2 = unsafe extern "C" fn(
    db: *mut c_void,
    z_sql: *const c_char,
    n_byte: c_int,
    pp_stmt: *mut *mut c_void,
    pz_tail: *mut *const c_char,
) -> c_int;
type FnSqlite3BindText = unsafe extern "C" fn(
    stmt: *mut c_void,
    idx: c_int,
    text: *const c_char,
    n: c_int,
    destructor: isize,
) -> c_int;
type FnSqlite3BindInt64 = unsafe extern "C" fn(stmt: *mut c_void, idx: c_int, val: i64) -> c_int;
type FnSqlite3Step = unsafe extern "C" fn(stmt: *mut c_void) -> c_int;
type FnSqlite3Finalize = unsafe extern "C" fn(stmt: *mut c_void) -> c_int;
type FnSqlite3ColumnText = unsafe extern "C" fn(stmt: *mut c_void, col: c_int) -> *const u8;
type FnSqlite3ColumnBytes = unsafe extern "C" fn(stmt: *mut c_void, col: c_int) -> c_int;
type FnSqlite3ColumnInt64 = unsafe extern "C" fn(stmt: *mut c_void, col: c_int) -> i64;
type FnSqlite3ColumnDouble = unsafe extern "C" fn(stmt: *mut c_void, col: c_int) -> f64;
type FnSqlite3Errmsg = unsafe extern "C" fn(db: *mut c_void) -> *const c_char;
type FnSqlite3Interrupt = unsafe extern "C" fn(db: *mut c_void);

struct SqliteApi {
    open_v2: FnSqlite3OpenV2,
    close: FnSqlite3Close,
    exec: FnSqlite3Exec,
    free: FnSqlite3Free,
    prepare_v2: FnSqlite3PrepareV2,
    bind_text: FnSqlite3BindText,
    bind_int64: FnSqlite3BindInt64,
    step: FnSqlite3Step,
    finalize: FnSqlite3Finalize,
    column_text: FnSqlite3ColumnText,
    column_bytes: FnSqlite3ColumnBytes,
    column_int64: FnSqlite3ColumnInt64,
    column_double: FnSqlite3ColumnDouble,
    errmsg: FnSqlite3Errmsg,
    interrupt: Option<FnSqlite3Interrupt>,
}

// 函数指针表在进程生命周期内只读不变，可安全跨线程共享。
unsafe impl Send for SqliteApi {}
unsafe impl Sync for SqliteApi {}

fn load_symbol<T: Copy>(
    hmod: windows::Win32::Foundation::HMODULE,
    name: &'static [u8],
) -> Result<T, String> {
    unsafe {
        let proc = GetProcAddress(hmod, PCSTR(name.as_ptr()));
        match proc {
            Some(f) => Ok(std::mem::transmute_copy(&f)),
            None => {
                let sym = std::str::from_utf8(&name[..name.len().saturating_sub(1)])
                    .unwrap_or("unknown");
                Err(format!("winsqlite3.dll 缺少导出符号 {sym}"))
            }
        }
    }
}

fn sqlite_api() -> Result<&'static SqliteApi, String> {
    static API: OnceLock<Result<SqliteApi, String>> = OnceLock::new();
    match API.get_or_init(|| unsafe {
        let hmod = LoadLibraryW(w!("winsqlite3.dll")).map_err(|_| {
            "系统未找到 winsqlite3.dll，无法启用只读文件检索（需 Windows 10/11 原生组件）"
                .to_string()
        })?;

        let close = load_symbol::<FnSqlite3Close>(hmod, b"sqlite3_close_v2\0")
            .or_else(|_| load_symbol::<FnSqlite3Close>(hmod, b"sqlite3_close\0"))?;

        Ok(SqliteApi {
            open_v2: load_symbol(hmod, b"sqlite3_open_v2\0")?,
            close,
            exec: load_symbol(hmod, b"sqlite3_exec\0")?,
            free: load_symbol(hmod, b"sqlite3_free\0")?,
            prepare_v2: load_symbol(hmod, b"sqlite3_prepare_v2\0")?,
            bind_text: load_symbol(hmod, b"sqlite3_bind_text\0")?,
            bind_int64: load_symbol(hmod, b"sqlite3_bind_int64\0")?,
            step: load_symbol(hmod, b"sqlite3_step\0")?,
            finalize: load_symbol(hmod, b"sqlite3_finalize\0")?,
            column_text: load_symbol(hmod, b"sqlite3_column_text\0")?,
            column_bytes: load_symbol(hmod, b"sqlite3_column_bytes\0")?,
            column_int64: load_symbol(hmod, b"sqlite3_column_int64\0")?,
            column_double: load_symbol(hmod, b"sqlite3_column_double\0")?,
            errmsg: load_symbol(hmod, b"sqlite3_errmsg\0")?,
            interrupt: load_symbol(hmod, b"sqlite3_interrupt\0").ok(),
        })
    }) {
        Ok(api) => Ok(api),
        Err(e) => Err(e.clone()),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchResultItem {
    pub path: String,
    pub name: String,
    pub ext: String,
    pub category: String,
    pub size: i64,
    pub mtime: f64,
    pub parent_name: String,
}

#[derive(Debug, Clone)]
pub struct SearchResponse {
    pub items: Vec<SearchResultItem>,
    pub elapsed_ms: f64,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FileButlerStatusSummary {
    pub data_dir: PathBuf,
    pub exe_path: Option<PathBuf>,
    pub db_exists: bool,
    pub indexed_count: u64,
    pub error: Option<String>,
}

fn default_appdata_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(|p| PathBuf::from(p).join("AppData").join("Roaming"))
        })
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 解析 FileButler 数据目录：
/// 1. 用户自定义 `custom_data_dir`（若误选了 `catalog.db` 文件本身则自动取其父目录）；
/// 2. `%APPDATA%\FileButler\datadir.txt`（去 BOM 与首尾空白）；
/// 3. 默认 `%APPDATA%\FileButler`。
pub fn resolve_data_dir_with_appdata(
    custom_data_dir: Option<&str>,
    appdata_dir: &Path,
) -> PathBuf {
    if let Some(raw) = custom_data_dir {
        let trimmed = expand_env_vars(raw.trim().trim_matches('"'));
        if !trimmed.trim().is_empty() {
            let p = PathBuf::from(trimmed.trim());
            if p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("catalog.db"))
            {
                if let Some(parent) = p.parent() {
                    return parent.to_path_buf();
                }
            }
            return p;
        }
    }

    let fb_appdata = appdata_dir.join("FileButler");
    let datadir_txt = fb_appdata.join("datadir.txt");
    if let Ok(content) = fs::read_to_string(&datadir_txt) {
        let cleaned = content.trim_start_matches('\u{feff}').trim();
        if !cleaned.is_empty() {
            let expanded = expand_env_vars(cleaned.trim_matches('"'));
            if !expanded.trim().is_empty() {
                return PathBuf::from(expanded.trim());
            }
        }
    }

    fb_appdata
}

pub fn resolve_data_dir(custom_data_dir: Option<&str>) -> PathBuf {
    resolve_data_dir_with_appdata(custom_data_dir, &default_appdata_dir())
}

pub fn resolve_catalog_db_path(custom_data_dir: Option<&str>) -> PathBuf {
    resolve_data_dir(custom_data_dir).join("catalog.db")
}

/// 解析 FileButler 紧凑列式内存快照路径（`catalog_mem.bin`）。
#[allow(dead_code)]
pub fn resolve_mem_snapshot_path(custom_data_dir: Option<&str>) -> PathBuf {
    resolve_data_dir(custom_data_dir).join("catalog_mem.bin")
}

/// 根据 `catalog.db` 路径推导同级 `catalog_mem.bin` 路径。
pub fn mem_snapshot_path_for_db(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .map(|p| p.join("catalog_mem.bin"))
        .unwrap_or_else(|| PathBuf::from("catalog_mem.bin"))
}

/// 读取文件轻量指纹 `(mtime_nanos, size)`，供热缓存检测快照更新。
pub fn file_fingerprint(path: &Path) -> Option<(u64, u64)> {
    let meta = fs::metadata(path).ok()?;
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    Some((mtime_nanos, meta.len()))
}

/// 剥离 `DisplayIcon` 末尾的 `,0` / `,-101` 等数字图标索引（保留路径内部含逗号的目录名）。
fn strip_icon_index(s: &str) -> &str {
    if let Some(comma) = s.rfind(',') {
        let tail = s[comma + 1..].trim();
        let digits = tail.strip_prefix('-').unwrap_or(tail);
        if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
            return s[..comma].trim();
        }
    }
    s
}

fn has_known_file_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "exe" | "bat" | "cmd" | "msi" | "dll" | "ico"
            )
        })
}

fn find_exe_candidate_end(input: &str) -> Option<usize> {
    let lower = input.to_ascii_lowercase();
    let mut candidates = Vec::new();
    let mut search_from = 0usize;
    while let Some(rel) = lower[search_from..].find(".exe") {
        let end = search_from + rel + 4;
        let at_boundary = lower[end..]
            .chars()
            .next()
            .map_or(true, |c| c.is_whitespace() || c == '/');
        if at_boundary {
            candidates.push(end);
        }
        search_from = end;
    }
    if candidates.len() <= 1 {
        return candidates.into_iter().next();
    }
    candidates
        .iter()
        .copied()
        .find(|&end| Path::new(input[..end].trim()).is_file())
        .or_else(|| candidates.into_iter().next())
}

fn strip_nt_device_prefix(s: &str) -> &str {
    s.strip_prefix(r"\??\").unwrap_or(s)
}

/// 从 `DisplayIcon` 注册表值提取可执行文件路径（剥离双引号、图标索引并展开环境变量）。
pub fn extract_exe_from_display_icon(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim().trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return None;
    }
    let inner = if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"').unwrap_or(rest.len());
        strip_icon_index(rest[..end].trim())
    } else {
        strip_icon_index(trimmed)
    };
    let expanded = expand_env_vars(inner.trim().trim_matches('"'));
    let after_expand = expanded.trim().trim_matches('"').trim();
    let cleaned = strip_icon_index(after_expand).trim().trim_matches('"').trim();
    if cleaned.is_empty() {
        return None;
    }
    Some(PathBuf::from(cleaned))
}

/// 从命令行注册表值（如 `ImagePath`、`UninstallString`）提取可执行文件所在目录。
pub fn extract_dir_from_command_line(raw: &str) -> Option<PathBuf> {
    let trimmed = strip_nt_device_prefix(raw.trim().trim_start_matches('\u{feff}').trim()).trim();
    if trimmed.is_empty() {
        return None;
    }
    let exe_part = if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"').unwrap_or(rest.len());
        strip_icon_index(rest[..end].trim()).to_string()
    } else {
        let expanded = expand_env_vars(trimmed);
        let expanded = strip_nt_device_prefix(expanded.trim()).trim();
        let no_idx = strip_icon_index(expanded);
        if let Some(end) = find_exe_candidate_end(no_idx) {
            no_idx[..end].trim().to_string()
        } else {
            no_idx
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim()
                .to_string()
        }
    };
    let expanded_exe = expand_env_vars(exe_part.trim().trim_matches('"'));
    let cleaned = strip_nt_device_prefix(expanded_exe.trim().trim_matches('"').trim()).trim();
    if cleaned.is_empty() {
        return None;
    }
    let path = Path::new(cleaned);
    if has_known_file_extension(path) || path.is_file() {
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
    } else {
        Some(path.to_path_buf())
    }
}

/// 从 `InstallLocation` 等注册表值提取目录路径（保留含空格的无引号目录，兼容带 `,0` 或 `.exe` 的值）。
pub fn extract_dir_from_registry_value(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim().trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('"') {
        return extract_dir_from_command_line(trimmed);
    }
    let expanded = expand_env_vars(trimmed);
    let expanded_trimmed = expanded.trim();
    if expanded_trimmed.is_empty() {
        return None;
    }
    if Path::new(expanded_trimmed).is_dir() {
        return Some(PathBuf::from(expanded_trimmed));
    }
    let no_idx = strip_icon_index(expanded_trimmed).trim();
    if no_idx.is_empty() {
        return None;
    }
    if find_exe_candidate_end(no_idx).is_some() {
        return extract_dir_from_command_line(no_idx);
    }
    let path = Path::new(no_idx);
    if has_known_file_extension(path) || path.is_file() {
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
    } else {
        Some(path.to_path_buf())
    }
}

struct RegKeyGuard(HKEY);

impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn reg_open_readonly(root: HKEY, subkey: &str, extra_flags: u32) -> Option<RegKeyGuard> {
    let subkey_w = HSTRING::from(subkey);
    let mut hkey = HKEY::default();
    let sam = REG_SAM_FLAGS(KEY_READ.0 | extra_flags);
    let rc: WIN32_ERROR = unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR(subkey_w.as_ptr()),
            0,
            sam,
            &mut hkey,
        )
    };
    if rc == ERROR_SUCCESS && !hkey.is_invalid() {
        Some(RegKeyGuard(hkey))
    } else {
        None
    }
}

fn reg_query_string(hkey: HKEY, value_name: &str) -> Option<String> {
    const MAX_REG_STRING_BYTES: u32 = 64 * 1024;
    let name_w = HSTRING::from(value_name);
    let mut reg_type = REG_VALUE_TYPE::default();
    let mut cb_data: u32 = 0;
    let rc1 = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut reg_type),
            None,
            Some(&mut cb_data),
        )
    };
    if rc1 != ERROR_SUCCESS
        || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ)
        || cb_data == 0
        || cb_data > MAX_REG_STRING_BYTES
    {
        return None;
    }

    let u16_len = (cb_data as usize + 1) / 2;
    let mut buf = vec![0u16; u16_len];
    let mut cb_actual = (buf.len() * 2) as u32;
    let rc2 = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut reg_type),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut cb_actual),
        )
    };
    if rc2 != ERROR_SUCCESS || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ) {
        return None;
    }
    let valid_units = ((cb_actual as usize) / 2).min(buf.len());
    let slice = &buf[..valid_units];
    let nul_pos = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    let raw = String::from_utf16_lossy(&slice[..nul_pos]);
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if reg_type == REG_EXPAND_SZ {
        Some(expand_env_vars(trimmed))
    } else {
        Some(trimmed.to_string())
    }
}

fn reg_enum_subkeys(hkey: HKEY) -> Vec<String> {
    let mut result = Vec::new();
    let mut index: u32 = 0;
    let mut buf = vec![0u16; 512];
    loop {
        let mut name_len = buf.len() as u32;
        let rc = unsafe {
            RegEnumKeyExW(
                hkey,
                index,
                PWSTR(buf.as_mut_ptr()),
                &mut name_len,
                None,
                PWSTR::null(),
                None,
                None,
            )
        };
        if rc == ERROR_MORE_DATA {
            if buf.len() < 4096 {
                buf.resize(buf.len() * 2, 0);
                continue;
            }
            index = index.saturating_add(1);
            continue;
        }
        if rc != ERROR_SUCCESS {
            break;
        }
        let len = (name_len as usize).min(buf.len());
        result.push(String::from_utf16_lossy(&buf[..len]));
        index = index.saturating_add(1);
    }
    result
}

fn push_unique_candidate(out: &mut Vec<PathBuf>, seen: &mut std::collections::HashSet<String>, path: PathBuf) {
    let key = path.to_string_lossy().replace('/', "\\").to_lowercase();
    if seen.insert(key) {
        out.push(path);
    }
}

fn is_filebutler_exe_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("FileButler.exe"))
}

/// 链路 1：只读扫描 HKCU/HKLM/WOW6432Node 卸载注册表匹配 `DisplayName` 含 `FileButler` 的子键。
fn probe_filebutler_from_uninstall_registry() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let roots = [
        (
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
            0u32,
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
            KEY_WOW64_64KEY.0,
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
            KEY_WOW64_32KEY.0,
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
            0u32,
        ),
    ];

    for (hive, base_path, flags) in roots {
        let Some(base_key) = reg_open_readonly(hive, base_path, flags) else {
            continue;
        };
        for sub_name in reg_enum_subkeys(base_key.0) {
            let Some(sub_key) = reg_open_readonly(base_key.0, &sub_name, flags) else {
                continue;
            };
            let Some(display_name) = reg_query_string(sub_key.0, "DisplayName") else {
                continue;
            };
            if !display_name.to_lowercase().contains("filebutler") {
                continue;
            }
            if let Some(install_loc) = reg_query_string(sub_key.0, "InstallLocation") {
                if let Some(dir) = extract_dir_from_registry_value(&install_loc) {
                    push_unique_candidate(&mut candidates, &mut seen, dir.join("FileButler.exe"));
                }
            }
            if let Some(display_icon) = reg_query_string(sub_key.0, "DisplayIcon") {
                if let Some(icon_exe) = extract_exe_from_display_icon(&display_icon) {
                    if is_filebutler_exe_path(&icon_exe) {
                        push_unique_candidate(&mut candidates, &mut seen, icon_exe.clone());
                    }
                    if let Some(parent) = icon_exe.parent().filter(|p| !p.as_os_str().is_empty())
                    {
                        push_unique_candidate(
                            &mut candidates,
                            &mut seen,
                            parent.join("FileButler.exe"),
                        );
                    }
                }
            }
            if let Some(uninstall_cmd) = reg_query_string(sub_key.0, "UninstallString") {
                if let Some(dir) = extract_dir_from_command_line(&uninstall_cmd) {
                    push_unique_candidate(&mut candidates, &mut seen, dir.join("FileButler.exe"));
                }
            }
        }
    }
    candidates
}

/// 链路 2：只读读取 `HKLM\SYSTEM\CurrentControlSet\Services\FileButlerUsnSvc` 的 `ImagePath` 定位安装目录。
fn probe_filebutler_from_usn_service() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let Some(svc_key) = reg_open_readonly(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Services\FileButlerUsnSvc",
        0,
    ) else {
        return candidates;
    };
    if let Some(image_path) = reg_query_string(svc_key.0, "ImagePath") {
        if let Some(dir) = extract_dir_from_command_line(&image_path) {
            candidates.push(dir.join("FileButler.exe"));
        }
    }
    candidates
}

/// 链路 3：扫描用户与系统开始菜单 `Programs` 目录（含一层子目录）下含 `FileButler` 的 `.lnk` 快捷方式。
fn probe_filebutler_from_start_menu() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let mut menu_roots = Vec::new();
    for env_key in ["APPDATA", "PROGRAMDATA"] {
        if let Some(base) = std::env::var_os(env_key) {
            menu_roots.push(
                PathBuf::from(base)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
            );
        }
    }

    let mut lnk_files = Vec::new();
    for root in menu_roots {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_file() {
                if is_matching_filebutler_lnk(&path) {
                    lnk_files.push(path);
                }
            } else if meta.is_dir() {
                let Ok(sub_entries) = fs::read_dir(&path) else {
                    continue;
                };
                for sub in sub_entries.flatten() {
                    let sub_path = sub.path();
                    if sub.metadata().is_ok_and(|m| m.is_file())
                        && is_matching_filebutler_lnk(&sub_path)
                    {
                        lnk_files.push(sub_path);
                    }
                }
            }
        }
    }

    for lnk in lnk_files {
        if let Some(resolved) = resolve_shortcut_cached(&lnk.to_string_lossy()) {
            let expanded = expand_env_vars(resolved.target_path.trim().trim_matches('"'));
            let cleaned = expanded.trim();
            if !cleaned.is_empty() {
                let target = PathBuf::from(cleaned);
                if is_filebutler_exe_path(&target) {
                    candidates.push(target);
                }
            }
        }
    }
    candidates
}

fn is_matching_filebutler_lnk(path: &Path) -> bool {
    let is_lnk = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
    let name_matches = path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_lowercase().contains("filebutler"));
    is_lnk && name_matches
}

/// 探测 `FileButler.exe` 主程序路径：
/// 优先用户配置，其次标准安装目录与数据目录邻近位置，最后只读探测卸载注册表、USN 服务与开始菜单快捷方式。
pub fn resolve_filebutler_exe(
    custom_exe_path: Option<&str>,
    custom_data_dir: Option<&str>,
) -> Option<PathBuf> {
    if let Some(raw) = custom_exe_path {
        let expanded = expand_env_vars(raw.trim().trim_matches('"'));
        if !expanded.trim().is_empty() {
            let p = PathBuf::from(expanded.trim());
            if p.is_file() {
                return Some(p);
            }
        }
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    for env_key in ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)", "APPDATA"] {
        if let Some(base) = std::env::var_os(env_key) {
            candidates.push(PathBuf::from(base).join("FileButler").join("FileButler.exe"));
        }
    }

    let data_dir = resolve_data_dir(custom_data_dir);
    candidates.push(data_dir.join("FileButler.exe"));
    if let Some(parent) = data_dir.parent() {
        candidates.push(parent.join("FileButler.exe"));
    }

    if let Some(found) = candidates.into_iter().find(|p| p.is_file()) {
        return Some(found);
    }

    if let Some(found) = probe_filebutler_from_uninstall_registry()
        .into_iter()
        .find(|p| p.is_file())
    {
        return Some(found);
    }

    if let Some(found) = probe_filebutler_from_usn_service()
        .into_iter()
        .find(|p| p.is_file())
    {
        return Some(found);
    }

    probe_filebutler_from_start_menu()
        .into_iter()
        .find(|p| p.is_file())
}

/// 将 Windows 本地路径转换为严格只读 SQLite URI（`file:///...?mode=ro`）。
pub fn path_to_readonly_sqlite_uri(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let mut encoded = String::with_capacity(raw.len() + 24);
    if let Some(unc_rest) = raw.strip_prefix("//") {
        encoded.push_str("file://");
        percent_encode_uri_path(unc_rest, &mut encoded);
    } else if raw.starts_with('/') {
        encoded.push_str("file://");
        percent_encode_uri_path(&raw, &mut encoded);
    } else {
        encoded.push_str("file:///");
        percent_encode_uri_path(&raw, &mut encoded);
    }
    encoded.push_str("?mode=ro");
    encoded
}

fn percent_encode_uri_path(input: &str, out: &mut String) {
    for ch in input.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '?' => out.push_str("%3F"),
            '#' => out.push_str("%23"),
            _ => out.push(ch),
        }
    }
}

/// 转义 SQLite `LIKE` 通配符（配合 `ESCAPE '\'`）。
pub fn escape_like_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '%' => out.push_str(r"\%"),
            '_' => out.push_str(r"\_"),
            _ => out.push(ch),
        }
    }
    out
}

/// 将单个关键词转义为安全的 FTS5 trigram 短语字面量（包裹双引号，内部双引号双写）。
pub fn escape_fts5_token(token: &str) -> String {
    let mut out = String::with_capacity(token.len() + 4);
    out.push('"');
    for ch in token.chars() {
        if ch == '"' {
            out.push_str("\"\"");
        } else {
            out.push(ch);
        }
    }
    out.push('"');
    out
}

/// 将用户输入拆分为 FTS5 trigram 查询表达式（>=3 字符 token）与短词 LIKE 过滤条件（1-2 字符 token）。
pub fn split_query_tokens(raw: &str) -> (Option<String>, Vec<String>) {
    let mut fts_terms = Vec::new();
    let mut short_terms = Vec::new();
    for tok in raw.split_whitespace() {
        if tok.is_empty() {
            continue;
        }
        if tok.chars().count() >= 3 {
            fts_terms.push(escape_fts5_token(tok));
        } else {
            short_terms.push(tok.to_lowercase());
        }
    }
    let fts_expr = if fts_terms.is_empty() {
        None
    } else {
        Some(fts_terms.join(" "))
    };
    (fts_expr, short_terms)
}

/// 仅用于在外部锁保护下调用 `sqlite3_interrupt` 的轻量句柄。
/// 调用方必须保证在对应的 `ReadOnlyCatalog` 被 drop 之前先注销该句柄。
#[derive(Clone, Copy)]
pub struct CatalogInterruptHandle {
    db: *mut c_void,
    interrupt_fn: FnSqlite3Interrupt,
}

unsafe impl Send for CatalogInterruptHandle {}

impl CatalogInterruptHandle {
    pub fn interrupt(self) {
        if !self.db.is_null() {
            unsafe {
                (self.interrupt_fn)(self.db);
            }
        }
    }
}

/// 严格只读的 `catalog.db` 连接封装（仅由单一后台检索线程独占持有）。
pub struct ReadOnlyCatalog {
    api: &'static SqliteApi,
    db: *mut c_void,
}

// 仅在单线程独占移动（Move）场景下使用，不实现 Sync。
unsafe impl Send for ReadOnlyCatalog {}

impl Drop for ReadOnlyCatalog {
    fn drop(&mut self) {
        if !self.db.is_null() {
            unsafe {
                let _ = (self.api.close)(self.db);
            }
            self.db = ptr::null_mut();
        }
    }
}

struct StmtGuard {
    api: &'static SqliteApi,
    stmt: *mut c_void,
}

impl Drop for StmtGuard {
    fn drop(&mut self) {
        if !self.stmt.is_null() {
            unsafe {
                let _ = (self.api.finalize)(self.stmt);
            }
            self.stmt = ptr::null_mut();
        }
    }
}

impl ReadOnlyCatalog {
    pub fn open_readonly(db_path: &Path) -> Result<Self, String> {
        let api = sqlite_api()?;
        if !db_path.is_file() {
            return Err(format!("未找到 FileButler 索引库：{}", db_path.display()));
        }

        let uri = path_to_readonly_sqlite_uri(db_path);
        let c_uri = CString::new(uri).map_err(|_| "索引库路径包含非法空字符".to_string())?;
        let mut db: *mut c_void = ptr::null_mut();

        let rc = unsafe {
            (api.open_v2)(
                c_uri.as_ptr(),
                &mut db,
                SQLITE_OPEN_READONLY | SQLITE_OPEN_URI,
                ptr::null(),
            )
        };
        if rc != SQLITE_OK || db.is_null() {
            let err = if !db.is_null() {
                let msg = read_sqlite_errmsg(api, db);
                unsafe {
                    let _ = (api.close)(db);
                }
                msg
            } else {
                format!("错误码 {rc}")
            };
            return Err(format!("只读打开索引库失败：{err}"));
        }

        let catalog = Self { api, db };
        catalog.exec_pragma(
            "PRAGMA query_only = ON; PRAGMA busy_timeout = 200; PRAGMA cache_size = -1024; PRAGMA mmap_size = 0;",
        )?;
        Ok(catalog)
    }

    pub fn interrupt_handle(&self) -> Option<CatalogInterruptHandle> {
        self.api.interrupt.map(|interrupt_fn| CatalogInterruptHandle {
            db: self.db,
            interrupt_fn,
        })
    }

    fn exec_pragma(&self, sql: &str) -> Result<(), String> {
        let c_sql = CString::new(sql).map_err(|_| "PRAGMA 语句包含空字符".to_string())?;
        let mut errmsg: *mut c_char = ptr::null_mut();
        let rc = unsafe {
            (self.api.exec)(
                self.db,
                c_sql.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
                &mut errmsg,
            )
        };
        if rc != SQLITE_OK {
            let msg = if !errmsg.is_null() {
                let s = unsafe { CStr::from_ptr(errmsg).to_string_lossy().into_owned() };
                unsafe { (self.api.free)(errmsg as *mut c_void) };
                s
            } else {
                read_sqlite_errmsg(self.api, self.db)
            };
            return Err(format!("初始化只读连接失败：{msg}"));
        }
        Ok(())
    }

    fn prepare(&self, sql: &str) -> Result<StmtGuard, String> {
        let c_sql = CString::new(sql).map_err(|_| "SQL 语句包含非法空字符".to_string())?;
        let mut stmt: *mut c_void = ptr::null_mut();
        let rc = unsafe {
            (self.api.prepare_v2)(self.db, c_sql.as_ptr(), -1, &mut stmt, ptr::null_mut())
        };
        if rc != SQLITE_OK || stmt.is_null() {
            return Err(format!(
                "预处理检索语句失败：{}",
                read_sqlite_errmsg(self.api, self.db)
            ));
        }
        Ok(StmtGuard {
            api: self.api,
            stmt,
        })
    }

    pub fn count_indexed_files(&self) -> Result<u64, String> {
        let guard = self.prepare("SELECT COUNT(*) FROM file_index")?;
        let rc = unsafe { (self.api.step)(guard.stmt) };
        if rc == SQLITE_ROW {
            let count = unsafe { (self.api.column_int64)(guard.stmt, 0) };
            Ok(count.max(0) as u64)
        } else {
            Err(format!(
                "读取索引文件总数失败：{}",
                read_sqlite_errmsg(self.api, self.db)
            ))
        }
    }

    /// 执行分层只读文件检索：
    /// - 存在 >= 3 字符词元时走 `file_fts` trigram FTS5 关联 `file_index`；
    /// - 1–2 字符短词降级走 `file_index` 的 `name LIKE` / `pinyin_ini LIKE` 限量检索。
    pub fn search(&self, raw_query: &str, max_results: usize) -> Result<SearchResponse, String> {
        let t0 = Instant::now();
        let trimmed = raw_query.trim();
        let limit = max_results.clamp(1, 50) as i64;
        if trimmed.is_empty() {
            return Ok(SearchResponse {
                items: Vec::new(),
                elapsed_ms: 0.0,
                error: None,
            });
        }

        let (fts_expr, short_terms) = split_query_tokens(trimmed);
        let lower_full = trimmed.to_lowercase();
        let escaped_full = escape_like_literal(&lower_full);
        let prefix_pat = format!("{escaped_full}%");
        let contains_pat = format!("%{escaped_full}%");

        let mut sql = String::new();
        let mut text_binds: Vec<String> = Vec::new();

        if let Some(fts_q) = fts_expr {
            // 先在 FTS5 中限量取候选，避免极高频 3 字符词拖慢排序
            sql.push_str(
                "SELECT fi.path, COALESCE(fi.name, ''), COALESCE(fi.ext, ''), \
                 COALESCE(fi.category, ''), COALESCE(fi.size, 0), COALESCE(fi.mtime, 0.0), \
                 COALESCE(fi.parent_name, '') \
                 FROM (SELECT rowid FROM file_fts WHERE file_fts MATCH ?1 LIMIT ?2) cand \
                 JOIN file_index fi ON fi.id = cand.rowid \
                 WHERE 1=1",
            );
            // 参数占位：?1 = fts_q, ?2 = FTS_CANDIDATE_CAP
            let mut next_param = 3i32;
            for st in &short_terms {
                let pat = format!("%{}%", escape_like_literal(st));
                sql.push_str(&format!(
                    " AND (LOWER(COALESCE(fi.name, '')) LIKE ?{next_param} ESCAPE '\\' \
                     OR LOWER(COALESCE(fi.parent_name, '')) LIKE ?{next_param} ESCAPE '\\' \
                     OR LOWER(COALESCE(fi.pinyin_ini, '')) LIKE ?{next_param} ESCAPE '\\')"
                ));
                text_binds.push(pat);
                next_param += 1;
            }
            let p_exact = next_param;
            let p_prefix = next_param + 1;
            let p_contains = next_param + 2;
            let p_limit = next_param + 3;
            sql.push_str(&format!(
                " ORDER BY CASE \
                 WHEN LOWER(COALESCE(fi.name, '')) = ?{p_exact} THEN 0 \
                 WHEN LOWER(COALESCE(fi.name, '')) LIKE ?{p_prefix} ESCAPE '\\' THEN 1 \
                 WHEN LOWER(COALESCE(fi.name, '')) LIKE ?{p_contains} ESCAPE '\\' THEN 2 \
                 ELSE 3 END ASC, COALESCE(fi.mtime, 0.0) DESC LIMIT ?{p_limit}"
            ));

            let guard = self.prepare(&sql)?;
            bind_text(self.api, guard.stmt, 1, &fts_q)?;
            bind_int64(self.api, guard.stmt, 2, FTS_CANDIDATE_CAP)?;
            for (i, pat) in text_binds.iter().enumerate() {
                bind_text(self.api, guard.stmt, 3 + i as c_int, pat)?;
            }
            bind_text(self.api, guard.stmt, p_exact, &lower_full)?;
            bind_text(self.api, guard.stmt, p_prefix, &prefix_pat)?;
            bind_text(self.api, guard.stmt, p_contains, &contains_pat)?;
            bind_int64(self.api, guard.stmt, p_limit, limit)?;

            let items = collect_rows(self.api, guard.stmt)?;
            return Ok(SearchResponse {
                items,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                error: None,
            });
        }

        // 1–2 字符短词降级路径：先按 mtime DESC 限量收集候选，再对外层做精确/前缀/包含排序
        sql.push_str(
            "SELECT path, name, ext, category, size, mtime, parent_name FROM (\
             SELECT fi.path, COALESCE(fi.name, '') AS name, COALESCE(fi.ext, '') AS ext, \
             COALESCE(fi.category, '') AS category, COALESCE(fi.size, 0) AS size, \
             COALESCE(fi.mtime, 0.0) AS mtime, COALESCE(fi.parent_name, '') AS parent_name \
             FROM file_index fi WHERE 1=1",
        );
        let mut next_param = 1i32;
        for st in &short_terms {
            let pat = format!("%{}%", escape_like_literal(st));
            sql.push_str(&format!(
                " AND (LOWER(COALESCE(fi.name, '')) LIKE ?{next_param} ESCAPE '\\' \
                 OR LOWER(COALESCE(fi.pinyin_ini, '')) LIKE ?{next_param} ESCAPE '\\')"
            ));
            text_binds.push(pat);
            next_param += 1;
        }
        let p_cand_cap = next_param;
        let p_exact = next_param + 1;
        let p_prefix = next_param + 2;
        let p_contains = next_param + 3;
        let p_limit = next_param + 4;
        sql.push_str(&format!(
            " ORDER BY fi.mtime DESC LIMIT ?{p_cand_cap}\
             ) ORDER BY CASE \
             WHEN LOWER(name) = ?{p_exact} THEN 0 \
             WHEN LOWER(name) LIKE ?{p_prefix} ESCAPE '\\' THEN 1 \
             WHEN LOWER(name) LIKE ?{p_contains} ESCAPE '\\' THEN 2 \
             ELSE 3 END ASC, mtime DESC LIMIT ?{p_limit}"
        ));

        let guard = self.prepare(&sql)?;
        for (i, pat) in text_binds.iter().enumerate() {
            bind_text(self.api, guard.stmt, 1 + i as c_int, pat)?;
        }
        bind_int64(self.api, guard.stmt, p_cand_cap, SHORT_CANDIDATE_CAP)?;
        bind_text(self.api, guard.stmt, p_exact, &lower_full)?;
        bind_text(self.api, guard.stmt, p_prefix, &prefix_pat)?;
        bind_text(self.api, guard.stmt, p_contains, &contains_pat)?;
        bind_int64(self.api, guard.stmt, p_limit, limit)?;

        let items = collect_rows(self.api, guard.stmt)?;
        Ok(SearchResponse {
            items,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            error: None,
        })
    }
}

// ---------------------------------------------------------------------------
// FileButler `catalog_mem.bin` (FBMEM002 v1) 零拷贝只读 mmap 极速检索
// ---------------------------------------------------------------------------

const MEM_SNAPSHOT_MAGIC: &[u8; 8] = b"FBMEM002";
const MEM_SNAPSHOT_VERSION: u32 = 1;
const MEM_HEADER_LEN: usize = 28;
const MEM_TRAILER_LEN: usize = 4;
const MEM_MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MEM_FLAG_ALIVE: u8 = 1 << 0;
const MEM_CANDIDATE_CAP: usize = 2000;

struct ReadOnlyFileMap {
    file: HANDLE,
    mapping: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
}

// 仅在单一检索线程独占持有只读共享文件映射句柄，可安全跨线程转移所有权。
unsafe impl Send for ReadOnlyFileMap {}

impl ReadOnlyFileMap {
    fn open(path: &Path) -> Result<Self, String> {
        let wide = HSTRING::from(path.as_os_str());
        unsafe {
            let file = CreateFileW(
                PCWSTR(wide.as_ptr()),
                GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
            .map_err(|e| format!("打开 catalog_mem.bin 失败: {e}"))?;

            let mut size_i64 = 0i64;
            if let Err(e) = GetFileSizeEx(file, &mut size_i64) {
                let _ = CloseHandle(file);
                return Err(format!("读取 catalog_mem.bin 大小失败: {e}"));
            }
            if size_i64 < (MEM_HEADER_LEN + MEM_TRAILER_LEN) as i64
                || (size_i64 as u64) > MEM_MAX_FILE_BYTES
            {
                let _ = CloseHandle(file);
                return Err(format!("catalog_mem.bin 文件大小异常: {size_i64} 字节"));
            }
            let len = size_i64 as usize;

            let mapping = match CreateFileMappingW(file, None, PAGE_READONLY, 0, 0, None) {
                Ok(h) => h,
                Err(e) => {
                    let _ = CloseHandle(file);
                    return Err(format!("创建只读文件映射失败: {e}"));
                }
            };

            let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, len);
            if view.Value.is_null() {
                let _ = CloseHandle(mapping);
                let _ = CloseHandle(file);
                return Err("映射 catalog_mem.bin 视图失败".to_string());
            }

            Ok(Self {
                file,
                mapping,
                view,
                len,
            })
        }
    }

    #[inline]
    fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.view.Value as *const u8, self.len) }
    }
}

impl Drop for ReadOnlyFileMap {
    fn drop(&mut self) {
        unsafe {
            if !self.view.Value.is_null() {
                let _ = UnmapViewOfFile(self.view);
            }
            if !self.mapping.is_invalid() && !self.mapping.0.is_null() {
                let _ = CloseHandle(self.mapping);
            }
            if !self.file.is_invalid() && !self.file.0.is_null() {
                let _ = CloseHandle(self.file);
            }
        }
    }
}

/// 零拷贝只读 `catalog_mem.bin`（`FBMEM002` v1）映射索引。
/// 共享文件映射不计入进程私有提交内存，2 字符中文百万行全盘扫描仅需 ~10–30 ms。
pub struct MappedMemCatalog {
    map: ReadOnlyFileMap,
    dir_spans: Vec<(u32, u32, u32, u32)>, // (path_off, path_len, name_off, name_len)
    ext_spans: Vec<(u32, u32)>,
    cat_spans: Vec<(u32, u32)>,
    row_count: usize,
    name_arena_off: usize,
    name_arena_len: usize,
    pinyin_arena_off: usize,
    pinyin_arena_len: usize,
    dir_id_off: usize,
    name_span_off: usize,
    pinyin_span_off: usize,
    ext_id_off: usize,
    cat_id_off: usize,
    size_off: usize,
    mtime_off: usize,
    flags_off: usize,
}

#[inline]
fn read_u32_at(bytes: &[u8], off: usize) -> Result<u32, String> {
    let end = off
        .checked_add(4)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| "catalog_mem.bin 读取 u32 越界".to_string())?;
    Ok(u32::from_le_bytes(bytes[off..end].try_into().unwrap()))
}

#[inline]
fn read_u64_at(bytes: &[u8], off: usize) -> Result<u64, String> {
    let end = off
        .checked_add(8)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| "catalog_mem.bin 读取 u64 越界".to_string())?;
    Ok(u64::from_le_bytes(bytes[off..end].try_into().unwrap()))
}

#[inline]
fn skip_len_u32_str(bytes: &[u8], cursor: &mut usize, limit: usize) -> Result<(u32, u32), String> {
    let len = read_u32_at(bytes, *cursor)? as usize;
    let start = cursor
        .checked_add(4)
        .ok_or_else(|| "catalog_mem.bin 字符串偏移溢出".to_string())?;
    let end = start
        .checked_add(len)
        .filter(|&e| e <= limit)
        .ok_or_else(|| "catalog_mem.bin 字符串越界".to_string())?;
    *cursor = end;
    let off_u32 = u32::try_from(start).map_err(|_| "catalog_mem.bin 偏移超出 u32".to_string())?;
    let len_u32 = u32::try_from(len).map_err(|_| "catalog_mem.bin 长度超出 u32".to_string())?;
    Ok((off_u32, len_u32))
}

#[inline]
fn checked_array_end(cursor: usize, count: usize, elem_bytes: usize, limit: usize) -> Result<usize, String> {
    let bytes_len = count
        .checked_mul(elem_bytes)
        .ok_or_else(|| "catalog_mem.bin 列数组长度溢出".to_string())?;
    cursor
        .checked_add(bytes_len)
        .filter(|&e| e <= limit)
        .ok_or_else(|| "catalog_mem.bin 列数组越界".to_string())
}

impl MappedMemCatalog {
    pub fn open(path: &Path) -> Result<Self, String> {
        let map = ReadOnlyFileMap::open(path)?;
        let bytes = map.bytes();
        if bytes.len() < MEM_HEADER_LEN + MEM_TRAILER_LEN {
            return Err("catalog_mem.bin 文件过短".to_string());
        }
        if &bytes[0..8] != MEM_SNAPSHOT_MAGIC {
            return Err("catalog_mem.bin 魔数不匹配".to_string());
        }
        let version = read_u32_at(bytes, 8)?;
        if version != MEM_SNAPSHOT_VERSION {
            return Err(format!("catalog_mem.bin 版本不兼容: {version}"));
        }
        let payload_len = read_u64_at(bytes, 20)?;
        let expected_total = (MEM_HEADER_LEN as u64)
            .checked_add(payload_len)
            .and_then(|v| v.checked_add(MEM_TRAILER_LEN as u64))
            .ok_or_else(|| "catalog_mem.bin payload_len 溢出".to_string())?;
        if expected_total != bytes.len() as u64 {
            return Err("catalog_mem.bin 长度与头部声明不一致".to_string());
        }

        let payload_end = MEM_HEADER_LEN + (payload_len as usize);
        let mut cursor = MEM_HEADER_LEN;

        // 1. dir_pool
        let dir_count = read_u32_at(bytes, cursor)? as usize;
        cursor += 4;
        if dir_count > 10_000_000 {
            return Err("catalog_mem.bin dir_count 异常".to_string());
        }
        let mut dir_spans = Vec::with_capacity(dir_count.min(200_000));
        for _ in 0..dir_count {
            let pid_end = cursor
                .checked_add(4)
                .filter(|&e| e <= payload_end)
                .ok_or_else(|| "catalog_mem.bin dir_pool 越界".to_string())?;
            cursor = pid_end;
            let (p_off, p_len) = skip_len_u32_str(bytes, &mut cursor, payload_end)?;
            let (n_off, n_len) = skip_len_u32_str(bytes, &mut cursor, payload_end)?;
            dir_spans.push((p_off, p_len, n_off, n_len));
        }

        // 2. ext_pool
        let ext_count = read_u32_at(bytes, cursor)? as usize;
        cursor += 4;
        if ext_count == 0 || ext_count > 1_000_000 {
            return Err("catalog_mem.bin ext_count 异常".to_string());
        }
        let mut ext_spans = Vec::with_capacity(ext_count.min(16_384));
        for _ in 0..ext_count {
            ext_spans.push(skip_len_u32_str(bytes, &mut cursor, payload_end)?);
        }

        // 3. cat_pool
        let cat_count = read_u32_at(bytes, cursor)? as usize;
        cursor += 4;
        if cat_count == 0 || cat_count > u16::MAX as usize {
            return Err("catalog_mem.bin cat_count 异常".to_string());
        }
        let mut cat_spans = Vec::with_capacity(cat_count.min(1_024));
        for _ in 0..cat_count {
            cat_spans.push(skip_len_u32_str(bytes, &mut cursor, payload_end)?);
        }

        // 4. row_count + arenas
        let row_count = read_u32_at(bytes, cursor)? as usize;
        cursor += 4;
        let name_arena_len_u64 = read_u64_at(bytes, cursor)?;
        cursor += 8;
        let name_arena_len = usize::try_from(name_arena_len_u64)
            .map_err(|_| "catalog_mem.bin name_arena 长度溢出".to_string())?;
        let name_arena_off = cursor;
        cursor = cursor
            .checked_add(name_arena_len)
            .filter(|&e| e <= payload_end)
            .ok_or_else(|| "catalog_mem.bin name_arena 越界".to_string())?;

        let pinyin_arena_len_u64 = read_u64_at(bytes, cursor)?;
        cursor += 8;
        let pinyin_arena_len = usize::try_from(pinyin_arena_len_u64)
            .map_err(|_| "catalog_mem.bin pinyin_arena 长度溢出".to_string())?;
        let pinyin_arena_off = cursor;
        cursor = cursor
            .checked_add(pinyin_arena_len)
            .filter(|&e| e <= payload_end)
            .ok_or_else(|| "catalog_mem.bin pinyin_arena 越界".to_string())?;

        // 5. 定长列式数组偏移
        let dir_id_off = cursor;
        cursor = checked_array_end(cursor, row_count, 4, payload_end)?;
        let name_span_off = cursor;
        cursor = checked_array_end(cursor, row_count, 8, payload_end)?;
        let pinyin_span_off = cursor;
        cursor = checked_array_end(cursor, row_count, 8, payload_end)?;
        let ext_id_off = cursor;
        cursor = checked_array_end(cursor, row_count, 4, payload_end)?;
        let cat_id_off = cursor;
        cursor = checked_array_end(cursor, row_count, 2, payload_end)?;
        let size_off = cursor;
        cursor = checked_array_end(cursor, row_count, 8, payload_end)?;
        let mtime_off = cursor;
        cursor = checked_array_end(cursor, row_count, 8, payload_end)?;
        let _photo_time_off = cursor;
        cursor = checked_array_end(cursor, row_count, 8, payload_end)?;
        let flags_off = cursor;
        let _flags_end = checked_array_end(cursor, row_count, 1, payload_end)?;

        Ok(Self {
            map,
            dir_spans,
            ext_spans,
            cat_spans,
            row_count,
            name_arena_off,
            name_arena_len,
            pinyin_arena_off,
            pinyin_arena_len,
            dir_id_off,
            name_span_off,
            pinyin_span_off,
            ext_id_off,
            cat_id_off,
            size_off,
            mtime_off,
            flags_off,
        })
    }

    #[inline]
    fn arena_slice<'a>(&self, bytes: &'a [u8], base: usize, total_len: usize, off: u32, len: u32) -> &'a [u8] {
        let s = off as usize;
        let l = len as usize;
        match s.checked_add(l) {
            Some(end) if end <= total_len => &bytes[base + s..base + end],
            _ => &[],
        }
    }

    #[inline]
    fn span_slice<'a>(&self, bytes: &'a [u8], off: u32, len: u32) -> &'a [u8] {
        let s = off as usize;
        let l = len as usize;
        match s.checked_add(l) {
            Some(end) if end <= bytes.len() => &bytes[s..end],
            _ => &[],
        }
    }

    #[inline]
    fn read_row_u32(&self, bytes: &[u8], base: usize, row: usize) -> u32 {
        let p = base + row * 4;
        u32::from_le_bytes([bytes[p], bytes[p + 1], bytes[p + 2], bytes[p + 3]])
    }

    #[inline]
    fn read_row_u16(&self, bytes: &[u8], base: usize, row: usize) -> u16 {
        let p = base + row * 2;
        u16::from_le_bytes([bytes[p], bytes[p + 1]])
    }

    #[inline]
    fn read_row_u64(&self, bytes: &[u8], base: usize, row: usize) -> u64 {
        let p = base + row * 8;
        u64::from_le_bytes([
            bytes[p],
            bytes[p + 1],
            bytes[p + 2],
            bytes[p + 3],
            bytes[p + 4],
            bytes[p + 5],
            bytes[p + 6],
            bytes[p + 7],
        ])
    }

    #[inline]
    fn read_row_span(&self, bytes: &[u8], base: usize, row: usize) -> (u32, u32) {
        let p = base + row * 8;
        let off = u32::from_le_bytes([bytes[p], bytes[p + 1], bytes[p + 2], bytes[p + 3]]);
        let len = u32::from_le_bytes([bytes[p + 4], bytes[p + 5], bytes[p + 6], bytes[p + 7]]);
        (off, len)
    }

    /// 零堆分配热路径检索：支持多词 AND、2 字中文瞬搜、拼音全拼/首字母及父目录匹配。
    pub fn search(
        &self,
        raw_query: &str,
        max_results: usize,
        cancel: Option<&AtomicBool>,
    ) -> Result<SearchResponse, String> {
        let t0 = Instant::now();
        let trimmed = raw_query.trim();
        let limit = max_results.clamp(1, 50);
        if trimmed.is_empty() {
            return Ok(SearchResponse {
                items: Vec::new(),
                elapsed_ms: 0.0,
                error: None,
            });
        }

        let lower_full = trimmed.to_lowercase();
        let full_is_ascii = lower_full.is_ascii();
        let full_bytes = lower_full.as_bytes();
        let terms: Vec<(String, bool)> = lower_full
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .map(|s| (s.to_string(), s.is_ascii()))
            .collect();
        if terms.is_empty() {
            return Ok(SearchResponse {
                items: Vec::new(),
                elapsed_ms: 0.0,
                error: None,
            });
        }

        let bytes = self.map.bytes();
        let flags_slice = &bytes[self.flags_off..self.flags_off + self.row_count];
        let mut candidates: Vec<(u8, f64, usize)> = Vec::with_capacity(limit * 4);
        let mut has_ascii_term = terms.iter().any(|(_, is_ascii)| *is_ascii);
        let _ = &mut has_ascii_term;

        for (row, &flag) in flags_slice.iter().enumerate() {
            if (row & 0x0FFF) == 0 {
                if let Some(c) = cancel {
                    if c.load(Ordering::Acquire) {
                        return Err("查询已取消".to_string());
                    }
                }
            }
            if (flag & MEM_FLAG_ALIVE) == 0 {
                continue;
            }

            let (n_off, n_len) = self.read_row_span(bytes, self.name_span_off, row);
            let name_b = self.arena_slice(bytes, self.name_arena_off, self.name_arena_len, n_off, n_len);
            if name_b.is_empty() {
                continue;
            }

            // 快速路径：检查每个词元是否在文件名命中
            let mut all_in_name = true;
            for (term, is_ascii) in &terms {
                let matched = if *is_ascii {
                    contains_ascii_icase(name_b, term.as_bytes())
                } else {
                    contains_bytes_exact(name_b, term.as_bytes())
                };
                if !matched {
                    all_in_name = false;
                    break;
                }
            }

            let score = if all_in_name {
                if eq_term_bytes(name_b, full_bytes, full_is_ascii) {
                    0u8
                } else if starts_with_term_bytes(name_b, full_bytes, full_is_ascii) {
                    1u8
                } else {
                    2u8
                }
            } else {
                // 慢路径（仅对极少数未在文件名完全命中的行触发）：按需查 pinyin_arena 与父目录名
                let (p_off, p_len) = self.read_row_span(bytes, self.pinyin_span_off, row);
                let pinyin_b = if p_len > 0 {
                    self.arena_slice(bytes, self.pinyin_arena_off, self.pinyin_arena_len, p_off, p_len)
                } else {
                    &[]
                };

                let mut all_matched = true;
                let mut parent_loaded = false;
                let mut parent_b: &[u8] = &[];
                for (term, is_ascii) in &terms {
                    let tb = term.as_bytes();
                    let in_name = if *is_ascii {
                        contains_ascii_icase(name_b, tb)
                    } else {
                        contains_bytes_exact(name_b, tb)
                    };
                    if in_name {
                        continue;
                    }
                    if *is_ascii && !pinyin_b.is_empty() && contains_ascii_icase(pinyin_b, tb) {
                        continue;
                    }
                    if !parent_loaded {
                        let dir_id = self.read_row_u32(bytes, self.dir_id_off, row) as usize;
                        if let Some(&(_, _, dn_off, dn_len)) = self.dir_spans.get(dir_id) {
                            parent_b = self.span_slice(bytes, dn_off, dn_len);
                        }
                        parent_loaded = true;
                    }
                    let in_parent = if *is_ascii {
                        contains_ascii_icase(parent_b, tb)
                    } else {
                        contains_bytes_exact(parent_b, tb)
                    };
                    if !in_parent {
                        all_matched = false;
                        break;
                    }
                }
                if !all_matched {
                    continue;
                }
                3u8
            };

            let mtime = f64::from_bits(self.read_row_u64(bytes, self.mtime_off, row));
            if candidates.len() < MEM_CANDIDATE_CAP {
                candidates.push((score, mtime, row));
            } else {
                // 超过上限时仅替换更差项（避免单字母极宽检索无界膨胀）
                if score < 3 {
                    if let Some((worst_pos, worst_val)) = candidates
                        .iter()
                        .enumerate()
                        .max_by(|a, b| compare_mem_candidate(a.1, b.1))
                    {
                        if compare_mem_candidate(&(score, mtime, row), worst_val)
                            == std::cmp::Ordering::Less
                        {
                            candidates[worst_pos] = (score, mtime, row);
                        }
                    }
                }
            }
        }

        candidates.sort_by(|a, b| compare_mem_candidate(a, b));
        candidates.truncate(limit);

        let mut items = Vec::with_capacity(candidates.len());
        for (_, mtime, row) in candidates {
            let dir_id = self.read_row_u32(bytes, self.dir_id_off, row) as usize;
            let (dir_path, parent_name) = match self.dir_spans.get(dir_id) {
                Some(&(dp_off, dp_len, dn_off, dn_len)) => (
                    String::from_utf8_lossy(self.span_slice(bytes, dp_off, dp_len)).into_owned(),
                    String::from_utf8_lossy(self.span_slice(bytes, dn_off, dn_len)).into_owned(),
                ),
                None => (String::new(), String::new()),
            };
            let (n_off, n_len) = self.read_row_span(bytes, self.name_span_off, row);
            let name = String::from_utf8_lossy(
                self.arena_slice(bytes, self.name_arena_off, self.name_arena_len, n_off, n_len),
            )
            .into_owned();
            let path = if dir_path.is_empty() {
                name.clone()
            } else if dir_path.ends_with('\\') || dir_path.ends_with('/') {
                format!("{dir_path}{name}")
            } else {
                format!(r"{dir_path}\{name}")
            };

            let ext_id = self.read_row_u32(bytes, self.ext_id_off, row) as usize;
            let ext = self
                .ext_spans
                .get(ext_id)
                .map(|&(eo, el)| String::from_utf8_lossy(self.span_slice(bytes, eo, el)).into_owned())
                .unwrap_or_default();
            let cat_id = self.read_row_u16(bytes, self.cat_id_off, row) as usize;
            let category = self
                .cat_spans
                .get(cat_id)
                .map(|&(co, cl)| String::from_utf8_lossy(self.span_slice(bytes, co, cl)).into_owned())
                .unwrap_or_default();
            let size = self.read_row_u64(bytes, self.size_off, row).min(i64::MAX as u64) as i64;

            items.push(SearchResultItem {
                path,
                name,
                ext,
                category,
                size,
                mtime,
                parent_name,
            });
        }

        Ok(SearchResponse {
            items,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            error: None,
        })
    }
}

#[inline]
fn compare_mem_candidate(a: &(u8, f64, usize), b: &(u8, f64, usize)) -> std::cmp::Ordering {
    a.0.cmp(&b.0)
        .then_with(|| b.1.total_cmp(&a.1))
        .then_with(|| a.2.cmp(&b.2))
}

#[inline]
fn contains_bytes_exact(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.len() > haystack.len() {
        return false;
    }
    let first = needle[0];
    let last_start = haystack.len() - needle.len();
    let mut i = 0;
    while i <= last_start {
        if let Some(rel) = haystack[i..=last_start].iter().position(|&b| b == first) {
            let pos = i + rel;
            if &haystack[pos..pos + needle.len()] == needle {
                return true;
            }
            i = pos + 1;
        } else {
            return false;
        }
    }
    false
}

#[inline]
fn contains_ascii_icase(haystack: &[u8], needle_lower: &[u8]) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if needle_lower.len() > haystack.len() {
        return false;
    }
    let first = needle_lower[0];
    let last_start = haystack.len() - needle_lower.len();
    let mut i = 0;
    while i <= last_start {
        if haystack[i].to_ascii_lowercase() == first {
            let mut ok = true;
            for j in 1..needle_lower.len() {
                if haystack[i + j].to_ascii_lowercase() != needle_lower[j] {
                    ok = false;
                    break;
                }
            }
            if ok {
                return true;
            }
        }
        i += 1;
    }
    false
}

#[inline]
fn eq_term_bytes(haystack: &[u8], needle_lower: &[u8], is_ascii: bool) -> bool {
    if haystack.len() != needle_lower.len() {
        return false;
    }
    if is_ascii {
        haystack.eq_ignore_ascii_case(needle_lower)
    } else {
        haystack == needle_lower
    }
}

#[inline]
fn starts_with_term_bytes(haystack: &[u8], needle_lower: &[u8], is_ascii: bool) -> bool {
    if haystack.len() < needle_lower.len() {
        return false;
    }
    let prefix = &haystack[..needle_lower.len()];
    if is_ascii {
        prefix.eq_ignore_ascii_case(needle_lower)
    } else {
        prefix == needle_lower
    }
}

fn read_sqlite_errmsg(api: &SqliteApi, db: *mut c_void) -> String {
    unsafe {
        let p = (api.errmsg)(db);
        if p.is_null() {
            "unknown sqlite error".to_string()
        } else {
            CStr::from_ptr(p).to_string_lossy().into_owned()
        }
    }
}

fn bind_text(api: &SqliteApi, stmt: *mut c_void, idx: c_int, val: &str) -> Result<(), String> {
    let rc = unsafe {
        (api.bind_text)(
            stmt,
            idx,
            val.as_ptr() as *const c_char,
            val.len() as c_int,
            SQLITE_TRANSIENT,
        )
    };
    if rc != SQLITE_OK {
        Err(format!("绑定文本参数失败 (index={idx}, rc={rc})"))
    } else {
        Ok(())
    }
}

fn bind_int64(api: &SqliteApi, stmt: *mut c_void, idx: c_int, val: i64) -> Result<(), String> {
    let rc = unsafe { (api.bind_int64)(stmt, idx, val) };
    if rc != SQLITE_OK {
        Err(format!("绑定整型参数失败 (index={idx}, rc={rc})"))
    } else {
        Ok(())
    }
}

fn read_column_string(api: &SqliteApi, stmt: *mut c_void, col: c_int) -> String {
    unsafe {
        let ptr = (api.column_text)(stmt, col);
        if ptr.is_null() {
            return String::new();
        }
        let len = (api.column_bytes)(stmt, col).max(0) as usize;
        let bytes = std::slice::from_raw_parts(ptr, len);
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn collect_rows(api: &SqliteApi, stmt: *mut c_void) -> Result<Vec<SearchResultItem>, String> {
    let mut items = Vec::new();
    loop {
        let rc = unsafe { (api.step)(stmt) };
        match rc {
            SQLITE_ROW => {
                let path = read_column_string(api, stmt, 0);
                let mut name = read_column_string(api, stmt, 1);
                if name.is_empty() {
                    name = Path::new(&path)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&path)
                        .to_string();
                }
                let ext = read_column_string(api, stmt, 2);
                let category = read_column_string(api, stmt, 3);
                let size = unsafe { (api.column_int64)(stmt, 4) };
                let mtime = unsafe { (api.column_double)(stmt, 5) };
                let parent_name = read_column_string(api, stmt, 6);
                items.push(SearchResultItem {
                    path,
                    name,
                    ext,
                    category,
                    size,
                    mtime,
                    parent_name,
                });
            }
            SQLITE_DONE => break,
            SQLITE_INTERRUPT => {
                items.clear();
                break;
            }
            other => {
                return Err(format!("读取检索结果失败 (sqlite rc={other})"));
            }
        }
    }
    Ok(items)
}

/// 探测 FileButler 索引库与主程序状态（打开后立即释放连接，不常驻句柄）。
pub fn probe_filebutler_status(
    custom_data_dir: Option<&str>,
    custom_exe_path: Option<&str>,
) -> FileButlerStatusSummary {
    let data_dir = resolve_data_dir(custom_data_dir);
    let db_path = data_dir.join("catalog.db");
    let exe_path = resolve_filebutler_exe(custom_exe_path, custom_data_dir);

    if let Err(e) = sqlite_api() {
        return FileButlerStatusSummary {
            data_dir,
            exe_path,
            db_exists: false,
            indexed_count: 0,
            error: Some(e),
        };
    }

    let db_exists = db_path.is_file();
    if !db_exists {
        return FileButlerStatusSummary {
            data_dir,
            exe_path,
            db_exists: false,
            indexed_count: 0,
            error: Some("未检测到 catalog.db，请确认 FileButler 已建立索引或手动指定数据目录".to_string()),
        };
    }

    match ReadOnlyCatalog::open_readonly(&db_path).and_then(|cat| cat.count_indexed_files()) {
        Ok(indexed_count) => FileButlerStatusSummary {
            data_dir,
            exe_path,
            db_exists: true,
            indexed_count,
            error: None,
        },
        Err(e) => FileButlerStatusSummary {
            data_dir,
            exe_path,
            db_exists: true,
            indexed_count: 0,
            error: Some(e),
        },
    }
}

/// 打开目标文件或目录。
pub fn open_file_path(path: &str) -> Result<(), String> {
    shell_open(path, None, None)
}

/// 构造 `explorer.exe /select,"<path>"` 原始命令行参数（避免 Windows 下引号被二次转义）。
pub fn build_explorer_select_raw_arg(path: &str) -> String {
    let clean = path.trim().replace('"', "");
    format!("/select,\"{clean}\"")
}

/// 在资源管理器中打开文件所在目录并高亮选中目标文件。
pub fn reveal_in_explorer(path: &str) -> Result<(), String> {
    let trimmed = path.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Err("文件路径为空".to_string());
    }
    let p = Path::new(trimmed);
    if p.exists() {
        Command::new("explorer.exe")
            .raw_arg(build_explorer_select_raw_arg(trimmed))
            .spawn()
            .map_err(|e| format!("打开资源管理器失败: {e}"))?;
        Ok(())
    } else if let Some(parent) = p.parent() {
        if parent.exists() {
            shell_open(&parent.to_string_lossy(), None, None)
        } else {
            Err("文件与所在目录均已不存在".to_string())
        }
    } else {
        Err("文件不存在".to_string())
    }
}

/// 启动或唤起 FileButler 主程序。
pub fn launch_filebutler(
    custom_exe_path: Option<&str>,
    custom_data_dir: Option<&str>,
) -> Result<(), String> {
    let Some(exe) = resolve_filebutler_exe(custom_exe_path, custom_data_dir) else {
        return Err("未找到 FileButler.exe，请在设置中手动指定主程序路径".to_string());
    };
    let work_dir = exe.parent().and_then(|p| p.to_str());
    shell_open(&exe.to_string_lossy(), None, work_dir)
}

/// 格式化文件大小为紧凑可读文本。
pub fn format_file_size(bytes: i64) -> String {
    if bytes < 0 {
        return String::new();
    }
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// 提取精简父目录路径，过长时保留盘符根与末段目录。
pub fn compact_parent_path(full_path: &str, max_chars: usize) -> String {
    let parent = Path::new(full_path)
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    if parent.chars().count() <= max_chars || max_chars < 12 {
        return parent;
    }
    let chars: Vec<char> = parent.chars().collect();
    let head_len = 10.min(max_chars / 3);
    let tail_len = max_chars.saturating_sub(head_len + 3);
    let head: String = chars[..head_len].iter().collect();
    let tail: String = chars[chars.len().saturating_sub(tail_len)..].iter().collect();
    format!("{head}...{tail}")
}

/// 格式化大整数千分位（如 `128,450`）。
pub fn format_count_commas(n: u64) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    const SQLITE_OPEN_READWRITE: c_int = 0x0000_0002;
    const SQLITE_OPEN_CREATE: c_int = 0x0000_0004;

    /// 仅测试用：在临时目录创建与 FileButler 同构的 `catalog.db`（含 `file_index` + `file_fts` trigram）。
    fn create_test_catalog_db(db_path: &Path) {
        let api = sqlite_api().expect("winsqlite3.dll must be available on Windows 10/11");
        let c_path = CString::new(db_path.to_string_lossy().as_ref()).unwrap();
        let mut db: *mut c_void = ptr::null_mut();
        let rc = unsafe {
            (api.open_v2)(
                c_path.as_ptr(),
                &mut db,
                SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE,
                ptr::null(),
            )
        };
        assert_eq!(rc, SQLITE_OK);
        assert!(!db.is_null());

        let schema = r#"
            CREATE TABLE file_index (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                root_id INTEGER,
                path TEXT UNIQUE NOT NULL,
                name TEXT,
                ext TEXT,
                category TEXT,
                size INTEGER,
                mtime REAL,
                pinyin TEXT,
                pinyin_ini TEXT,
                photo_time REAL,
                parent_name TEXT
            );
            CREATE VIRTUAL TABLE file_fts USING fts5(
                name, parent_name, pinyin, pinyin_ini, tokenize='trigram'
            );
            CREATE TRIGGER fi_ai AFTER INSERT ON file_index BEGIN
                INSERT INTO file_fts(rowid, name, parent_name, pinyin, pinyin_ini)
                VALUES (new.id, new.name, COALESCE(new.parent_name, ''), new.pinyin, new.pinyin_ini);
            END;
            INSERT INTO file_index(root_id, path, name, ext, category, size, mtime, pinyin, pinyin_ini, parent_name)
            VALUES
                (1, 'C:\Docs\report.pdf', 'report.pdf', '.pdf', 'document', 204800, 1700000100.0, 'report.pdf', 'r', 'Docs'),
                (1, 'C:\Docs\report_2026_final.docx', 'report_2026_final.docx', '.docx', 'document', 512000, 1700000300.0, 'report_2026_final.docx', 'r2f', 'Docs'),
                (1, 'C:\Projects\my_report_notes.md', 'my_report_notes.md', '.md', 'document', 4096, 1700000500.0, 'my_report_notes.md', 'mrn', 'Projects'),
                (1, 'C:\Work\项目计划书.docx', '项目计划书.docx', '.docx', 'document', 1048576, 1700000400.0, 'xiangmujihuashu.docx', 'xmjhs', 'Work'),
                (1, 'C:\Photos\ab.jpg', 'ab.jpg', '.jpg', 'image', 3145728, 1700000200.0, 'ab.jpg', 'ab', 'Photos'),
                (1, 'C:\Special\quote"100%_test.txt', 'quote"100%_test.txt', '.txt', 'document', 128, 1700000600.0, 'quote100test.txt', 'qt', 'Special');
        "#;

        let c_sql = CString::new(schema).unwrap();
        let mut errmsg: *mut c_char = ptr::null_mut();
        let exec_rc = unsafe {
            (api.exec)(db, c_sql.as_ptr(), ptr::null(), ptr::null_mut(), &mut errmsg)
        };
        if exec_rc != SQLITE_OK {
            let msg = if !errmsg.is_null() {
                let s = unsafe { CStr::from_ptr(errmsg).to_string_lossy().into_owned() };
                unsafe { (api.free)(errmsg as *mut c_void) };
                s
            } else {
                read_sqlite_errmsg(api, db)
            };
            unsafe {
                let _ = (api.close)(db);
            }
            panic!("failed to create test catalog db: {msg}");
        }
        unsafe {
            let _ = (api.close)(db);
        }
    }

    #[test]
    fn fts5_trigram_search_ranking_and_chinese_pinyin_work() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("catalog.db");
        create_test_catalog_db(&db_path);

        let cat = ReadOnlyCatalog::open_readonly(&db_path).unwrap();
        assert_eq!(cat.count_indexed_files().unwrap(), 6);

        // 精确/前缀匹配应排在中间包含之前
        let resp = cat.search("report", 12).unwrap();
        assert_eq!(resp.items.len(), 3);
        assert_eq!(resp.items[0].name, "report_2026_final.docx");
        assert_eq!(resp.items[1].name, "report.pdf");
        assert_eq!(resp.items[2].name, "my_report_notes.md");

        // 精确文件名命中应排第一
        let exact = cat.search("report.pdf", 12).unwrap();
        assert_eq!(exact.items.len(), 1);
        assert_eq!(exact.items[0].name, "report.pdf");

        // 中文 trigram 与拼音检索
        let cn = cat.search("项目计划", 12).unwrap();
        assert_eq!(cn.items.len(), 1);
        assert_eq!(cn.items[0].name, "项目计划书.docx");

        let py = cat.search("xmjhs", 12).unwrap();
        assert_eq!(py.items.len(), 1);
        assert_eq!(py.items[0].name, "项目计划书.docx");
    }

    #[test]
    fn short_query_fallback_and_special_character_escaping_work() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("catalog.db");
        create_test_catalog_db(&db_path);

        let cat = ReadOnlyCatalog::open_readonly(&db_path).unwrap();

        // 1–2 字符走 LIKE 降级，支持文件名与拼音首字母
        let short = cat.search("ab", 12).unwrap();
        assert_eq!(short.items.len(), 1);
        assert_eq!(short.items[0].name, "ab.jpg");

        let py_short = cat.search("xm", 12).unwrap();
        assert_eq!(py_short.items.len(), 1);
        assert_eq!(py_short.items[0].name, "项目计划书.docx");

        // 含双引号、通配符、括号与 FTS5 关键字的查询不应报错
        let special = cat.search("quote\"100%", 12).unwrap();
        assert_eq!(special.items.len(), 1);
        assert_eq!(special.items[0].name, "quote\"100%_test.txt");

        let wild_only = cat.search("%_", 12).unwrap();
        assert_eq!(wild_only.items.len(), 1);
        assert_eq!(wild_only.items[0].name, "quote\"100%_test.txt");

        let fts_ops = cat.search("NOT OR (NEAR)*", 12).unwrap();
        assert!(fts_ops.error.is_none());

        // 空查询直接返回空列表
        let empty = cat.search("   ", 12).unwrap();
        assert!(empty.items.is_empty());
    }

    #[test]
    fn readonly_connection_rejects_writes_and_missing_db_degrades_gracefully() {
        let dir = tempdir().unwrap();
        let missing_db = dir.path().join("does_not_exist.db");
        let missing_err = ReadOnlyCatalog::open_readonly(&missing_db);
        assert!(missing_err.is_err());

        let db_path = dir.path().join("catalog.db");
        create_test_catalog_db(&db_path);
        let cat = ReadOnlyCatalog::open_readonly(&db_path).unwrap();
        // 严格验证只读与低内存 PRAGMA 实际生效
        let query_pragma_i64 = |sql: &str| -> i64 {
            let c_sql = CString::new(sql).unwrap();
            let mut stmt: *mut c_void = ptr::null_mut();
            let rc = unsafe {
                (cat.api.prepare_v2)(cat.db, c_sql.as_ptr(), -1, &mut stmt, ptr::null_mut())
            };
            assert_eq!(rc, SQLITE_OK, "prepare failed for {sql}");
            let guard = StmtGuard { api: cat.api, stmt };
            let step_rc = unsafe { (guard.api.step)(guard.stmt) };
            assert_eq!(step_rc, SQLITE_ROW, "no row returned for {sql}");
            unsafe { (guard.api.column_int64)(guard.stmt, 0) }
        };
        assert_eq!(query_pragma_i64("PRAGMA query_only;"), 1);
        assert_eq!(query_pragma_i64("PRAGMA busy_timeout;"), 200);
        assert_eq!(query_pragma_i64("PRAGMA cache_size;"), -1024);
        assert_eq!(query_pragma_i64("PRAGMA mmap_size;"), 0);
        // 严格只读：任何写操作必须被 SQLite 拒绝
        let write_res = cat.exec_pragma("DELETE FROM file_index;");
        assert!(write_res.is_err(), "readonly connection must reject writes");
    }

    #[test]
    fn datadir_txt_resolution_handles_bom_whitespace_custom_and_fallback() {
        let dir = tempdir().unwrap();
        let appdata = dir.path().join("AppData");
        let fb_dir = appdata.join("FileButler");
        fs::create_dir_all(&fb_dir).unwrap();

        // 无 datadir.txt 时回退默认 %APPDATA%\FileButler
        assert_eq!(resolve_data_dir_with_appdata(None, &appdata), fb_dir);

        // 带 UTF-8 BOM 与换行的 datadir.txt
        fs::write(fb_dir.join("datadir.txt"), "\u{feff}  E:\\CustomFBData  \r\n").unwrap();
        assert_eq!(
            resolve_data_dir_with_appdata(None, &appdata),
            PathBuf::from(r"E:\CustomFBData")
        );

        // 用户显式配置覆盖 datadir.txt；若误选了 catalog.db 自动取父目录
        assert_eq!(
            resolve_data_dir_with_appdata(Some(r"  C:\Override\Data\catalog.db  "), &appdata),
            PathBuf::from(r"C:\Override\Data")
        );
    }

    #[test]
    fn sqlite_uri_and_formatting_helpers_work() {
        let uri = path_to_readonly_sqlite_uri(Path::new(r"C:\My#Dir\100%?test\catalog.db"));
        assert_eq!(uri, "file:///C:/My%23Dir/100%25%3Ftest/catalog.db?mode=ro");

        assert_eq!(format_file_size(512), "512 B");
        assert_eq!(format_file_size(2048), "2.0 KB");
        assert_eq!(format_file_size(3 * 1024 * 1024), "3.0 MB");
        assert_eq!(format_count_commas(128450), "128,450");
        assert_eq!(format_count_commas(999), "999");

        let compact = compact_parent_path(r"C:\Users\Developer\Documents\Projects\VeryLongFolderName\Sub\file.txt", 36);
        assert!(compact.contains("..."));
        assert!(compact.chars().count() <= 36);

        assert_eq!(
            build_explorer_select_raw_arg(r#"  C:\My Docs\report 2026.pdf  "#),
            r#"/select,"C:\My Docs\report 2026.pdf""#
        );
        assert_eq!(
            build_explorer_select_raw_arg(r#""C:\My Docs\a"b.txt""#),
            r#"/select,"C:\My Docs\ab.txt""#
        );
    }

    #[test]
    fn probe_status_reports_missing_and_ready_catalog_cleanly() {
        let empty_dir = tempdir().unwrap();
        let empty_str = empty_dir.path().to_string_lossy().into_owned();
        let st_missing = probe_filebutler_status(Some(&empty_str), None);
        assert!(!st_missing.db_exists);
        assert_eq!(st_missing.indexed_count, 0);
        assert!(st_missing.error.is_some());

        let db_path = empty_dir.path().join("catalog.db");
        create_test_catalog_db(&db_path);
        let st_ready = probe_filebutler_status(Some(&empty_str), None);
        assert!(st_ready.db_exists);
        assert_eq!(st_ready.indexed_count, 6);
        assert!(st_ready.error.is_none());
    }

    #[test]
    fn registry_and_command_line_parsers_handle_quotes_icon_index_args_and_env() {
        std::env::set_var("ONERING_TEST_FB_ROOT", r"X:\Custom Apps\FileButler");

        // DisplayIcon：引号 + ,0 / 负索引 / 无引号含逗号目录 / 环境变量展开 / 空串
        assert_eq!(
            extract_exe_from_display_icon(r#""X:\Program Files\FileButler\FileButler.exe",0"#),
            Some(PathBuf::from(r"X:\Program Files\FileButler\FileButler.exe"))
        );
        assert_eq!(
            extract_exe_from_display_icon(r#""X:\My,App\FileButler.exe", -101"#),
            Some(PathBuf::from(r"X:\My,App\FileButler.exe"))
        );
        assert_eq!(
            extract_exe_from_display_icon(r#"X:\My,App\FileButler.exe,0"#),
            Some(PathBuf::from(r"X:\My,App\FileButler.exe"))
        );
        assert_eq!(
            extract_exe_from_display_icon(r#""X:\Program Files\FileButler\FileButler.exe,0""#),
            Some(PathBuf::from(r"X:\Program Files\FileButler\FileButler.exe"))
        );
        assert_eq!(
            extract_exe_from_display_icon(r"%ONERING_TEST_FB_ROOT%\FileButler.exe,0"),
            Some(PathBuf::from(r"X:\Custom Apps\FileButler\FileButler.exe"))
        );
        assert_eq!(extract_exe_from_display_icon("   "), None);

        // CommandLine (ImagePath / UninstallString)：引号带参 / 无引号含空格带参 / 环境变量展开 / /SILENT 参数
        assert_eq!(
            extract_dir_from_command_line(
                r#""X:\Custom Apps\FileButler\FileButlerUsnSvc.exe" --run --quiet"#
            ),
            Some(PathBuf::from(r"X:\Custom Apps\FileButler"))
        );
        assert_eq!(
            extract_dir_from_command_line(
                r"X:\Program Files\FileButler\FileButlerUsnSvc.exe --service"
            ),
            Some(PathBuf::from(r"X:\Program Files\FileButler"))
        );
        assert_eq!(
            extract_dir_from_command_line(
                r"%ONERING_TEST_FB_ROOT%\unins000.exe /VERYSILENT /NORESTART"
            ),
            Some(PathBuf::from(r"X:\Custom Apps\FileButler"))
        );
        assert_eq!(
            extract_dir_from_command_line(r"X:\Apps\FileButler\FileButler.exe/open"),
            Some(PathBuf::from(r"X:\Apps\FileButler"))
        );
        assert_eq!(extract_dir_from_command_line("\u{feff}  "), None);

        // InstallLocation / 通用注册表值：无引号含空格目录不被截断、带引号、带 .exe,0、环境变量展开
        assert_eq!(
            extract_dir_from_registry_value(r"  X:\Custom Apps\FileButler  "),
            Some(PathBuf::from(r"X:\Custom Apps\FileButler"))
        );
        assert_eq!(
            extract_dir_from_registry_value(r#""X:\Custom Apps\FileButler\""#),
            Some(PathBuf::from(r"X:\Custom Apps\FileButler\"))
        );
        assert_eq!(
            extract_dir_from_registry_value(r#"X:\Apps\FileButler\FileButler.exe,0"#),
            Some(PathBuf::from(r"X:\Apps\FileButler"))
        );
        assert_eq!(
            extract_dir_from_registry_value(r#""X:\Apps\FileButler\FileButler.exe,0""#),
            Some(PathBuf::from(r"X:\Apps\FileButler"))
        );
        assert_eq!(
            extract_dir_from_registry_value(r"%ONERING_TEST_FB_ROOT%"),
            Some(PathBuf::from(r"X:\Custom Apps\FileButler"))
        );
        assert_eq!(extract_dir_from_registry_value(""), None);

        std::env::set_var("ONERING_TEST_FB_ICON", r"X:\Custom Apps\FileButler\FileButler.exe,0");
        assert_eq!(
            extract_exe_from_display_icon(r#""%ONERING_TEST_FB_ICON%""#),
            Some(PathBuf::from(r"X:\Custom Apps\FileButler\FileButler.exe"))
        );
        std::env::remove_var("ONERING_TEST_FB_ICON");

        // \??\ 内核服务路径前缀与目录名含 ".exe " 的真实文件消歧
        assert_eq!(
            extract_dir_from_command_line(r"\??\X:\Custom Apps\FileButler\FileButlerUsnSvc.exe --run-service"),
            Some(PathBuf::from(r"X:\Custom Apps\FileButler"))
        );
        let tmp_dir = tempdir().unwrap();
        let weird_dir = tmp_dir.path().join("My.exe Folder");
        let weird_svc = weird_dir.join("FileButlerUsnSvc.exe");
        fs::create_dir_all(&weird_dir).unwrap();
        fs::write(&weird_svc, b"svc").unwrap();
        let weird_cmd = format!("{} --run-service", weird_svc.display());
        assert_eq!(extract_dir_from_command_line(&weird_cmd), Some(weird_dir.clone()));

        // InstallLocation 若真实目录名末尾带 ,2，不应被误当图标索引剥离
        let comma_dir = tmp_dir.path().join("AppFolder,2");
        fs::create_dir_all(&comma_dir).unwrap();
        assert_eq!(
            extract_dir_from_registry_value(&comma_dir.to_string_lossy()),
            Some(comma_dir)
        );

        std::env::remove_var("ONERING_TEST_FB_ROOT");
    }

    #[test]
    fn resolve_filebutler_exe_system_probe_is_safe_and_consistent() {
        // 非安装环境允许返回 None；若命中则必须指向真实存在的 FileButler.exe。
        let found = resolve_filebutler_exe(None, None);
        if let Some(ref p) = found {
            assert!(p.is_file(), "probed FileButler path must exist: {}", p.display());
            assert!(
                is_filebutler_exe_path(p),
                "probed path must be FileButler.exe: {}",
                p.display()
            );
        }

        // 各独立探测链路均必须只读、无 panic，且若返回候选文件则必须是 FileButler.exe
        for p in probe_filebutler_from_uninstall_registry()
            .into_iter()
            .chain(probe_filebutler_from_usn_service())
            .chain(probe_filebutler_from_start_menu())
        {
            assert!(is_filebutler_exe_path(&p));
        }
    }

    fn build_synthetic_fbmem002_snapshot(path: &Path) {
        let mut payload = Vec::new();
        let write_str = |buf: &mut Vec<u8>, s: &str| {
            buf.extend_from_slice(&(s.len() as u32).to_le_bytes());
            buf.extend_from_slice(s.as_bytes());
        };

        // 1. dir_pool (2 个目录)
        payload.extend_from_slice(&2u32.to_le_bytes());
        payload.extend_from_slice(&u32::MAX.to_le_bytes());
        write_str(&mut payload, r"D:\WorkDocs");
        write_str(&mut payload, "WorkDocs");
        payload.extend_from_slice(&0u32.to_le_bytes());
        write_str(&mut payload, r"D:\WorkDocs\Media");
        write_str(&mut payload, "Media");

        // 2. ext_pool
        payload.extend_from_slice(&3u32.to_le_bytes());
        for e in ["pdf", "mp3", "rs"] {
            write_str(&mut payload, e);
        }
        // 3. cat_pool
        payload.extend_from_slice(&3u32.to_le_bytes());
        for c in ["document", "audio", "code"] {
            write_str(&mut payload, c);
        }

        // 4. rows (4 条，含 1 条死槽位)
        let rows: Vec<(u32, &str, &str, u32, u16, u64, f64, u8)> = vec![
            (0, "我的简历2026.pdf", "wodejianli2026.pdf\0wdjl", 0, 0, 12_345, 200.0, 1),
            (1, "大香蕉，但是每唱一句.mp3", "daxiangjiao\0dxj", 1, 1, 2_000_000, 150.0, 1),
            (0, "OneRing_Engine.rs", "", 2, 2, 4_096, 300.0, 1),
            (0, "deleted_简历.pdf", "jianli\0jl", 0, 0, 99, 999.0, 0),
        ];
        payload.extend_from_slice(&(rows.len() as u32).to_le_bytes());

        let mut name_arena = Vec::new();
        let mut pinyin_arena = Vec::new();
        let mut n_spans = Vec::new();
        let mut p_spans = Vec::new();
        for (_, name, py, ..) in &rows {
            n_spans.push((name_arena.len() as u32, name.len() as u32));
            name_arena.extend_from_slice(name.as_bytes());
            if py.is_empty() {
                p_spans.push((0u32, 0u32));
            } else {
                p_spans.push((pinyin_arena.len() as u32, py.len() as u32));
                pinyin_arena.extend_from_slice(py.as_bytes());
            }
        }
        payload.extend_from_slice(&(name_arena.len() as u64).to_le_bytes());
        payload.extend_from_slice(&name_arena);
        payload.extend_from_slice(&(pinyin_arena.len() as u64).to_le_bytes());
        payload.extend_from_slice(&pinyin_arena);

        for (dir_id, ..) in &rows {
            payload.extend_from_slice(&dir_id.to_le_bytes());
        }
        for (o, l) in &n_spans {
            payload.extend_from_slice(&o.to_le_bytes());
            payload.extend_from_slice(&l.to_le_bytes());
        }
        for (o, l) in &p_spans {
            payload.extend_from_slice(&o.to_le_bytes());
            payload.extend_from_slice(&l.to_le_bytes());
        }
        for (_, _, _, ext_id, ..) in &rows {
            payload.extend_from_slice(&ext_id.to_le_bytes());
        }
        for (_, _, _, _, cat_id, ..) in &rows {
            payload.extend_from_slice(&cat_id.to_le_bytes());
        }
        for (_, _, _, _, _, size, ..) in &rows {
            payload.extend_from_slice(&size.to_le_bytes());
        }
        for (_, _, _, _, _, _, mtime, _) in &rows {
            payload.extend_from_slice(&mtime.to_le_bytes());
        }
        for _ in &rows {
            payload.extend_from_slice(&0.0f64.to_le_bytes());
        }
        for (_, _, _, _, _, _, _, flag) in &rows {
            payload.push(*flag);
        }

        let mut header = [0u8; MEM_HEADER_LEN];
        header[0..8].copy_from_slice(MEM_SNAPSHOT_MAGIC);
        header[8..12].copy_from_slice(&MEM_SNAPSHOT_VERSION.to_le_bytes());
        header[12..20].copy_from_slice(&1u64.to_le_bytes());
        header[20..28].copy_from_slice(&(payload.len() as u64).to_le_bytes());

        let mut full = Vec::with_capacity(MEM_HEADER_LEN + payload.len() + MEM_TRAILER_LEN);
        full.extend_from_slice(&header);
        full.extend_from_slice(&payload);
        full.extend_from_slice(&0u32.to_le_bytes());
        fs::write(path, full).unwrap();
    }

    #[test]
    fn mapped_mem_catalog_searches_cn_pinyin_ascii_and_rejects_corrupt() {
        let dir = tempdir().unwrap();
        let snap = dir.path().join("catalog_mem.bin");
        build_synthetic_fbmem002_snapshot(&snap);

        let cat = MappedMemCatalog::open(&snap).unwrap();

        // 2 字中文命中且跳过死槽位
        let r_cn = cat.search("简历", 10, None).unwrap();
        assert_eq!(r_cn.items.len(), 1);
        assert_eq!(r_cn.items[0].name, "我的简历2026.pdf");
        assert_eq!(r_cn.items[0].path, r"D:\WorkDocs\我的简历2026.pdf");
        assert_eq!(r_cn.items[0].size, 12_345);

        let r_ds = cat.search("但是", 10, None).unwrap();
        assert_eq!(r_ds.items.len(), 1);
        assert_eq!(r_ds.items[0].parent_name, "Media");

        // 拼音全拼与首字母
        assert_eq!(cat.search("jianli", 10, None).unwrap().items.len(), 1);
        assert_eq!(cat.search("wdjl", 10, None).unwrap().items.len(), 1);

        // ASCII 大小写不敏感 + 父目录多词 AND
        let r_mix = cat.search("media mp3", 10, None).unwrap();
        assert_eq!(r_mix.items.len(), 1);
        assert!(r_mix.items[0].name.ends_with(".mp3"));
        let r_ascii = cat.search("onering", 10, None).unwrap();
        assert_eq!(r_ascii.items.len(), 1);
        assert_eq!(r_ascii.items[0].name, "OneRing_Engine.rs");

        // 取消标志立即中断
        let cancel = AtomicBool::new(true);
        assert!(cat.search("简历", 10, Some(&cancel)).is_err());

        // 损坏/魔数错误/截断文件拒绝加载（供回退 SQLite）
        let bad = dir.path().join("bad.bin");
        fs::write(&bad, b"BADMAGIC12345678901234567890123456").unwrap();
        assert!(MappedMemCatalog::open(&bad).is_err());
        let mut trunc = fs::read(&snap).unwrap();
        trunc.truncate(trunc.len() - 10);
        fs::write(&bad, trunc).unwrap();
        assert!(MappedMemCatalog::open(&bad).is_err());

        // 若通过环境变量指定真实 catalog_mem.bin，顺带执行一次只读耗时基准验证（不硬编码个人路径）
        if let Some(real_path) = std::env::var_os("ONERING_BENCH_FBMEM") {
            let p = PathBuf::from(real_path);
            if p.is_file() {
                let t_open = Instant::now();
                let real_cat = MappedMemCatalog::open(&p).unwrap();
                let open_ms = t_open.elapsed().as_secs_f64() * 1000.0;
                for kw in ["简历", "但是", "onering", "jl"] {
                    let resp = real_cat.search(kw, 12, None).unwrap();
                    println!(
                        "[bench fbmem] open={open_ms:.1}ms kw='{kw}' hits={} elapsed={:.2}ms",
                        resp.items.len(),
                        resp.elapsed_ms
                    );
                }
            }
        }
    }
}
