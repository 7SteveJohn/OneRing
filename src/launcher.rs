use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;
use std::time::UNIX_EPOCH;
use windows::core::{Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellExecuteW, ShellLink, SLGP_RAWPATH};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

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

/// 通过 `ShellExecuteW` 启动 `.exe` / `.lnk` / 文件 / 文件夹 / 受控 URI。
pub fn shell_open(
    target: &str,
    args: Option<&str>,
    working_dir: Option<&str>,
) -> Result<(), String> {
    let expanded_target = expand_env_vars(target.trim().trim_matches('"'));
    if expanded_target.is_empty() {
        return Err("目标路径为空".to_string());
    }

    let verb = HSTRING::from("open");
    let target_w = HSTRING::from(expanded_target.as_str());
    let args_w = args.map(|a| HSTRING::from(expand_env_vars(a)));
    let dir_w = working_dir
        .filter(|d| !d.trim().is_empty())
        .map(|d| HSTRING::from(expand_env_vars(d)));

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
}
