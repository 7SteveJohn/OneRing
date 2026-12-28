use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::UNIX_EPOCH;
use windows::core::{Interface, BSTR, HSTRING, PCWSTR, VARIANT};
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IDispatch, IPersistFile, IServiceProvider,
    CLSCTX_ALL, CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::{
    IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellLinkW, IShellWindows,
    ShellExecuteW, ShellLink, ShellWindows, SID_STopLevelBrowser, SLGP_RAWPATH, SVGIO_BACKGROUND,
    SWC_DESKTOP, SWFO_NEEDDISPATCH,
};
use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, SW_SHOWNORMAL};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedShortcut {
    pub target_path: String,
    pub args: String,
    pub working_dir: String,
    pub icon_location: Option<String>,
    pub icon_index: i32,
}

#[derive(Debug, Clone)]
struct CachedShortcut {
    mtime_secs: u64,
    resolved: ResolvedShortcut,
}

fn shortcut_cache() -> &'static Mutex<HashMap<String, CachedShortcut>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CachedShortcut>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 归一化路径字符串：去首尾空白与双引号，斜杠统一为 `\`，移除尾部多余分隔符（盘符根除外），转小写。
pub fn normalize_path_key(raw: &str) -> String {
    let expanded = expand_env_vars(raw.trim().trim_matches('"'));
    let mut s = expanded.replace('/', r"\");
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s.to_lowercase()
}

/// 展开 Windows `%VAR%` 环境变量占位符（未定义变量保留原文）。
pub fn expand_env_vars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '%' {
            if let Some(end_offset) = chars[i + 1..].iter().position(|&c| c == '%') {
                let end = i + 1 + end_offset;
                if end > i + 1 {
                    let var_name: String = chars[i + 1..end].iter().collect();
                    if let Ok(val) = std::env::var(&var_name) {
                        out.push_str(&val);
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }

    out
}

/// 提取路径文件名（小写，例如 `notepad.exe`）。
pub fn extract_file_name_lower(raw: &str) -> Option<String> {
    let expanded = expand_env_vars(raw.trim().trim_matches('"'));
    Path::new(&expanded.replace('/', r"\"))
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_ascii_lowercase())
}

/// 解析 `.lnk` 快捷方式目标，带内存 mtime 缓存。
pub fn resolve_shortcut_cached(raw_path: &str) -> Option<ResolvedShortcut> {
    let expanded = expand_env_vars(raw_path.trim().trim_matches('"'));
    let path = Path::new(&expanded);
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if !ext.eq_ignore_ascii_case("lnk") || !path.exists() {
        return None;
    }

    let key = normalize_path_key(&expanded);
    let mtime_secs = path
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);

    if let Some(entry) = shortcut_cache().lock().get(&key) {
        if entry.mtime_secs == mtime_secs {
            return Some(entry.resolved.clone());
        }
    }

    let resolved = resolve_shortcut_com(&expanded)?;
    shortcut_cache().lock().insert(
        key,
        CachedShortcut {
            mtime_secs,
            resolved: resolved.clone(),
        },
    );
    Some(resolved)
}

fn wide_buf_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

fn resolve_shortcut_com(lnk_path: &str) -> Option<ResolvedShortcut> {
    unsafe {
        let init_hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let should_uninit = init_hr.is_ok();
        if init_hr.is_err() && init_hr != RPC_E_CHANGED_MODE {
            return None;
        }

        let result = (|| -> Option<ResolvedShortcut> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            let persist: IPersistFile = link.cast().ok()?;
            let wide_path = HSTRING::from(lnk_path);
            persist.Load(PCWSTR(wide_path.as_ptr()), STGM_READ).ok()?;

            let mut target_buf = [0u16; 1024];
            let target_ok = link
                .GetPath(&mut target_buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
                .is_ok();
            let mut target_path = if target_ok {
                expand_env_vars(&wide_buf_to_string(&target_buf))
            } else {
                String::new()
            };

            if target_path.trim().is_empty() {
                let mut fallback_buf = [0u16; 1024];
                if link
                    .GetPath(&mut fallback_buf, std::ptr::null_mut(), 0)
                    .is_ok()
                {
                    target_path = expand_env_vars(&wide_buf_to_string(&fallback_buf));
                }
            }

            let mut args_buf = [0u16; 1024];
            let args = if link.GetArguments(&mut args_buf).is_ok() {
                wide_buf_to_string(&args_buf)
            } else {
                String::new()
            };

            let mut wd_buf = [0u16; 1024];
            let working_dir = if link.GetWorkingDirectory(&mut wd_buf).is_ok() {
                expand_env_vars(&wide_buf_to_string(&wd_buf))
            } else {
                String::new()
            };

            let mut icon_buf = [0u16; 1024];
            let mut icon_index: i32 = 0;
            let icon_location = if link.GetIconLocation(&mut icon_buf, &mut icon_index).is_ok() {
                let s = expand_env_vars(&wide_buf_to_string(&icon_buf));
                if s.trim().is_empty() {
                    None
                } else {
                    Some(s)
                }
            } else {
                None
            };

            Some(ResolvedShortcut {
                target_path,
                args,
                working_dir,
                icon_location,
                icon_index,
            })
        })();

        if should_uninit {
            CoUninitialize();
        }
        result
    }
}

/// 返回用于窗口进程归类的有效目标可执行文件路径。
pub fn resolve_match_target(raw_target: &str, explicit_match_exe: Option<&str>) -> String {
    if let Some(m) = explicit_match_exe {
        if !m.trim().is_empty() {
            return expand_env_vars(m.trim().trim_matches('"'));
        }
    }
    let expanded = expand_env_vars(raw_target.trim().trim_matches('"'));
    if let Some(resolved) = resolve_shortcut_cached(&expanded) {
        if !resolved.target_path.trim().is_empty() {
            return resolved.target_path;
        }
    }
    expanded
}

/// 判断目标是否为绝对本地文件系统路径（不含 URI scheme）。
fn is_local_absolute_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return bytes[2] == b'\\' || bytes[2] == b'/';
    }
    s.starts_with(r"\\")
}

/// 当本地 `.exe`/`.ico`/`.dll` 路径位于版本化子目录中（如 `QQMusic\QQMusic2290.1.2.3\QQMusic.exe`）且因软件自动升级失效时，
/// 仅在父目录直接子目录中单层查找同名文件并返回最优新路径。
pub fn relocate_versioned_file_path(raw_path: &str) -> Option<String> {
    let expanded = expand_env_vars(raw_path.trim().trim_matches('"'));
    if expanded.is_empty() || !is_local_absolute_path(&expanded) {
        return None;
    }
    let path = Path::new(&expanded);
    if path.exists() {
        return None;
    }
    let ext = path.extension().and_then(|e| e.to_str())?;
    if !ext.eq_ignore_ascii_case("exe")
        && !ext.eq_ignore_ascii_case("ico")
        && !ext.eq_ignore_ascii_case("dll")
    {
        return None;
    }
    let file_name = path.file_name()?.to_str()?;
    let version_dir = path.parent()?;
    let ver_dir_name = version_dir.file_name()?.to_str()?;
    // 仅对目录名包含数字的版本化子目录执行重定位，避免误扫普通目录
    if !ver_dir_name.bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    let app_root = version_dir.parent()?;
    if !app_root.is_dir() {
        return None;
    }

    let prefix_len = ver_dir_name
        .bytes()
        .position(|b| b.is_ascii_digit())
        .unwrap_or(0);
    let orig_prefix = ver_dir_name[..prefix_len].to_ascii_lowercase();

    let mut candidates: Vec<(bool, std::time::SystemTime, String, PathBuf)> = Vec::new();
    let entries = std::fs::read_dir(app_root).ok()?;
    for entry in entries.flatten() {
        let dir_path = entry.path();
        if !dir_path.is_dir() {
            continue;
        }
        let sibling_name = entry.file_name().to_string_lossy().into_owned();
        let cand_file = dir_path.join(file_name);
        if !cand_file.is_file() {
            continue;
        }
        let prefix_match = !orig_prefix.is_empty()
            && sibling_name.to_ascii_lowercase().starts_with(&orig_prefix);
        let mtime = cand_file
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        candidates.push((prefix_match, mtime, sibling_name, cand_file));
    }

    candidates.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.to_ascii_lowercase().cmp(&a.2.to_ascii_lowercase()))
    });
    candidates
        .into_iter()
        .next()
        .map(|(_, _, _, p)| p.to_string_lossy().into_owned())
}

/// 仅对 `.exe` 执行版本化子目录重定位。
pub fn relocate_versioned_exe_path(raw_path: &str) -> Option<String> {
    let expanded = expand_env_vars(raw_path.trim().trim_matches('"'));
    let ext = Path::new(&expanded).extension().and_then(|e| e.to_str())?;
    if !ext.eq_ignore_ascii_case("exe") {
        return None;
    }
    relocate_versioned_file_path(&expanded)
}

fn strip_shortcut_copy_suffix_once(s: &str) -> Option<&str> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    // 1. 剥离中英文「- 快捷方式 / - Shortcut」后缀
    for suf in [" - 快捷方式", "- 快捷方式", " - shortcut", "- shortcut"] {
        let low = t.to_ascii_lowercase();
        if low.ends_with(&suf.to_ascii_lowercase()) {
            let cut = t.len().checked_sub(suf.len())?;
            if t.is_char_boundary(cut) {
                let rest = t[..cut].trim();
                if !rest.is_empty() {
                    return Some(rest);
                }
            }
        }
    }
    // 2. 剥离半角/全角括号纯数字副本后缀，如 `(2)` / `（2）`
    for (open, close) in [('(', ')'), ('（', '）')] {
        if let Some(without_close) = t.strip_suffix(close) {
            if let Some(pos) = without_close.rfind(open) {
                let inner = without_close[pos + open.len_utf8()..].trim();
                if !inner.is_empty() && inner.bytes().all(|b| b.is_ascii_digit()) {
                    let rest = without_close[..pos].trim();
                    if !rest.is_empty() {
                        return Some(rest);
                    }
                }
            }
        }
    }
    // 3. 剥离尾部空格 + 纯数字编号（如 `"QQ音乐 2"` -> `"QQ音乐"`）
    if let Some((prefix, num)) = t.rsplit_once(' ') {
        let num_trim = num.trim();
        let prefix_trim = prefix.trim();
        if !prefix_trim.is_empty()
            && !num_trim.is_empty()
            && num_trim.bytes().all(|b| b.is_ascii_digit())
        {
            return Some(prefix_trim);
        }
    }
    None
}

/// 从快捷方式文件名 stem 派生去重检索候选（原名优先，依次剥离编号与「- 快捷方式」副本后缀）。
pub fn derive_shortcut_search_stems(stem: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = stem.trim().to_string();
    if cur.is_empty() {
        return out;
    }
    out.push(cur.clone());
    for _ in 0..4 {
        let Some(next) = strip_shortcut_copy_suffix_once(&cur).map(str::to_string) else {
            break;
        };
        if out.iter().any(|existing| existing.eq_ignore_ascii_case(&next)) {
            break;
        }
        out.push(next.clone());
        cur = next;
    }
    out
}

fn is_symlink_or_reparse_dir(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            return (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0;
        }
    }
    false
}

fn shortcut_points_to_existing_target(lnk_path: &Path) -> bool {
    let lnk_str = lnk_path.to_string_lossy();
    let Some(resolved) = resolve_shortcut_cached(&lnk_str) else {
        return false;
    };
    let target = resolved.target_path.trim();
    if !target.is_empty() {
        return Path::new(target).exists() || relocate_versioned_file_path(target).is_some();
    }
    // 无 target_path 的 UWP/Store 快捷方式只要 icon_location 有效或自身文件存在即视为可用
    if let Some(ref loc) = resolved.icon_location {
        let clean = expand_env_vars(loc.trim().trim_matches('"'));
        if !clean.is_empty() && (Path::new(&clean).exists() || relocate_versioned_file_path(&clean).is_some()) {
            return true;
        }
    }
    false
}

/// 在给定目录列表中浅层 BFS 查找与 `orig_stem`（或剥离副本后缀后的基准名）匹配且目标有效的 `.lnk`。
/// `exclude_path` 用于排除失效的原始快捷方式自身，防止循环找回。
pub fn find_matching_shortcut_in_dirs(
    orig_stem: &str,
    dirs: &[(PathBuf, usize)],
    exclude_path: Option<&str>,
) -> Option<String> {
    let stems = derive_shortcut_search_stems(orig_stem);
    if stems.is_empty() || dirs.is_empty() {
        return None;
    }
    let exclude_key = exclude_path.map(normalize_path_key);

    // 浅层收集全部候选 .lnk（不跟随符号链接/junction，防止目录环）
    let mut found: Vec<(usize, std::time::SystemTime, PathBuf)> = Vec::new();
    let mut queue: std::collections::VecDeque<(PathBuf, usize, usize)> = std::collections::VecDeque::new();
    for (d, max_depth) in dirs {
        if d.is_dir() && !is_symlink_or_reparse_dir(d) {
            queue.push_back((d.clone(), 0, *max_depth));
        }
    }

    let mut visited_dirs: std::collections::HashSet<String> = std::collections::HashSet::new();
    while let Some((cur_dir, depth, max_depth)) = queue.pop_front() {
        let dir_key = normalize_path_key(&cur_dir.to_string_lossy());
        if !visited_dirs.insert(dir_key) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&cur_dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                if depth < max_depth && !is_symlink_or_reparse_dir(&p) {
                    queue.push_back((p, depth + 1, max_depth));
                }
                continue;
            }
            let is_lnk = p
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
            if !is_lnk {
                continue;
            }
            let p_str = p.to_string_lossy().into_owned();
            if exclude_key
                .as_deref()
                .is_some_and(|ex| normalize_path_key(&p_str) == ex)
            {
                continue;
            }
            let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(priority) = stems.iter().position(|c| c.eq_ignore_ascii_case(stem)) else {
                continue;
            };
            if !shortcut_points_to_existing_target(&p) {
                continue;
            }
            let mtime = p
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            found.push((priority, mtime, p));
        }
    }

    found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
    found
        .into_iter()
        .next()
        .map(|(_, _, p)| p.to_string_lossy().into_owned())
}

/// 当 `.lnk` 快捷方式被删除/被更新替换为新副本（如 `QQ音乐 2.lnk` -> 开始菜单 `QQ音乐.lnk`），
/// 或原 `.lnk` 内目标已彻底失效时，在原目录与系统开始菜单中浅层找回最新有效的同名 `.lnk`。
pub fn relocate_missing_shortcut_path(raw_path: &str) -> Option<String> {
    let expanded = expand_env_vars(raw_path.trim().trim_matches('"'));
    if expanded.is_empty() {
        return None;
    }
    let path = Path::new(&expanded);
    let is_lnk = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
    if !is_lnk {
        return None;
    }
    let orig_stem = path.file_stem()?.to_str()?;

    let mut search_dirs: Vec<(PathBuf, usize)> = Vec::new();
    if let Some(parent) = path.parent() {
        if parent.is_dir() {
            search_dirs.push((parent.to_path_buf(), 0));
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let user_sm = PathBuf::from(appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs");
        if user_sm.is_dir() {
            search_dirs.push((user_sm, 3));
        }
    }
    if let Some(prog_data) = std::env::var_os("ProgramData") {
        let sys_sm = PathBuf::from(prog_data)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs");
        if sys_sm.is_dir() {
            search_dirs.push((sys_sm, 3));
        }
    }

    find_matching_shortcut_in_dirs(orig_stem, &search_dirs, Some(&expanded))
}

/// 校验启动目标：空串拦截；本地绝对路径先做存在性校验，防止 Explorer 异步委派时静默吞错或弹窗。
fn validate_launch_target(expanded_target: &str) -> Result<(), String> {
    if expanded_target.trim().is_empty() {
        return Err("目标路径为空".to_string());
    }
    if is_local_absolute_path(expanded_target) && !Path::new(expanded_target).exists() {
        return Err(format!("目标不存在: {expanded_target}"));
    }
    Ok(())
}

/// 通过桌面壳 `explorer.exe` COM 委派启动（`IShellWindows` -> `SWC_DESKTOP` -> `IShellDispatch2`），
/// 使子进程父进程为 `explorer.exe`，彻底切断权限令牌、Job Object 与环境变量继承。
fn shell_open_via_explorer(
    target: &str,
    args: Option<&str>,
    working_dir: Option<&str>,
) -> Result<(), String> {
    unsafe {
        if GetShellWindow().0.is_null() {
            return Err("未检测到桌面壳窗口".to_string());
        }

        let init_hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let should_uninit = init_hr.is_ok();
        if init_hr.is_err() && init_hr != RPC_E_CHANGED_MODE {
            return Err(format!("COM 初始化失败: {init_hr:?}"));
        }

        let res = (|| -> Result<(), String> {
            let shell_windows: IShellWindows =
                CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)
                    .or_else(|_| CoCreateInstance(&ShellWindows, None, CLSCTX_ALL))
                    .map_err(|e| format!("获取 IShellWindows 失败: {e}"))?;

            let empty = VARIANT::default();
            let mut hwnd_val: i32 = 0;
            let disp = shell_windows
                .FindWindowSW(
                    &empty,
                    &empty,
                    SWC_DESKTOP,
                    &mut hwnd_val,
                    SWFO_NEEDDISPATCH,
                )
                .map_err(|e| format!("定位桌面窗口失败: {e}"))?;

            let sp: IServiceProvider = disp
                .cast()
                .map_err(|e| format!("转换 IServiceProvider 失败: {e}"))?;
            let browser: IShellBrowser = sp
                .QueryService(&SID_STopLevelBrowser)
                .map_err(|e| format!("查询 IShellBrowser 失败: {e}"))?;
            let view = browser
                .QueryActiveShellView()
                .map_err(|e| format!("获取桌面 ShellView 失败: {e}"))?;
            let bg_disp: IDispatch = view
                .GetItemObject(SVGIO_BACKGROUND)
                .map_err(|e| format!("获取桌面背景对象失败: {e}"))?;
            let folder_view: IShellFolderViewDual = bg_disp
                .cast()
                .map_err(|e| format!("转换 IShellFolderViewDual 失败: {e}"))?;
            let app_disp = folder_view
                .Application()
                .map_err(|e| format!("获取 Shell Application 失败: {e}"))?;
            let shell_dispatch: IShellDispatch2 = app_disp
                .cast()
                .map_err(|e| format!("转换 IShellDispatch2 失败: {e}"))?;

            let vargs = args
                .filter(|a| !a.is_empty())
                .map(|a| VARIANT::from(BSTR::from(a)))
                .unwrap_or_default();
            let vdir = working_dir
                .filter(|d| !d.trim().is_empty())
                .map(|d| VARIANT::from(BSTR::from(d)))
                .unwrap_or_default();
            let vop = VARIANT::from(BSTR::from("open"));
            let vshow = VARIANT::from(SW_SHOWNORMAL.0);

            shell_dispatch
                .ShellExecute(&BSTR::from(target), &vargs, &vdir, &vop, &vshow)
                .map_err(|e| format!("Explorer 委派启动失败: {e}"))
        })();

        if should_uninit {
            CoUninitialize();
        }
        res
    }
}

/// 优先通过 `explorer.exe` 委派启动 `.exe` / `.lnk` / 文件 / 文件夹 / 受控 URI；
/// 若桌面壳不可用，自动回退直接调用 `ShellExecuteW`。
pub fn shell_open(
    target: &str,
    args: Option<&str>,
    working_dir: Option<&str>,
) -> Result<(), String> {
    let raw_expanded_target = expand_env_vars(target.trim().trim_matches('"'));
    let expanded_args = args.map(expand_env_vars);
    let mut expanded_dir = working_dir
        .filter(|d| !d.trim().is_empty())
        .map(expand_env_vars);

    let expanded_target = if is_local_absolute_path(&raw_expanded_target) {
        let p = Path::new(&raw_expanded_target);
        let is_lnk = p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
        if !p.exists() {
            if let Some(relocated) = relocate_versioned_exe_path(&raw_expanded_target) {
                let old_parent_key = p
                    .parent()
                    .map(|d| normalize_path_key(&d.to_string_lossy()));
                if let (Some(old_dir_key), Some(cur_dir)) = (old_parent_key, expanded_dir.as_deref())
                {
                    if normalize_path_key(cur_dir) == old_dir_key {
                        expanded_dir = Path::new(&relocated)
                            .parent()
                            .map(|d| d.to_string_lossy().into_owned());
                    }
                }
                relocated
            } else if is_lnk {
                relocate_missing_shortcut_path(&raw_expanded_target)
                    .unwrap_or(raw_expanded_target)
            } else {
                raw_expanded_target
            }
        } else if is_lnk {
            // .lnk 文件仍在但内部目标已失效时，优先尝试版本目录重定位或从开始菜单找回同名有效 .lnk
            if let Some(resolved) = resolve_shortcut_cached(&raw_expanded_target) {
                let inner_target = resolved.target_path.trim();
                if !inner_target.is_empty() && !Path::new(inner_target).exists() {
                    if let Some(reloc_exe) = relocate_versioned_exe_path(inner_target) {
                        expanded_dir = Path::new(&reloc_exe)
                            .parent()
                            .map(|d| d.to_string_lossy().into_owned());
                        reloc_exe
                    } else {
                        relocate_missing_shortcut_path(&raw_expanded_target)
                            .unwrap_or(raw_expanded_target)
                    }
                } else {
                    raw_expanded_target
                }
            } else {
                raw_expanded_target
            }
        } else {
            raw_expanded_target
        }
    } else {
        raw_expanded_target
    };

    validate_launch_target(&expanded_target)?;

    if shell_open_via_explorer(
        &expanded_target,
        expanded_args.as_deref(),
        expanded_dir.as_deref(),
    )
    .is_ok()
    {
        return Ok(());
    }

    let verb = HSTRING::from("open");
    let target_w = HSTRING::from(expanded_target.as_str());
    let args_w = expanded_args.as_deref().map(HSTRING::from);
    let dir_w = expanded_dir.as_deref().map(HSTRING::from);

    let hinst = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(target_w.as_ptr()),
            args_w.as_ref().map_or(PCWSTR::null(), |s| PCWSTR(s.as_ptr())),
            dir_w.as_ref().map_or(PCWSTR::null(), |s| PCWSTR(s.as_ptr())),
            SW_SHOWNORMAL,
        )
    };

    // ShellExecuteW 返回值 <= 32 表示调用失败
    let code = hinst.0 as isize;
    if code <= 32 {
        Err(format!("启动失败 (ShellExecuteW 错误码 {code}): {expanded_target}"))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_path_key_handles_quotes_slashes_and_case() {
        assert_eq!(
            normalize_path_key(r#"  "C:/Program Files/App/app.exe/" "#),
            r"c:\program files\app\app.exe"
        );
        assert_eq!(normalize_path_key(r"C:\"), r"c:\");
    }

    #[test]
    fn expand_env_vars_replaces_known_and_keeps_unknown() {
        std::env::set_var("ONERING_TEST_DIR", r"D:\Sample");
        let out = expand_env_vars(r"%ONERING_TEST_DIR%\%ONERING_UNKNOWN_XYZ%\tool.exe");
        assert_eq!(out, r"D:\Sample\%ONERING_UNKNOWN_XYZ%\tool.exe");
        std::env::remove_var("ONERING_TEST_DIR");
    }

    #[test]
    fn extract_file_name_lower_works() {
        assert_eq!(
            extract_file_name_lower(r#""C:\Windows\System32\Notepad.EXE""#).as_deref(),
            Some("notepad.exe")
        );
        assert_eq!(
            extract_file_name_lower("calculatorapp.exe").as_deref(),
            Some("calculatorapp.exe")
        );
    }

    #[test]
    fn resolve_shortcut_cached_parses_real_system_lnk() {
        let candidates = [
            r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Accessories\Notepad.lnk",
            r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\System Tools\Command Prompt.lnk",
            r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Administrative Tools\Task Manager.lnk",
        ];
        let existing = candidates.iter().find(|p| Path::new(p).exists());
        if let Some(lnk) = existing {
            let resolved = resolve_shortcut_cached(lnk);
            assert!(
                resolved.as_ref().is_some_and(|r| !r.target_path.is_empty()),
                "failed to resolve real shortcut {lnk}"
            );
            // 第二次调用应命中内存缓存并返回相同结果
            assert_eq!(resolved, resolve_shortcut_cached(lnk));
        }
    }

    #[test]
    fn validate_launch_target_checks_empty_and_missing_local_paths() {
        assert!(validate_launch_target("").is_err());
        assert!(validate_launch_target("   ").is_err());
        assert!(validate_launch_target(r"Z:\NonExistentOneRingPath\app.exe").is_err());
        assert!(validate_launch_target("Z:/NonExistentOneRingPath/app.exe").is_err());

        // URI 与命令名应放行
        assert!(validate_launch_target("https://github.com/7SteveJohn/OneRing/releases").is_ok());
        assert!(validate_launch_target("http://localhost:8080/test").is_ok());
        assert!(validate_launch_target("ms-settings:display").is_ok());
        assert!(validate_launch_target(r"shell:AppsFolder\Demo").is_ok());
        assert!(validate_launch_target("notepad.exe").is_ok());

        // 存在的真实临时文件应放行
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let path_str = tmp.path().to_string_lossy().to_string();
        assert!(validate_launch_target(&path_str).is_ok());
    }

    #[test]
    fn relocate_versioned_exe_path_finds_upgraded_sibling_dir() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("QQMusic");
        let new_ver = root.join("QQMusic2293.15.52.04");
        let other_dir = root.join("Other123");
        std::fs::create_dir_all(&new_ver).unwrap();
        std::fs::create_dir_all(&other_dir).unwrap();
        let new_exe = new_ver.join("QQMusic.exe");
        let other_exe = other_dir.join("QQMusic.exe");
        std::fs::write(&other_exe, b"other").unwrap();
        std::fs::write(&new_exe, b"new").unwrap();

        let old_exe = root.join("QQMusic2200.1.0.0").join("QQMusic.exe");
        assert_eq!(
            relocate_versioned_exe_path(&old_exe.to_string_lossy()),
            Some(new_exe.to_string_lossy().into_owned())
        );

        // 已存在路径不做重定位
        assert_eq!(
            relocate_versioned_exe_path(&new_exe.to_string_lossy()),
            None
        );

        // 非版本化普通父目录（无数字）不做重定位
        let plain_root = dir.path().join("PlainApp");
        let plain_other = plain_root.join("bin2");
        std::fs::create_dir_all(&plain_other).unwrap();
        std::fs::write(plain_other.join("tool.exe"), b"x").unwrap();
        let plain_missing = plain_root.join("bin").join("tool.exe");
        assert_eq!(
            relocate_versioned_exe_path(&plain_missing.to_string_lossy()),
            None
        );
    }

    #[test]
    fn derive_shortcut_search_stems_and_find_missing_shortcut_work() {
        assert_eq!(
            derive_shortcut_search_stems("QQ音乐 2"),
            vec!["QQ音乐 2".to_string(), "QQ音乐".to_string()]
        );
        let derived = derive_shortcut_search_stems("应用 (2) - 快捷方式");
        assert!(derived.contains(&"应用 (2) - 快捷方式".to_string()));
        assert!(derived.contains(&"应用 (2)".to_string()));
        assert!(derived.contains(&"应用".to_string()));

        // 验证缺失的 QQ音乐 2.lnk 可在真实本机目录结构风格的临时开始菜单中被找回
        let sm_candidates = [
            r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs",
            r"C:\Users\Public",
        ];
        if Path::new(sm_candidates[0]).exists() {
            // 仅做无副作用的合成路径匹配（只在 tempdir 测写入）
            let dir = tempfile::tempdir().unwrap();
            let sub = dir.path().join("腾讯软件").join("QQ音乐");
            std::fs::create_dir_all(&sub).unwrap();
            let real_lnk_src = PathBuf::from(
                r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Accessories\Notepad.lnk",
            );
            if real_lnk_src.exists() {
                let target_lnk = sub.join("QQ音乐.lnk");
                std::fs::copy(&real_lnk_src, &target_lnk).unwrap();
                let found = find_matching_shortcut_in_dirs(
                    "QQ音乐 2",
                    &[(dir.path().to_path_buf(), 3)],
                    None,
                );
                assert_eq!(found, Some(target_lnk.to_string_lossy().into_owned()));
            }
        }
    }
}
