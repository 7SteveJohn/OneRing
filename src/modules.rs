use crate::config::{ModuleTransport, SlotAction};
use crate::launcher;
use serde::{Deserialize, Serialize};
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ActionResult {
    pub ok: bool,
    pub code: String,
    pub message: String,
}

impl ActionResult {
    pub fn ok(code: &str, message: impl Into<String>) -> Self {
        Self {
            ok: true,
            code: code.to_string(),
            message: message.into(),
        }
    }

    pub fn err(code: &str, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            code: code.to_string(),
            message: message.into(),
        }
    }
}

/// 判断字符串是否形如 URI scheme（排除 Windows 盘符 `C:\`、`C:/` 与 UNC `\\`）。
pub fn looks_like_uri(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.starts_with(r"\\") {
        return false;
    }
    let Some((scheme, rest)) = trimmed.split_once(':') else {
        return false;
    };
    if rest.is_empty() || scheme.len() < 2 {
        return false;
    }
    scheme
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        && scheme.as_bytes()[0].is_ascii_alphabetic()
}

/// 校验 URI 协议是否属于允许的安全范围，拦截危险 scheme。
pub fn is_allowed_uri(uri: &str) -> bool {
    let trimmed = uri.trim();
    let Some((scheme, rest)) = trimmed.split_once(':') else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    let lower = scheme.to_ascii_lowercase();
    !matches!(
        lower.as_str(),
        "javascript" | "vbscript" | "data" | "blob" | "file"
    ) && lower
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

/// 统一动作分发器：执行 LaunchApp / OpenPath / ModuleAction。
pub fn dispatch_action<F>(action: &SlotAction, mut on_builtin: F) -> ActionResult
where
    F: FnMut(&str, &str) -> ActionResult,
{
    match action {
        SlotAction::LaunchApp {
            target,
            args,
            working_dir,
            ..
        } => match launcher::shell_open(target, args.as_deref(), working_dir.as_deref()) {
            Ok(()) => ActionResult::ok("launched", "已启动"),
            Err(e) => ActionResult::err("launch_failed", e),
        },
        SlotAction::OpenPath { path } => {
            if looks_like_uri(path) && !is_allowed_uri(path) {
                return ActionResult::err("uri_blocked", format!("已拦截不安全的协议: {path}"));
            }
            match launcher::shell_open(path, None, None) {
                Ok(()) => ActionResult::ok("opened", "已打开"),
                Err(e) => ActionResult::err("open_failed", e),
            }
        }
        SlotAction::ModuleAction {
            module_id,
            action: act,
            transport,
            payload: _,
        } => match transport.as_ref().unwrap_or(&ModuleTransport::Builtin) {
            ModuleTransport::Builtin => on_builtin(module_id, act),
            ModuleTransport::Uri { uri } => {
                if !is_allowed_uri(uri) {
                    return ActionResult::err("uri_blocked", format!("已拦截不安全的模块协议: {uri}"));
                }
                match launcher::shell_open(uri, None, None) {
                    Ok(()) => ActionResult::ok("module_uri_sent", format!("已向 {module_id} 触发协议动作")),
                    Err(e) => ActionResult::err("module_uri_failed", e),
                }
            }
            ModuleTransport::Cli { executable, args } => {
                let expanded = launcher::expand_env_vars(executable.trim());
                if expanded.is_empty() {
                    return ActionResult::err(
                        "module_not_installed",
                        format!("模块 {module_id} 可执行文件尚未配置"),
                    );
                }
                let has_sep = expanded.contains('\\') || expanded.contains('/');
                if has_sep && !Path::new(&expanded).exists() {
                    return ActionResult::err(
                        "module_not_installed",
                        format!("模块 {module_id} 可执行文件尚未配置或不存在: {expanded}"),
                    );
                }
                match Command::new(&expanded).args(args).spawn() {
                    Ok(_) => ActionResult::ok("module_cli_started", format!("已调用 {module_id} ({act})")),
                    Err(e) if e.kind() == ErrorKind::NotFound => ActionResult::err(
                        "module_not_installed",
                        format!("模块 {module_id} 可执行文件未在路径或 PATH 中找到: {expanded}"),
                    ),
                    Err(e) => ActionResult::err("module_cli_failed", format!("启动模块失败: {e}")),
                }
            }
            ModuleTransport::NamedPipe { pipe_name } => ActionResult::err(
                "module_not_connected",
                format!("扩展模块 {module_id} 尚未接入（预留管道 {pipe_name}）"),
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_uri_blocks_dangerous_schemes() {
        assert!(is_allowed_uri("stacky://open"));
        assert!(is_allowed_uri("example-ext://panel"));
        assert!(is_allowed_uri("ms-settings:display"));
        assert!(!is_allowed_uri("javascript:alert(1)"));
        assert!(!is_allowed_uri("file:///C:/Windows/System32/cmd.exe"));
        assert!(!is_allowed_uri("data:text/html,hi"));
        assert!(!is_allowed_uri("invalid"));

        assert!(!looks_like_uri(r"C:\Windows\explorer.exe"));
        assert!(!looks_like_uri(r"\\server\share\doc.txt"));
        assert!(looks_like_uri("JAVASCRIPT:alert(1)"));
        assert!(looks_like_uri("MS-SETTINGS:display"));
        assert!(looks_like_uri("file:///C:/a.txt"));

        let bad_open = SlotAction::OpenPath {
            path: "JAVASCRIPT:alert(1)".to_string(),
        };
        let blocked = dispatch_action(&bad_open, |_, _| ActionResult::err("unused", "unused"));
        assert!(!blocked.ok);
        assert_eq!(blocked.code, "uri_blocked");

        let missing_cli = SlotAction::ModuleAction {
            module_id: "example-tool".to_string(),
            action: "open".to_string(),
            transport: Some(ModuleTransport::Cli {
                executable: "nonexistent-onering-cli-test-xyz.exe".to_string(),
                args: vec![],
            }),
            payload: None,
        };
        let cli_res = dispatch_action(&missing_cli, |_, _| ActionResult::err("unused", "unused"));
        assert!(!cli_res.ok);
        assert_eq!(cli_res.code, "module_not_installed");
    }

    #[test]
    fn dispatch_routes_builtin_and_planned_pipe() {
        let builtin = SlotAction::ModuleAction {
            module_id: "onering".to_string(),
            action: "open-settings".to_string(),
            transport: Some(ModuleTransport::Builtin),
            payload: None,
        };
        let res = dispatch_action(&builtin, |m, a| ActionResult::ok("builtin_ok", format!("{m}:{a}")));
        assert!(res.ok);
        assert_eq!(res.message, "onering:open-settings");

        let pipe = SlotAction::ModuleAction {
            module_id: "filebutler".to_string(),
            action: "search".to_string(),
            transport: Some(ModuleTransport::NamedPipe {
                pipe_name: r"\\.\pipe\onering-filebutler".to_string(),
            }),
            payload: None,
        };
        let res2 = dispatch_action(&pipe, |_, _| ActionResult::err("unused", "unused"));
        assert!(!res2.ok);
        assert_eq!(res2.code, "module_not_connected");
    }
}
