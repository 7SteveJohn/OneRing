use crate::config::{is_portable_mode, normalize_mirror_prefix};
use crate::launcher;
use serde::Deserialize;
use std::cmp::Ordering as CmpOrdering;
use std::ffi::c_void;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::GetLastError;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts, ERROR_WINHTTP_CANNOT_CONNECT,
    ERROR_WINHTTP_NAME_NOT_RESOLVED, ERROR_WINHTTP_REDIRECT_FAILED, ERROR_WINHTTP_SECURE_FAILURE,
    ERROR_WINHTTP_TIMEOUT, URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_REFRESH, WINHTTP_FLAG_SECURE,
    WINHTTP_INTERNET_SCHEME_HTTP, WINHTTP_INTERNET_SCHEME_HTTPS, WINHTTP_OPEN_REQUEST_FLAGS,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP,
    WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};
use windows::Win32::Security::Cryptography::{
    BCryptCloseAlgorithmProvider, BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash,
    BCryptGetProperty, BCryptHashData, BCryptOpenAlgorithmProvider, BCRYPT_ALG_HANDLE,
    BCRYPT_HASH_HANDLE, BCRYPT_OBJECT_LENGTH, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS,
    BCRYPT_SHA256_ALGORITHM,
};

pub const GITHUB_RELEASES_LATEST_API: &str =
    "https://api.github.com/repos/7SteveJohn/OneRing/releases/latest";
pub const GITHUB_RELEASES_LATEST_PAGE: &str =
    "https://github.com/7SteveJohn/OneRing/releases/latest";

const MAX_RELEASE_JSON_BYTES: usize = 2 * 1024 * 1024;
const DOWNLOAD_CHUNK_BYTES: usize = 64 * 1024;
const PROGRESS_THROTTLE_BYTES: u64 = 64 * 1024;
const PROGRESS_THROTTLE_INTERVAL: Duration = Duration::from_millis(80);
const UPDATE_SUBDIR_NAME: &str = "OneRing-Update";

pub fn current_version_str() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallMode {
    Installer,
    Portable,
}

impl InstallMode {
    pub fn label(self) -> &'static str {
        match self {
            InstallMode::Installer => "安装版",
            InstallMode::Portable => "便携版",
        }
    }
}

pub fn detect_install_mode() -> InstallMode {
    if is_portable_mode() {
        InstallMode::Portable
    } else {
        InstallMode::Installer
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let without_v = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        let without_build = without_v.split('+').next()?.trim();
        let (core, pre) = match without_build.split_once('-') {
            Some((c, p)) => {
                let p_trim = p.trim();
                if p_trim.is_empty() {
                    return None;
                }
                (c, Some(p_trim.to_string()))
            }
            None => (without_build, None),
        };
        let mut parts = core.split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = parts.next()?.parse::<u64>().ok()?;
        let patch = parts.next()?.parse::<u64>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }

    pub fn core_string(&self) -> String {
        format!("{}.{}.{}", self.major, self.minor, self.patch)
    }

    pub fn display_string(&self) -> String {
        match &self.pre {
            Some(pre) => format!("{}.{}.{}-{pre}", self.major, self.minor, self.patch),
            None => self.core_string(),
        }
    }
}

fn cmp_prerelease(a: &str, b: &str) -> CmpOrdering {
    let mut ia = a.split('.');
    let mut ib = b.split('.');
    loop {
        match (ia.next(), ib.next()) {
            (None, None) => return CmpOrdering::Equal,
            (None, Some(_)) => return CmpOrdering::Less,
            (Some(_), None) => return CmpOrdering::Greater,
            (Some(sa), Some(sb)) => {
                let ord = match (sa.parse::<u64>(), sb.parse::<u64>()) {
                    (Ok(na), Ok(nb)) => na.cmp(&nb),
                    (Ok(_), Err(_)) => CmpOrdering::Less,
                    (Err(_), Ok(_)) => CmpOrdering::Greater,
                    (Err(_), Err(_)) => sa.cmp(sb),
                };
                if ord != CmpOrdering::Equal {
                    return ord;
                }
            }
        }
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        let core_ord = self
            .major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch));
        if core_ord != CmpOrdering::Equal {
            return core_ord;
        }
        match (&self.pre, &other.pre) {
            (None, None) => CmpOrdering::Equal,
            (None, Some(_)) => CmpOrdering::Greater,
            (Some(_), None) => CmpOrdering::Less,
            (Some(a), Some(b)) => cmp_prerelease(a, b),
        }
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
    pub size: u64,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub version: SemVer,
    pub html_url: String,
    pub body: String,
    pub installer_asset: Option<ReleaseAsset>,
    pub portable_asset: Option<ReleaseAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    UpToDate {
        current: SemVer,
        latest: SemVer,
    },
    UpdateAvailable {
        current: SemVer,
        release: ReleaseInfo,
        mode: InstallMode,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct DownloadProgress {
    pub downloaded: u64,
    pub total: Option<u64>,
    pub using_mirror: bool,
}

#[derive(Debug, Deserialize)]
struct RawRelease {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<RawAsset>,
}

#[derive(Debug, Deserialize)]
struct RawAsset {
    #[serde(default)]
    name: String,
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

/// 严格解析 GitHub Release 资产 `digest` 字段（要求 `"sha256:<64位十六进制>"`）。
pub fn parse_sha256_digest(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    let hex_part = text
        .strip_prefix("sha256:")
        .or_else(|| {
            if text.len() > 7 && text[..7].eq_ignore_ascii_case("sha256:") {
                Some(&text[7..])
            } else {
                None
            }
        })?;
    let trimmed = hex_part.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

fn pick_asset(
    assets: &[ReleaseAsset],
    exact_name: &str,
    prefix: &str,
    suffix: &str,
) -> Option<ReleaseAsset> {
    assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(exact_name))
        .or_else(|| {
            let p_low = prefix.to_ascii_lowercase();
            let s_low = suffix.to_ascii_lowercase();
            assets.iter().find(|a| {
                let n = a.name.to_ascii_lowercase();
                n.starts_with(&p_low) && n.ends_with(&s_low)
            })
        })
        .cloned()
}

/// 解析 GitHub `releases/latest` JSON 响应。
pub fn parse_release_json(json_text: &str) -> Result<ReleaseInfo, String> {
    let raw: RawRelease =
        serde_json::from_str(json_text).map_err(|e| format!("解析发布信息 JSON 失败：{e}"))?;
    let version = SemVer::parse(&raw.tag_name)
        .ok_or_else(|| format!("无法解析远端版本号：{}", raw.tag_name))?;
    let core = version.core_string();

    let assets: Vec<ReleaseAsset> = raw
        .assets
        .into_iter()
        .filter(|a| !a.name.trim().is_empty() && !a.browser_download_url.trim().is_empty())
        .map(|a| ReleaseAsset {
            name: a.name.trim().to_string(),
            download_url: a.browser_download_url.trim().to_string(),
            size: a.size,
            sha256: parse_sha256_digest(a.digest.as_deref()),
        })
        .collect();

    let installer_name = format!("OneRing-Setup-{core}.exe");
    let portable_name = format!("OneRing-Portable-{core}.zip");
    let installer_asset = pick_asset(&assets, &installer_name, "OneRing-Setup-", ".exe");
    let portable_asset = pick_asset(&assets, &portable_name, "OneRing-Portable-", ".zip");

    let html_url = if raw.html_url.trim().is_empty() {
        GITHUB_RELEASES_LATEST_PAGE.to_string()
    } else {
        raw.html_url.trim().to_string()
    };

    Ok(ReleaseInfo {
        tag_name: raw.tag_name.trim().to_string(),
        version,
        html_url,
        body: raw.body.unwrap_or_default(),
        installer_asset,
        portable_asset,
    })
}

/// 比对当前版本与远端发布信息。
pub fn evaluate_update(
    current_raw: &str,
    release: ReleaseInfo,
    mode: InstallMode,
) -> Result<UpdateCheckOutcome, String> {
    let current =
        SemVer::parse(current_raw).ok_or_else(|| format!("无法解析当前版本号：{current_raw}"))?;
    if release.version > current {
        Ok(UpdateCheckOutcome::UpdateAvailable {
            current,
            release,
            mode,
        })
    } else {
        Ok(UpdateCheckOutcome::UpToDate {
            current,
            latest: release.version,
        })
    }
}

/// 构造下载候选列表：始终官方直连优先，仅当用户配置了合法镜像前缀时追加备用地址。
pub fn build_download_candidates(
    direct_url: &str,
    mirror_prefix: Option<&str>,
) -> Vec<(String, bool)> {
    let direct = direct_url.trim().to_string();
    let mut list = vec![(direct.clone(), false)];
    if let Some(prefix) = mirror_prefix.and_then(normalize_mirror_prefix) {
        let mirrored = format!(
            "{}/{}",
            prefix.trim_end_matches('/'),
            direct.trim_start_matches('/')
        );
        if !mirrored.eq_ignore_ascii_case(&direct) {
            list.push((mirrored, true));
        }
    }
    list
}

/// 将 Markdown 更新说明做轻量纯文本清洗，便于原生 Direct2D 文本布局展示。
pub fn format_release_notes_plain(raw_body: &str) -> String {
    let mut lines = Vec::new();
    for raw_line in raw_body.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            if lines.last().is_some_and(|l: &String| !l.is_empty()) {
                lines.push(String::new());
            }
            continue;
        }
        let cleaned = if let Some(h) = trimmed
            .strip_prefix("### ")
            .or_else(|| trimmed.strip_prefix("## "))
            .or_else(|| trimmed.strip_prefix("# "))
        {
            h.trim().to_string()
        } else if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            format!("· {}", item.trim())
        } else {
            trimmed.to_string()
        };
        let cleaned = cleaned.replace("**", "").replace('`', "");
        lines.push(cleaned);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        "此版本未附带更新说明。".to_string()
    } else {
        lines.join("\n")
    }
}

fn sanitize_filename(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
    {
        return Err(format!("非法资产文件名：{name}"));
    }
    Ok(trimmed.to_string())
}

fn bytes_to_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

/// 基于 Windows 原生 CNG `BCrypt` 的流式 SHA-256 计算器（零额外哈希 crate）。
struct Sha256Hasher {
    alg: BCRYPT_ALG_HANDLE,
    hash: BCRYPT_HASH_HANDLE,
    _hash_obj: Vec<u8>,
}

impl Sha256Hasher {
    fn new() -> Result<Self, String> {
        unsafe {
            let mut alg = BCRYPT_ALG_HANDLE::default();
            let status = BCryptOpenAlgorithmProvider(
                &mut alg,
                BCRYPT_SHA256_ALGORITHM,
                PCWSTR::null(),
                BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
            );
            if !status.is_ok() {
                return Err(format!("初始化 SHA-256 提供程序失败：0x{:08X}", status.0));
            }

            let mut obj_len_bytes = [0u8; 4];
            let mut cb_result: u32 = 0;
            let prop_status = BCryptGetProperty(
                alg,
                BCRYPT_OBJECT_LENGTH,
                Some(&mut obj_len_bytes),
                &mut cb_result,
                0,
            );
            if !prop_status.is_ok() || cb_result != 4 {
                let _ = BCryptCloseAlgorithmProvider(alg, 0);
                return Err(format!(
                    "读取 SHA-256 对象长度失败：0x{:08X}",
                    prop_status.0
                ));
            }
            let obj_len = u32::from_ne_bytes(obj_len_bytes) as usize;
            let mut hash_obj = vec![0u8; obj_len];
            let mut hash = BCRYPT_HASH_HANDLE::default();
            let create_status = BCryptCreateHash(alg, &mut hash, Some(&mut hash_obj), None, 0);
            if !create_status.is_ok() {
                let _ = BCryptCloseAlgorithmProvider(alg, 0);
                return Err(format!("创建 SHA-256 上下文失败：0x{:08X}", create_status.0));
            }

            Ok(Self {
                alg,
                hash,
                _hash_obj: hash_obj,
            })
        }
    }

    fn update(&mut self, data: &[u8]) -> Result<(), String> {
        if data.is_empty() {
            return Ok(());
        }
        let status = unsafe { BCryptHashData(self.hash, data, 0) };
        if !status.is_ok() {
            return Err(format!("计算 SHA-256 失败：0x{:08X}", status.0));
        }
        Ok(())
    }

    fn finalize(self) -> Result<String, String> {
        let mut digest = [0u8; 32];
        let status = unsafe { BCryptFinishHash(self.hash, &mut digest, 0) };
        if !status.is_ok() {
            return Err(format!("完成 SHA-256 摘要失败：0x{:08X}", status.0));
        }
        Ok(bytes_to_hex_lower(&digest))
    }
}

impl Drop for Sha256Hasher {
    fn drop(&mut self) {
        unsafe {
            if !self.hash.0.is_null() {
                let _ = BCryptDestroyHash(self.hash);
                self.hash = BCRYPT_HASH_HANDLE::default();
            }
            if !self.alg.0.is_null() {
                let _ = BCryptCloseAlgorithmProvider(self.alg, 0);
                self.alg = BCRYPT_ALG_HANDLE::default();
            }
        }
    }
}

#[cfg(test)]
pub fn sha256_bytes(data: &[u8]) -> Result<String, String> {
    let mut hasher = Sha256Hasher::new()?;
    hasher.update(data)?;
    hasher.finalize()
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("打开待校验文件失败：{e}"))?;
    let mut hasher = Sha256Hasher::new()?;
    let mut buf = vec![0u8; DOWNLOAD_CHUNK_BYTES];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("读取待校验文件失败：{e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n])?;
    }
    hasher.finalize()
}

/// 严格校验下载文件 SHA-256：缺失或校验不匹配时立即删除临时文件并拒绝安装。
pub fn verify_downloaded_file_or_delete(
    temp_path: &Path,
    final_path: &Path,
    expected_sha256: Option<&str>,
) -> Result<PathBuf, String> {
    let Some(expected) = expected_sha256
        .map(str::trim)
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    else {
        let _ = fs::remove_file(temp_path);
        return Err(
            "该发布资产缺少 SHA-256 校验摘要，为确保安全已拒绝自动安装，请前往 Release 页面手动核验。"
                .to_string(),
        );
    };

    let actual = match sha256_file(temp_path) {
        Ok(h) => h,
        Err(e) => {
            let _ = fs::remove_file(temp_path);
            return Err(e);
        }
    };

    if !actual.eq_ignore_ascii_case(expected) {
        let _ = fs::remove_file(temp_path);
        return Err(
            "安装包 SHA-256 校验失败，文件可能已损坏或被篡改，已自动清理。".to_string(),
        );
    }

    if let Err(first_err) = fs::rename(temp_path, final_path) {
        if final_path.exists() {
            let _ = fs::remove_file(final_path);
            fs::rename(temp_path, final_path).map_err(|e| {
                let _ = fs::remove_file(temp_path);
                format!("保存校验通过的安装包失败：{e}")
            })?;
        } else {
            let _ = fs::remove_file(temp_path);
            return Err(format!("保存校验通过的安装包失败：{first_err}"));
        }
    }

    Ok(final_path.to_path_buf())
}

struct WinHttpHandle(*mut c_void);

impl WinHttpHandle {
    fn from_raw(ptr: *mut c_void) -> Option<Self> {
        if ptr.is_null() {
            None
        } else {
            Some(Self(ptr))
        }
    }
}

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

struct ParsedUrl {
    host: String,
    port: u16,
    path_and_query: String,
    is_https: bool,
}

fn wide_to_string(buf: &[u16], len: u32) -> String {
    let slice_len = (len as usize).min(buf.len());
    String::from_utf16_lossy(&buf[..slice_len])
}

fn crack_url(url: &str) -> Result<ParsedUrl, String> {
    let url_w: Vec<u16> = url.encode_utf16().collect();
    let mut host_buf = vec![0u16; 256];
    let mut path_buf = vec![0u16; 2048];
    let mut extra_buf = vec![0u16; 2048];

    let mut comps = URL_COMPONENTS {
        dwStructSize: size_of::<URL_COMPONENTS>() as u32,
        lpszHostName: PWSTR(host_buf.as_mut_ptr()),
        dwHostNameLength: host_buf.len() as u32,
        lpszUrlPath: PWSTR(path_buf.as_mut_ptr()),
        dwUrlPathLength: path_buf.len() as u32,
        lpszExtraInfo: PWSTR(extra_buf.as_mut_ptr()),
        dwExtraInfoLength: extra_buf.len() as u32,
        ..Default::default()
    };

    unsafe {
        WinHttpCrackUrl(&url_w, 0, &mut comps)
            .map_err(|_| format!("无效的下载地址：{url}"))?;
    }

    let is_https = match comps.nScheme {
        WINHTTP_INTERNET_SCHEME_HTTPS => true,
        WINHTTP_INTERNET_SCHEME_HTTP => false,
        _ => return Err(format!("不支持的协议类型：{url}")),
    };

    let host = wide_to_string(&host_buf, comps.dwHostNameLength);
    if host.is_empty() {
        return Err(format!("下载地址缺少主机名：{url}"));
    }
    let path = wide_to_string(&path_buf, comps.dwUrlPathLength);
    let extra = wide_to_string(&extra_buf, comps.dwExtraInfoLength);
    let mut path_and_query = format!("{path}{extra}");
    if path_and_query.is_empty() {
        path_and_query.push('/');
    }

    Ok(ParsedUrl {
        host,
        port: comps.nPort,
        path_and_query,
        is_https,
    })
}

fn classify_winhttp_error(err_code: u32, status_code: Option<u32>) -> String {
    if let Some(code) = status_code {
        return match code {
            403 | 429 => {
                "GitHub API 请求受限（限流），请稍后重试或点击下方按钮在浏览器查看。".to_string()
            }
            404 => "未找到已发布的更新版本。".to_string(),
            500..=599 => format!("远端服务暂时不可用（HTTP {code}），请稍后重试。"),
            _ => format!("请求失败（HTTP {code}），请稍后重试。"),
        };
    }
    match err_code {
        ERROR_WINHTTP_TIMEOUT => "连接超时，请检查网络或配置下载镜像后重试。".to_string(),
        ERROR_WINHTTP_NAME_NOT_RESOLVED | ERROR_WINHTTP_CANNOT_CONNECT => {
            "无法连接到 GitHub，请检查网络连接或代理设置。".to_string()
        }
        ERROR_WINHTTP_SECURE_FAILURE => "TLS 安全连接失败，请检查系统时间或网络代理。".to_string(),
        ERROR_WINHTTP_REDIRECT_FAILED => "重定向失败（已拒绝不安全的 HTTPS 降级跳转）。".to_string(),
        _ => format!("网络请求失败（WinHTTP 错误码 {err_code}）。"),
    }
}

fn open_http_session() -> Result<WinHttpHandle, String> {
    let ua = HSTRING::from(format!("OneRing/{}", current_version_str()));
    unsafe {
        let mut h = WinHttpOpen(
            PCWSTR(ua.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if h.is_null() {
            h = WinHttpOpen(
                PCWSTR(ua.as_ptr()),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            );
        }
        let session = WinHttpHandle::from_raw(h)
            .ok_or_else(|| classify_winhttp_error(GetLastError().0, None))?;
        let _ = WinHttpSetTimeouts(session.0, 8_000, 10_000, 15_000, 20_000);
        Ok(session)
    }
}

fn send_get_request(
    session: &WinHttpHandle,
    url: &str,
    extra_headers: Option<&str>,
) -> Result<(WinHttpHandle, WinHttpHandle, u32, Option<u64>), String> {
    let parsed = crack_url(url)?;
    let host_w = HSTRING::from(parsed.host.as_str());
    let path_w = HSTRING::from(parsed.path_and_query.as_str());
    let headers_w: Option<Vec<u16>> = extra_headers.map(|h| h.encode_utf16().collect());

    unsafe {
        let conn = WinHttpHandle::from_raw(WinHttpConnect(
            session.0,
            PCWSTR(host_w.as_ptr()),
            parsed.port,
            0,
        ))
        .ok_or_else(|| classify_winhttp_error(GetLastError().0, None))?;

        let flags = if parsed.is_https {
            WINHTTP_FLAG_SECURE | WINHTTP_FLAG_REFRESH
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(WINHTTP_FLAG_REFRESH.0)
        };
        let req = WinHttpHandle::from_raw(WinHttpOpenRequest(
            conn.0,
            windows::core::w!("GET"),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        ))
        .ok_or_else(|| classify_winhttp_error(GetLastError().0, None))?;

        let policy_bytes = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP.to_ne_bytes();
        let _ = WinHttpSetOption(
            Some(req.0),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&policy_bytes),
        );

        if WinHttpSendRequest(req.0, headers_w.as_deref(), None, 0, 0, 0).is_err() {
            return Err(classify_winhttp_error(GetLastError().0, None));
        }
        if WinHttpReceiveResponse(req.0, std::ptr::null_mut()).is_err() {
            return Err(classify_winhttp_error(GetLastError().0, None));
        }

        let mut status_code: u32 = 0;
        let mut status_size = size_of::<u32>() as u32;
        let mut index: u32 = 0;
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status_code as *mut u32 as *mut c_void),
            &mut status_size,
            &mut index,
        )
        .map_err(|_| classify_winhttp_error(GetLastError().0, None))?;

        let mut len_buf = [0u16; 64];
        let mut len_bytes = (len_buf.len() * size_of::<u16>()) as u32;
        let mut len_index: u32 = 0;
        let content_length = WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_CONTENT_LENGTH,
            PCWSTR::null(),
            Some(len_buf.as_mut_ptr() as *mut c_void),
            &mut len_bytes,
            &mut len_index,
        )
        .ok()
        .and_then(|()| {
            let chars = (len_bytes as usize / size_of::<u16>()).min(len_buf.len());
            let s = String::from_utf16_lossy(&len_buf[..chars]);
            s.trim().trim_end_matches('\0').parse::<u64>().ok()
        });

        Ok((conn, req, status_code, content_length))
    }
}

fn http_get_text(url: &str, extra_headers: Option<&str>, max_bytes: usize) -> Result<String, String> {
    let session = open_http_session()?;
    let (_conn, req, status_code, _) = send_get_request(&session, url, extra_headers)?;
    if !(200..300).contains(&status_code) {
        return Err(classify_winhttp_error(0, Some(status_code)));
    }

    let mut body = Vec::new();
    let mut chunk = vec![0u8; 16 * 1024];
    loop {
        let mut available: u32 = 0;
        unsafe {
            WinHttpQueryDataAvailable(req.0, &mut available)
                .map_err(|_| classify_winhttp_error(GetLastError().0, None))?;
        }
        if available == 0 {
            break;
        }
        let to_read = (available as usize).min(chunk.len());
        let mut read: u32 = 0;
        unsafe {
            WinHttpReadData(
                req.0,
                chunk.as_mut_ptr() as *mut c_void,
                to_read as u32,
                &mut read,
            )
            .map_err(|_| classify_winhttp_error(GetLastError().0, None))?;
        }
        if read == 0 {
            break;
        }
        if body.len() + read as usize > max_bytes {
            return Err("响应内容超出安全上限，已中止解析。".to_string());
        }
        body.extend_from_slice(&chunk[..read as usize]);
    }

    String::from_utf8(body).map_err(|e| format!("响应编码不是有效 UTF-8：{e}"))
}

/// 发起一次 GitHub `releases/latest` 检查并与当前版本号比对。
pub fn check_latest_release() -> Result<UpdateCheckOutcome, String> {
    let headers = "Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n";
    let json_text = http_get_text(
        GITHUB_RELEASES_LATEST_API,
        Some(headers),
        MAX_RELEASE_JSON_BYTES,
    )?;
    let release = parse_release_json(&json_text)?;
    evaluate_update(current_version_str(), release, detect_install_mode())
}

fn download_once<F>(
    session: &WinHttpHandle,
    url: &str,
    temp_path: &Path,
    expected_size: Option<u64>,
    using_mirror: bool,
    cancel: &AtomicBool,
    on_progress: &mut F,
) -> Result<(), String>
where
    F: FnMut(DownloadProgress),
{
    let (_conn, req, status_code, content_length) = send_get_request(session, url, None)?;
    if !(200..300).contains(&status_code) {
        return Err(classify_winhttp_error(0, Some(status_code)));
    }
    let total = content_length.or(expected_size.filter(|&n| n > 0));

    let mut file = File::create(temp_path).map_err(|e| format!("创建临时下载文件失败：{e}"))?;
    let mut buf = vec![0u8; DOWNLOAD_CHUNK_BYTES];
    let mut downloaded: u64 = 0;
    let mut last_report_bytes: u64 = 0;
    let mut last_report_at = Instant::now();

    on_progress(DownloadProgress {
        downloaded: 0,
        total,
        using_mirror,
    });

    loop {
        if cancel.load(Ordering::Acquire) {
            drop(file);
            let _ = fs::remove_file(temp_path);
            return Err("已取消下载".to_string());
        }
        let mut available: u32 = 0;
        unsafe {
            if WinHttpQueryDataAvailable(req.0, &mut available).is_err() {
                let err = GetLastError().0;
                drop(file);
                let _ = fs::remove_file(temp_path);
                return Err(classify_winhttp_error(err, None));
            }
        }
        if available == 0 {
            break;
        }
        let to_read = (available as usize).min(buf.len());
        let mut read: u32 = 0;
        unsafe {
            if WinHttpReadData(
                req.0,
                buf.as_mut_ptr() as *mut c_void,
                to_read as u32,
                &mut read,
            )
            .is_err()
            {
                let err = GetLastError().0;
                drop(file);
                let _ = fs::remove_file(temp_path);
                return Err(classify_winhttp_error(err, None));
            }
        }
        if read == 0 {
            break;
        }
        if let Err(e) = file.write_all(&buf[..read as usize]) {
            drop(file);
            let _ = fs::remove_file(temp_path);
            return Err(format!("写入下载临时文件失败：{e}"));
        }
        downloaded += read as u64;
        if downloaded - last_report_bytes >= PROGRESS_THROTTLE_BYTES
            || last_report_at.elapsed() >= PROGRESS_THROTTLE_INTERVAL
        {
            last_report_bytes = downloaded;
            last_report_at = Instant::now();
            on_progress(DownloadProgress {
                downloaded,
                total,
                using_mirror,
            });
        }
    }

    if let Err(e) = file.flush().and_then(|_| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(temp_path);
        return Err(format!("刷新下载临时文件失败：{e}"));
    }
    on_progress(DownloadProgress {
        downloaded,
        total: total.or(Some(downloaded)),
        using_mirror,
    });
    Ok(())
}

/// 下载安装器并严格校验 SHA-256（直连优先，失败时按需回退用户配置的镜像前缀）。
pub fn download_and_verify_installer<F>(
    asset: &ReleaseAsset,
    mirror_prefix: Option<&str>,
    cancel: &AtomicBool,
    mut on_progress: F,
    mut on_verifying: impl FnMut(),
) -> Result<PathBuf, String>
where
    F: FnMut(DownloadProgress),
{
    if asset.sha256.is_none() {
        return Err(
            "该发布资产缺少 SHA-256 校验摘要，为确保安全已拒绝自动安装，请前往 Release 页面手动核验。"
                .to_string(),
        );
    }
    let clean_name = sanitize_filename(&asset.name)?;
    let update_dir = std::env::temp_dir().join(UPDATE_SUBDIR_NAME);
    fs::create_dir_all(&update_dir).map_err(|e| format!("创建临时更新目录失败：{e}"))?;

    let temp_path = update_dir.join(format!("{clean_name}.part"));
    let final_path = update_dir.join(&clean_name);

    let session = open_http_session()?;
    let candidates = build_download_candidates(&asset.download_url, mirror_prefix);
    let mut last_err = "未能下载安装包".to_string();

    for (url, using_mirror) in candidates {
        if cancel.load(Ordering::Acquire) {
            let _ = fs::remove_file(&temp_path);
            return Err("已取消下载".to_string());
        }
        match download_once(
            &session,
            &url,
            &temp_path,
            Some(asset.size),
            using_mirror,
            cancel,
            &mut on_progress,
        ) {
            Ok(()) => {
                on_verifying();
                return verify_downloaded_file_or_delete(
                    &temp_path,
                    &final_path,
                    asset.sha256.as_deref(),
                );
            }
            Err(e) => {
                let _ = fs::remove_file(&temp_path);
                if cancel.load(Ordering::Acquire) || e == "已取消下载" {
                    return Err("已取消下载".to_string());
                }
                last_err = if using_mirror {
                    format!("备用镜像下载失败：{e}")
                } else {
                    e
                };
            }
        }
    }

    Err(last_err)
}

/// 校验安装器路径后通过 Explorer 委派启动，确保当前主进程随后优雅退出不影响安装向导。
pub fn launch_installer(installer_path: &Path) -> Result<(), String> {
    if !installer_path.is_file() {
        return Err("安装包文件不存在或已被移除".to_string());
    }
    let is_exe = installer_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    if !is_exe {
        return Err("待启动的更新文件不是有效的 .exe 安装器".to_string());
    }
    let target = installer_path.to_string_lossy().to_string();
    launcher::shell_open(&target, None, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn semver_parse_and_compare_work() {
        let v010 = SemVer::parse("v0.1.0").unwrap();
        assert_eq!(v010, SemVer::parse("0.1.0").unwrap());
        let v011 = SemVer::parse("0.1.1").unwrap();
        let v020_pre1 = SemVer::parse("v0.2.0-beta.1").unwrap();
        let v020_pre2 = SemVer::parse("v0.2.0-beta.2").unwrap();
        let v020_pre10 = SemVer::parse("v0.2.0-beta.10").unwrap();
        let v020 = SemVer::parse("v0.2.0+build.123").unwrap();

        assert!(v010 < v011);
        assert!(v011 < v020_pre1);
        assert!(v020_pre1 < v020_pre2);
        assert!(v020_pre2 < v020_pre10);
        assert!(v020_pre10 < v020);

        assert!(SemVer::parse("").is_none());
        assert!(SemVer::parse("0.1").is_none());
        assert!(SemVer::parse("0.1.2.3").is_none());
        assert!(SemVer::parse("0.1.0-").is_none());
        assert!(SemVer::parse("abc").is_none());
    }

    #[test]
    fn parse_sha256_digest_accepts_valid_and_rejects_invalid() {
        let upper = format!("SHA256:{}", "A1B2C3D4".repeat(8));
        assert_eq!(
            parse_sha256_digest(Some(&upper)),
            Some("a1b2c3d4".repeat(8))
        );
        assert_eq!(parse_sha256_digest(None), None);
        assert_eq!(parse_sha256_digest(Some("md5:0000")), None);
        assert_eq!(parse_sha256_digest(Some("sha256:abcd")), None);
        assert_eq!(
            parse_sha256_digest(Some(&format!("sha256:{}z", "0".repeat(63)))),
            None
        );
        assert_eq!(parse_sha256_digest(Some(&"0".repeat(64))), None);
    }

    #[test]
    fn parse_release_json_and_evaluate_modes() {
        let valid_hash = "0123456789abcdef".repeat(4);
        let sample = format!(
            r####"{{
  "tag_name": "v0.2.0",
  "html_url": "https://github.com/7SteveJohn/OneRing/releases/tag/v0.2.0",
  "body": "### 新增\n- 支持检查更新",
  "assets": [
    {{
      "name": "OneRing-Setup-0.2.0.exe",
      "browser_download_url": "https://github.com/7SteveJohn/OneRing/releases/download/v0.2.0/OneRing-Setup-0.2.0.exe",
      "size": 2800000,
      "digest": "sha256:{valid_hash}"
    }},
    {{
      "name": "OneRing-Portable-0.2.0.zip",
      "browser_download_url": "https://github.com/7SteveJohn/OneRing/releases/download/v0.2.0/OneRing-Portable-0.2.0.zip",
      "size": 920000,
      "digest": "sha256:{valid_hash}"
    }}
  ]
}}"####
        );

        let info = parse_release_json(&sample).unwrap();
        assert_eq!(info.version.display_string(), "0.2.0");
        assert_eq!(
            info.installer_asset.as_ref().and_then(|a| a.sha256.as_deref()),
            Some(valid_hash.as_str())
        );
        assert_eq!(
            info.portable_asset.as_ref().map(|a| a.name.as_str()),
            Some("OneRing-Portable-0.2.0.zip")
        );

        match evaluate_update("0.1.0", info.clone(), InstallMode::Installer).unwrap() {
            UpdateCheckOutcome::UpdateAvailable { mode, .. } => {
                assert_eq!(mode, InstallMode::Installer)
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        match evaluate_update("0.1.0", info.clone(), InstallMode::Portable).unwrap() {
            UpdateCheckOutcome::UpdateAvailable { mode, .. } => {
                assert_eq!(mode, InstallMode::Portable)
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        match evaluate_update("0.2.0", info, InstallMode::Installer).unwrap() {
            UpdateCheckOutcome::UpToDate { .. } => {}
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn build_download_candidates_keeps_direct_first() {
        let direct = "https://github.com/7SteveJohn/OneRing/releases/download/v0.2.0/OneRing-Setup-0.2.0.exe";
        assert_eq!(
            build_download_candidates(direct, None),
            vec![(direct.to_string(), false)]
        );
        assert_eq!(
            build_download_candidates(direct, Some("invalid-prefix")),
            vec![(direct.to_string(), false)]
        );
        assert_eq!(
            build_download_candidates(direct, Some("https://mirror.example/")),
            vec![
                (direct.to_string(), false),
                (format!("https://mirror.example/{direct}"), true)
            ]
        );
        assert_eq!(
            build_download_candidates(direct, Some("https://mirror.example")),
            vec![
                (direct.to_string(), false),
                (format!("https://mirror.example/{direct}"), true)
            ]
        );
    }

    #[test]
    fn bcrypt_sha256_matches_nist_vectors_and_large_file() {
        assert_eq!(
            sha256_bytes(b"").unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_bytes(b"abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        let dir = tempdir().unwrap();
        let big_path = dir.path().join("big.bin");
        let payload = vec![b'x'; DOWNLOAD_CHUNK_BYTES * 2 + 123];
        fs::write(&big_path, &payload).unwrap();
        assert_eq!(
            sha256_file(&big_path).unwrap(),
            sha256_bytes(&payload).unwrap()
        );
    }

    #[test]
    fn verify_downloaded_file_enforces_sha256_and_cleans_temp_on_failure() {
        let dir = tempdir().unwrap();

        // 1. 校验通过 -> 重命名到目标文件
        let temp_ok = dir.path().join("setup.exe.part");
        let final_ok = dir.path().join("setup.exe");
        fs::write(&temp_ok, b"abc").unwrap();
        let ok_res = verify_downloaded_file_or_delete(
            &temp_ok,
            &final_ok,
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
        );
        assert_eq!(ok_res.unwrap(), final_ok);
        assert!(!temp_ok.exists());
        assert!(final_ok.is_file());

        // 2. 校验失败 -> 删除临时文件且不生成目标文件
        let temp_bad = dir.path().join("bad.exe.part");
        let final_bad = dir.path().join("bad.exe");
        fs::write(&temp_bad, b"tampered").unwrap();
        let bad_res = verify_downloaded_file_or_delete(
            &temp_bad,
            &final_bad,
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
        );
        assert!(bad_res.is_err());
        assert!(!temp_bad.exists());
        assert!(!final_bad.exists());

        // 3. 缺少 digest -> 删除临时文件且拒绝
        let temp_missing = dir.path().join("missing.exe.part");
        let final_missing = dir.path().join("missing.exe");
        fs::write(&temp_missing, b"abc").unwrap();
        let missing_res = verify_downloaded_file_or_delete(&temp_missing, &final_missing, None);
        assert!(missing_res.is_err());
        assert!(!temp_missing.exists());
        assert!(!final_missing.exists());
    }

    #[test]
    fn format_release_notes_plain_strips_markdown_markers() {
        let raw = "### 新增\n- 支持 **检查更新** 与 `BCrypt` 校验\n\n### 修复\n* 修复状态圆点颜色";
        assert_eq!(
            format_release_notes_plain(raw),
            "新增\n· 支持 检查更新 与 BCrypt 校验\n\n修复\n· 修复状态圆点颜色"
        );
        assert_eq!(format_release_notes_plain("   \n  "), "此版本未附带更新说明。");
    }
}
