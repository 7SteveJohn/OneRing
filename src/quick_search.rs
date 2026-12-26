use crate::config::{default_data_dir, normalize_root_path, QuickSearchConfig, SearchEngineMode};
use crate::filebutler::{SearchResponse, SearchResultItem};
use crate::launcher::expand_env_vars;
use std::collections::{HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tempfile::NamedTempFile;

const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0010;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

const SNAPSHOT_MAGIC: &[u8; 8] = b"ORQIDX01";
const SNAPSHOT_VERSION: u32 = 1;
const SNAPSHOT_HEADER_LEN: usize = 8 + 4 + 8 + 4 + 4 + 4 + 4 + 8; // 44 字节
const ENTRY_BIN_LEN: usize = 4 + 4 + 2 + 4 + 2 + 2 + 2 + 8 + 8 + 1; // 37 字节
const MAX_SNAPSHOT_FILE_BYTES: u64 = 128 * 1024 * 1024;
const SNAPSHOT_MAX_ENTRIES_HARD_CAP: usize = 300_000;

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectiveSearchEngine {
    Builtin,
    FileButler,
}

/// 根据配置模式与 FileButler `catalog.db` 可用性计算当前生效的检索引擎。
pub fn resolve_effective_engine(
    mode: SearchEngineMode,
    fb_db_exists: bool,
) -> EffectiveSearchEngine {
    match mode {
        SearchEngineMode::Builtin => EffectiveSearchEngine::Builtin,
        SearchEngineMode::FileButler => EffectiveSearchEngine::FileButler,
        SearchEngineMode::Auto => {
            if fb_db_exists {
                EffectiveSearchEngine::FileButler
            } else {
                EffectiveSearchEngine::Builtin
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct QuickSearchStatusSummary {
    pub indexed_count: usize,
    pub root_count: usize,
    pub scanning: bool,
    pub snapshot_path: PathBuf,
    pub error: Option<String>,
    pub loaded_from_snapshot: bool,
}

pub fn default_quick_index_path() -> PathBuf {
    default_data_dir().join("quick_index.bin")
}

/// 解析独立索引库 `quick_index.bin` 完整路径（纯函数，便于测试）：
/// 若 `index_dir` 非空则展开环境变量与去引号，若用户误选 `quick_index.bin` 文件本身则自动取其父目录；
/// 若为空或相对裸文件名则回退至 `default_data_dir\quick_index.bin`。
pub fn resolve_quick_index_path_with(index_dir: Option<&str>, base_data_dir: &Path) -> PathBuf {
    if let Some(raw) = index_dir {
        let expanded = expand_env_vars(raw.trim().trim_matches('"'));
        let cleaned = normalize_root_path(&expanded);
        if !cleaned.is_empty() {
            let p = PathBuf::from(cleaned);
            if p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("quick_index.bin"))
            {
                if let Some(parent) = p.parent().filter(|par| !par.as_os_str().is_empty()) {
                    return parent.join("quick_index.bin");
                }
                return base_data_dir.join("quick_index.bin");
            }
            return p.join("quick_index.bin");
        }
    }
    base_data_dir.join("quick_index.bin")
}

pub fn resolve_quick_index_path(index_dir: Option<&str>) -> PathBuf {
    if index_dir.is_none() {
        return default_quick_index_path();
    }
    resolve_quick_index_path_with(index_dir, &default_data_dir())
}

/// 按配置收集扫描根目录：开启 `include_default_roots` 时包含桌面/下载/文档/开始菜单，
/// 关闭时仅包含用户显式配置的 `extra_roots`（均做存在性检查与大小写不敏感去重）。
pub fn scan_roots_for_config(cfg: &QuickSearchConfig) -> Vec<PathBuf> {
    scan_roots_with(cfg.include_default_roots, &cfg.extra_roots)
}

pub fn scan_roots_with(include_default_roots: bool, extra_roots: &[String]) -> Vec<PathBuf> {
    let mut raw_candidates: Vec<PathBuf> = Vec::new();
    if include_default_roots {
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let base = PathBuf::from(profile);
            raw_candidates.push(base.join("Desktop"));
            raw_candidates.push(base.join("Downloads"));
            raw_candidates.push(base.join("Documents"));
        }
        if let Some(appdata) = std::env::var_os("APPDATA") {
            raw_candidates.push(
                PathBuf::from(appdata)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
            );
        }
        if let Some(progdata) = std::env::var_os("PROGRAMDATA") {
            raw_candidates.push(
                PathBuf::from(progdata)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
            );
        }
    }
    for extra in extra_roots {
        let expanded = expand_env_vars(extra.trim().trim_matches('"'));
        let cleaned = expanded.trim();
        if !cleaned.is_empty() {
            raw_candidates.push(PathBuf::from(cleaned));
        }
    }

    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for path in raw_candidates {
        if !path.is_dir() {
            continue;
        }
        let key = normalize_dir_key(&path.to_string_lossy());
        if !key.is_empty() && seen.insert(key) {
            result.push(path);
        }
    }
    result
}

/// 计算根目录列表与扫描参数的稳定签名（FNV-1a 64-bit，无随机种子）。
#[cfg(test)]
pub fn compute_roots_signature(roots: &[PathBuf], max_depth: u32, max_entries: usize) -> u64 {
    compute_roots_signature_with_mode(roots, max_depth, max_entries, true)
}

/// 计算含 `include_default_roots` 模式位的稳定签名，防止默认开关切换后误复用空目录旧快照。
pub fn compute_roots_signature_with_mode(
    roots: &[PathBuf],
    max_depth: u32,
    max_entries: usize,
    include_default_roots: bool,
) -> u64 {
    let mut keys: Vec<String> = roots
        .iter()
        .map(|p| normalize_dir_key(&p.to_string_lossy()))
        .collect();
    keys.sort();
    keys.dedup();

    let mut hash = FNV_OFFSET_BASIS;
    hash = fnv1a_update(hash, &max_depth.to_le_bytes());
    hash = fnv1a_update(hash, &(max_entries as u64).to_le_bytes());
    for k in keys {
        hash = fnv1a_update(hash, k.as_bytes());
        hash = fnv1a_update(hash, &[0xFF]);
    }
    if !include_default_roots {
        hash = fnv1a_update(hash, &[0xFE]);
    }
    hash
}

fn fnv1a_update(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

fn normalize_dir_display(raw: &str) -> String {
    normalize_root_path(raw)
}

fn normalize_dir_key(raw: &str) -> String {
    normalize_dir_display(raw).to_lowercase()
}

/// 递归扫描子目录时判断是否应当跳过噪声目录。
/// 注意：只对子目录名调用，绝不对用户显式根路径或系统开始菜单根目录本身调用，
/// 因此 `%APPDATA%\Microsoft\Windows\Start Menu\Programs` 会被天然放行。
pub fn should_skip_dir_name(name: &str) -> bool {
    if name.is_empty() || name.starts_with('.') {
        return true;
    }
    const SKIP_EXACT_ICASE: &[&str] = &[
        "node_modules",
        "target",
        "__pycache__",
        "venv",
        "dist",
        "build",
        "cache",
        "code cache",
        "gpucache",
        "temp",
        "tmp",
        "$recycle.bin",
        "system volume information",
        "windows",
        "appdata",
    ];
    SKIP_EXACT_ICASE
        .iter()
        .any(|pat| name.eq_ignore_ascii_case(pat))
}

/// 跳过所有符号链接以及目录级重解析点（如目录联接点 junction），防止循环递归；
/// 不误跳过普通文件上非 symlink 的按需云占位属性。
fn should_skip_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    let attrs = meta.file_attributes();
    (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 && (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0
}

fn system_time_to_epoch_secs(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs().min(i64::MAX as u64) as i64,
        Err(e) => -(e.duration().as_secs().min(i64::MAX as u64) as i64),
    }
}

fn find_ext_span(name: &str) -> (u16, u16) {
    let Some(dot_pos) = name.rfind('.') else {
        return (0, 0);
    };
    if dot_pos == 0 || dot_pos + 1 >= name.len() {
        return (0, 0);
    }
    let ext_len = name.len() - dot_pos;
    if dot_pos > u16::MAX as usize || ext_len > u16::MAX as usize {
        return (0, 0);
    }
    (dot_pos as u16, ext_len as u16)
}

fn classify_category_by_ext(ext: &str) -> &'static str {
    let clean = ext.trim_start_matches('.').to_ascii_lowercase();
    match clean.as_str() {
        "lnk" | "exe" | "msi" | "bat" | "cmd" | "url" => "executable",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "md" | "txt" | "rtf" | "csv" => {
            "document"
        }
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "bmp" | "ico" => "image",
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "wmv" => "video",
        "mp3" | "wav" | "flac" | "aac" | "ogg" | "m4a" => "audio",
        "zip" | "7z" | "rar" | "tar" | "gz" => "archive",
        "rs" | "py" | "js" | "ts" | "tsx" | "json" | "toml" | "html" | "css" | "sql" | "c"
        | "cpp" | "go" | "java" | "cs" => "code",
        _ => "",
    }
}

fn extract_parent_name(dir_path: &str) -> &str {
    dir_path
        .rsplit(['\\', '/'])
        .find(|s| !s.is_empty())
        .unwrap_or(dir_path)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct QuickEntry {
    dir_id: u32,
    name_off: u32,
    name_len: u16,
    name_lc_off: u32,
    name_lc_len: u16,
    ext_off: u16,
    ext_len: u16,
    size: u64,
    mtime: i64,
    is_app: bool,
}

/// 紧凑列式 Arena 内存索引，支持 1–5 ms 级本地检索与二进制快照持久化。
#[derive(Debug, Clone)]
pub struct QuickIndex {
    roots_hash: u64,
    root_count: usize,
    dir_pool: Vec<String>,
    dir_lc_pool: Vec<String>,
    name_arena: String,
    name_lc_arena: String,
    entries: Vec<QuickEntry>,
}

impl QuickIndex {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn root_count(&self) -> usize {
        self.root_count
    }

    pub fn roots_hash(&self) -> u64 {
        self.roots_hash
    }

    /// 按配置根目录与上限扫描建库（支持可选 `cancel` 标志以便退出时快速中止）。
    #[cfg(test)]
    pub fn build(
        roots: &[PathBuf],
        max_depth: u32,
        max_entries: usize,
        cancel: Option<&AtomicBool>,
    ) -> Result<Self, String> {
        Self::build_with_mode(roots, max_depth, max_entries, true, cancel)
    }

    /// 按完整配置（含 `include_default_roots` 模式位）扫描建库。
    pub fn build_with_mode(
        roots: &[PathBuf],
        max_depth: u32,
        max_entries: usize,
        include_default_roots: bool,
        cancel: Option<&AtomicBool>,
    ) -> Result<Self, String> {
        let clamped_depth = max_depth.clamp(1, 12);
        let clamped_entries = max_entries.clamp(1, SNAPSHOT_MAX_ENTRIES_HARD_CAP);
        let roots_hash = compute_roots_signature_with_mode(
            roots,
            clamped_depth,
            clamped_entries,
            include_default_roots,
        );

        let mut index = Self {
            roots_hash,
            root_count: roots.len(),
            dir_pool: Vec::new(),
            dir_lc_pool: Vec::new(),
            name_arena: String::new(),
            name_lc_arena: String::new(),
            entries: Vec::new(),
        };
        let mut seen_dirs = HashSet::new();
        let mut queue: VecDeque<(PathBuf, u32)> = VecDeque::with_capacity(roots.len() * 4);

        for root in roots {
            if !root.is_dir() {
                continue;
            }
            // 对显式根路径仍跳过重解析点目录以防根本身构成符号链接/联接点循环
            if let Ok(meta) = fs::symlink_metadata(root) {
                if should_skip_reparse(&meta) {
                    continue;
                }
            }
            queue.push_back((root.clone(), 0));
        }

        // 采用广度优先（BFS）扫描：确保所有根目录的浅层内容（如桌面与开始菜单 .lnk）
        // 优先进入索引，避免单个深层大目录耗尽 max_entries 饿死其余根目录。
        while let Some((dir_path, depth)) = queue.pop_front() {
            if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                return Err("扫描已取消".to_string());
            }
            if index.entries.len() >= clamped_entries {
                break;
            }
            let dir_display = normalize_dir_display(&dir_path.to_string_lossy());
            let dir_lc = dir_display.to_lowercase();
            if dir_lc.is_empty() || !seen_dirs.insert(dir_lc.clone()) {
                continue;
            }

            let Ok(read_dir) = fs::read_dir(&dir_path) else {
                continue;
            };
            let mut dir_id_opt: Option<u32> = None;

            for item in read_dir {
                if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                    return Err("扫描已取消".to_string());
                }
                if index.entries.len() >= clamped_entries {
                    break;
                }
                let Ok(entry) = item else {
                    continue;
                };
                let Ok(meta) = fs::symlink_metadata(entry.path()) else {
                    continue;
                };
                if should_skip_reparse(&meta) {
                    continue;
                }
                let os_name = entry.file_name();
                let name = os_name.to_string_lossy();
                if name.is_empty() {
                    continue;
                }

                if meta.is_dir() {
                    if depth < clamped_depth && !should_skip_dir_name(&name) {
                        queue.push_back((entry.path(), depth + 1));
                    }
                    continue;
                }
                if !meta.is_file() {
                    continue;
                }

                let dir_id = match dir_id_opt {
                    Some(id) => id,
                    None => {
                        let Ok(id) = u32::try_from(index.dir_pool.len()) else {
                            break;
                        };
                        index.dir_pool.push(dir_display.clone());
                        index.dir_lc_pool.push(dir_lc.clone());
                        dir_id_opt = Some(id);
                        id
                    }
                };

                let size = meta.len();
                let mtime = meta
                    .modified()
                    .map(system_time_to_epoch_secs)
                    .unwrap_or(0);
                index.push_entry(dir_id, &name, size, mtime);
            }
        }

        index.dir_pool.shrink_to_fit();
        index.dir_lc_pool.shrink_to_fit();
        index.name_arena.shrink_to_fit();
        index.name_lc_arena.shrink_to_fit();
        index.entries.shrink_to_fit();
        Ok(index)
    }

    fn push_entry(&mut self, dir_id: u32, name: &str, size: u64, mtime: i64) {
        let name_lc = name.to_lowercase();
        let Ok(name_len) = u16::try_from(name.len()) else {
            return;
        };
        let Ok(name_lc_len) = u16::try_from(name_lc.len()) else {
            return;
        };
        let Ok(name_off) = u32::try_from(self.name_arena.len()) else {
            return;
        };
        let Ok(name_lc_off) = u32::try_from(self.name_lc_arena.len()) else {
            return;
        };
        if name_off.checked_add(name_len as u32).is_none()
            || name_lc_off.checked_add(name_lc_len as u32).is_none()
        {
            return;
        }

        let (ext_off, ext_len) = find_ext_span(name);
        let ext_slice = &name[ext_off as usize..(ext_off as usize + ext_len as usize)];
        let is_app = ext_slice.eq_ignore_ascii_case(".lnk");

        self.name_arena.push_str(name);
        self.name_lc_arena.push_str(&name_lc);
        self.entries.push(QuickEntry {
            dir_id,
            name_off,
            name_len,
            name_lc_off,
            name_lc_len,
            ext_off,
            ext_len,
            size,
            mtime,
            is_app,
        });
    }

    #[inline]
    fn entry_name(&self, e: &QuickEntry) -> &str {
        let start = e.name_off as usize;
        &self.name_arena[start..start + e.name_len as usize]
    }

    #[inline]
    fn entry_name_lc(&self, e: &QuickEntry) -> &str {
        let start = e.name_lc_off as usize;
        &self.name_lc_arena[start..start + e.name_lc_len as usize]
    }

    #[inline]
    fn entry_ext<'a>(&self, name: &'a str, e: &QuickEntry) -> &'a str {
        let start = e.ext_off as usize;
        &name[start..start + e.ext_len as usize]
    }

    /// 多关键词空格分词 AND 检索（文件名与父目录大小写不敏感匹配）。
    /// 排序：精确全名 / 精确主名 / 前缀 / 文件名全包含 / 父目录命中 + `.lnk` 应用加权 + `mtime` 降序。
    pub fn search(&self, raw_query: &str, max_results: usize) -> SearchResponse {
        let t0 = Instant::now();
        let trimmed = raw_query.trim();
        let limit = max_results.clamp(1, 50);
        if trimmed.is_empty() || self.entries.is_empty() {
            return SearchResponse {
                items: Vec::new(),
                elapsed_ms: 0.0,
                error: None,
            };
        }

        let full_lc = trimmed.to_lowercase();
        let terms: Vec<&str> = full_lc.split_whitespace().collect();
        if terms.is_empty() {
            return SearchResponse {
                items: Vec::new(),
                elapsed_ms: 0.0,
                error: None,
            };
        }

        // (score, neg_mtime, entry_idx) — 越小越靠前
        let mut top: Vec<(i32, i64, usize)> = Vec::with_capacity(limit + 1);
        let single_term = if terms.len() == 1 {
            Some(terms[0])
        } else {
            None
        };
        let use_dir_mask = terms.len() <= 64;
        let all_mask: u64 = if terms.len() == 64 {
            u64::MAX
        } else {
            (1u64 << terms.len()) - 1
        };

        let mut last_dir_id: u32 = u32::MAX;
        let mut cached_dir_mask: u64 = 0;

        for (idx, e) in self.entries.iter().enumerate() {
            let name_lc = self.entry_name_lc(e);
            let dir_lc = &self.dir_lc_pool[e.dir_id as usize];

            let all_in_name: bool;
            if let Some(term) = single_term {
                if name_lc.contains(term) {
                    all_in_name = true;
                } else {
                    if e.dir_id != last_dir_id {
                        last_dir_id = e.dir_id;
                        cached_dir_mask = if dir_lc.contains(term) { 1 } else { 0 };
                    }
                    if cached_dir_mask == 0 {
                        continue;
                    }
                    all_in_name = false;
                }
            } else if use_dir_mask {
                let mut name_mask = 0u64;
                let mut miss_mask = 0u64;
                for (ti, term) in terms.iter().enumerate() {
                    if name_lc.contains(term) {
                        name_mask |= 1u64 << ti;
                    } else {
                        miss_mask |= 1u64 << ti;
                    }
                }
                if miss_mask != 0 {
                    if e.dir_id != last_dir_id {
                        last_dir_id = e.dir_id;
                        let mut dm = 0u64;
                        for (ti, term) in terms.iter().enumerate() {
                            if dir_lc.contains(term) {
                                dm |= 1u64 << ti;
                            }
                        }
                        cached_dir_mask = dm;
                    }
                    if (miss_mask & cached_dir_mask) != miss_mask {
                        continue;
                    }
                }
                all_in_name = name_mask == all_mask;
            } else {
                let mut matched = true;
                let mut in_name = true;
                for term in &terms {
                    if name_lc.contains(term) {
                        continue;
                    }
                    in_name = false;
                    if !dir_lc.contains(term) {
                        matched = false;
                        break;
                    }
                }
                if !matched {
                    continue;
                }
                all_in_name = in_name;
            }

            let base_score = if name_lc == full_lc {
                0
            } else if strip_ext_lc(name_lc) == full_lc {
                10
            } else if name_lc.starts_with(&full_lc) {
                25
            } else if all_in_name {
                45
            } else {
                70
            };
            let app_bonus = if e.is_app { 22 } else { 0 };
            let score = base_score - app_bonus;
            let key = (score, e.mtime.saturating_neg());

            if top.len() == limit {
                let worst = top[limit - 1];
                if key >= (worst.0, worst.1) {
                    continue;
                }
            }

            let insert_pos = top
                .iter()
                .position(|&(s, nm, _)| key < (s, nm))
                .unwrap_or(top.len());
            top.insert(insert_pos, (score, key.1, idx));
            if top.len() > limit {
                top.pop();
            }
        }

        let items = top
            .into_iter()
            .map(|(_, _, idx)| {
                let e = &self.entries[idx];
                let name = self.entry_name(e);
                let ext = self.entry_ext(name, e);
                let dir = &self.dir_pool[e.dir_id as usize];
                let path = if dir.ends_with(['\\', '/']) {
                    format!("{dir}{name}")
                } else {
                    format!("{dir}\\{name}")
                };
                let parent_name = extract_parent_name(dir).to_string();
                let category = classify_category_by_ext(ext).to_string();
                SearchResultItem {
                    path,
                    name: name.to_string(),
                    ext: ext.to_string(),
                    category,
                    size: e.size.min(i64::MAX as u64) as i64,
                    mtime: e.mtime as f64,
                    parent_name,
                }
            })
            .collect();

        SearchResponse {
            items,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            error: None,
        }
    }

    /// 原子保存二进制快照（Header + payload 校验 + `NamedTempFile`）。
    pub fn save_snapshot(&self, path: &Path) -> Result<(), String> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|e| format!("创建快照目录失败: {e}"))?;

        let dir_count = u32::try_from(self.dir_pool.len()).map_err(|_| "目录池数量溢出")?;
        let entry_count = u32::try_from(self.entries.len()).map_err(|_| "索引条目数量溢出")?;
        let name_arena_len =
            u32::try_from(self.name_arena.len()).map_err(|_| "文件名字节池溢出")?;
        let name_lc_arena_len =
            u32::try_from(self.name_lc_arena.len()).map_err(|_| "小写文件名字节池溢出")?;

        let mut payload: Vec<u8> = Vec::with_capacity(
            self.name_arena.len()
                + self.name_lc_arena.len()
                + self.entries.len() * ENTRY_BIN_LEN
                + self.dir_pool.len() * 32,
        );
        for d in &self.dir_pool {
            let len = u32::try_from(d.len()).map_err(|_| "目录路径长度溢出")?;
            payload.extend_from_slice(&len.to_le_bytes());
            payload.extend_from_slice(d.as_bytes());
        }
        for d in &self.dir_lc_pool {
            let len = u32::try_from(d.len()).map_err(|_| "目录小写路径长度溢出")?;
            payload.extend_from_slice(&len.to_le_bytes());
            payload.extend_from_slice(d.as_bytes());
        }
        payload.extend_from_slice(self.name_arena.as_bytes());
        payload.extend_from_slice(self.name_lc_arena.as_bytes());
        for e in &self.entries {
            payload.extend_from_slice(&e.dir_id.to_le_bytes());
            payload.extend_from_slice(&e.name_off.to_le_bytes());
            payload.extend_from_slice(&e.name_len.to_le_bytes());
            payload.extend_from_slice(&e.name_lc_off.to_le_bytes());
            payload.extend_from_slice(&e.name_lc_len.to_le_bytes());
            payload.extend_from_slice(&e.ext_off.to_le_bytes());
            payload.extend_from_slice(&e.ext_len.to_le_bytes());
            payload.extend_from_slice(&e.size.to_le_bytes());
            payload.extend_from_slice(&e.mtime.to_le_bytes());
            payload.push(if e.is_app { 1 } else { 0 });
        }

        let checksum = fnv1a_update(FNV_OFFSET_BASIS, &payload);

        let mut header = [0u8; SNAPSHOT_HEADER_LEN];
        header[0..8].copy_from_slice(SNAPSHOT_MAGIC);
        header[8..12].copy_from_slice(&SNAPSHOT_VERSION.to_le_bytes());
        header[12..20].copy_from_slice(&self.roots_hash.to_le_bytes());
        header[20..24].copy_from_slice(&dir_count.to_le_bytes());
        header[24..28].copy_from_slice(&entry_count.to_le_bytes());
        header[28..32].copy_from_slice(&name_arena_len.to_le_bytes());
        header[32..36].copy_from_slice(&name_lc_arena_len.to_le_bytes());
        header[36..44].copy_from_slice(&checksum.to_le_bytes());

        let mut tmp =
            NamedTempFile::new_in(parent).map_err(|e| format!("创建临时快照文件失败: {e}"))?;
        tmp.write_all(&header)
            .map_err(|e| format!("写入快照头失败: {e}"))?;
        tmp.write_all(&payload)
            .map_err(|e| format!("写入快照数据失败: {e}"))?;
        tmp.flush().map_err(|e| format!("刷新快照文件失败: {e}"))?;
        tmp.as_file()
            .sync_all()
            .map_err(|e| format!("同步快照文件失败: {e}"))?;

        let mut current_tmp = Some(tmp);
        let mut last_err = None;
        for attempt in 0..3 {
            let candidate = current_tmp
                .take()
                .ok_or_else(|| "内部错误：临时快照文件丢失".to_string())?;
            match candidate.persist(path) {
                Ok(_) => return Ok(()),
                Err(err) => {
                    last_err = Some(err.error.to_string());
                    current_tmp = Some(err.file);
                    if attempt < 2 {
                        std::thread::sleep(std::time::Duration::from_millis(
                            20 * (attempt as u64 + 1),
                        ));
                    }
                }
            }
        }
        Err(format!(
            "原子替换索引快照失败: {}",
            last_err.unwrap_or_else(|| "unknown error".to_string())
        ))
    }

    /// 校验 Header、根目录签名与校验和后加载二进制快照。
    pub fn load_snapshot(
        path: &Path,
        expected_roots_hash: u64,
        root_count: usize,
    ) -> Result<Self, String> {
        let meta = fs::metadata(path).map_err(|e| format!("读取快照元信息失败: {e}"))?;
        if meta.len() < SNAPSHOT_HEADER_LEN as u64 || meta.len() > MAX_SNAPSHOT_FILE_BYTES {
            return Err("快照文件大小异常".to_string());
        }

        let mut file = File::open(path).map_err(|e| format!("打开快照文件失败: {e}"))?;
        let mut header_buf = [0u8; SNAPSHOT_HEADER_LEN];
        file.read_exact(&mut header_buf)
            .map_err(|e| format!("读取快照头失败: {e}"))?;
        let hdr = parse_snapshot_header(&header_buf)?;
        if hdr.roots_hash != expected_roots_hash {
            return Err("快照根目录签名已变化，需重建索引".to_string());
        }
        if hdr.entry_count as usize > SNAPSHOT_MAX_ENTRIES_HARD_CAP {
            return Err("快照条目数超过安全上限".to_string());
        }
        if hdr.entry_count > 0 && hdr.dir_count == 0 {
            return Err("快照目录池元数据异常".to_string());
        }

        let mut payload = Vec::with_capacity((meta.len() as usize).saturating_sub(SNAPSHOT_HEADER_LEN));
        file.read_to_end(&mut payload)
            .map_err(|e| format!("读取快照内容失败: {e}"))?;
        let actual_checksum = fnv1a_update(FNV_OFFSET_BASIS, &payload);
        if actual_checksum != hdr.payload_checksum {
            return Err("快照校验和不匹配，文件可能已损坏".to_string());
        }

        let mut cursor = 0usize;
        let dir_pool = read_string_pool(&payload, &mut cursor, hdr.dir_count as usize)?;
        let dir_lc_pool = read_string_pool(&payload, &mut cursor, hdr.dir_count as usize)?;

        let name_arena = read_utf8_slice(&payload, &mut cursor, hdr.name_arena_len as usize)?;
        let name_lc_arena = read_utf8_slice(&payload, &mut cursor, hdr.name_lc_arena_len as usize)?;

        let entries_bytes = (hdr.entry_count as usize)
            .checked_mul(ENTRY_BIN_LEN)
            .ok_or_else(|| "快照条目区长度溢出".to_string())?;
        if cursor.checked_add(entries_bytes) != Some(payload.len()) {
            return Err("快照数据区长度不匹配".to_string());
        }

        let mut entries = Vec::with_capacity(hdr.entry_count as usize);
        for _ in 0..hdr.entry_count {
            let b = &payload[cursor..cursor + ENTRY_BIN_LEN];
            cursor += ENTRY_BIN_LEN;

            let dir_id = u32::from_le_bytes(b[0..4].try_into().unwrap());
            let name_off = u32::from_le_bytes(b[4..8].try_into().unwrap());
            let name_len = u16::from_le_bytes(b[8..10].try_into().unwrap());
            let name_lc_off = u32::from_le_bytes(b[10..14].try_into().unwrap());
            let name_lc_len = u16::from_le_bytes(b[14..16].try_into().unwrap());
            let ext_off = u16::from_le_bytes(b[16..18].try_into().unwrap());
            let ext_len = u16::from_le_bytes(b[18..20].try_into().unwrap());
            let size = u64::from_le_bytes(b[20..28].try_into().unwrap());
            let mtime = i64::from_le_bytes(b[28..36].try_into().unwrap());
            let flags = b[36];

            if dir_id as usize >= dir_pool.len() {
                return Err("快照条目 dir_id 越界".to_string());
            }
            let n_start = name_off as usize;
            let n_end = n_start
                .checked_add(name_len as usize)
                .ok_or_else(|| "快照条目 name span 溢出".to_string())?;
            if n_end > name_arena.len()
                || !name_arena.is_char_boundary(n_start)
                || !name_arena.is_char_boundary(n_end)
            {
                return Err("快照条目 name 边界非法".to_string());
            }
            let nl_start = name_lc_off as usize;
            let nl_end = nl_start
                .checked_add(name_lc_len as usize)
                .ok_or_else(|| "快照条目 name_lc span 溢出".to_string())?;
            if nl_end > name_lc_arena.len()
                || !name_lc_arena.is_char_boundary(nl_start)
                || !name_lc_arena.is_char_boundary(nl_end)
            {
                return Err("快照条目 name_lc 边界非法".to_string());
            }
            let e_start = ext_off as usize;
            let e_end = e_start
                .checked_add(ext_len as usize)
                .ok_or_else(|| "快照条目 ext span 溢出".to_string())?;
            let name_slice = &name_arena[n_start..n_end];
            if e_end > name_slice.len()
                || !name_slice.is_char_boundary(e_start)
                || !name_slice.is_char_boundary(e_end)
            {
                return Err("快照条目 ext 边界非法".to_string());
            }

            entries.push(QuickEntry {
                dir_id,
                name_off,
                name_len,
                name_lc_off,
                name_lc_len,
                ext_off,
                ext_len,
                size,
                mtime,
                is_app: (flags & 1) != 0,
            });
        }

        Ok(Self {
            roots_hash: hdr.roots_hash,
            root_count,
            dir_pool,
            dir_lc_pool,
            name_arena,
            name_lc_arena,
            entries,
        })
    }
}

struct SnapshotHeader {
    roots_hash: u64,
    dir_count: u32,
    entry_count: u32,
    name_arena_len: u32,
    name_lc_arena_len: u32,
    payload_checksum: u64,
}

fn parse_snapshot_header(buf: &[u8; SNAPSHOT_HEADER_LEN]) -> Result<SnapshotHeader, String> {
    if &buf[0..8] != SNAPSHOT_MAGIC {
        return Err("快照文件魔数不匹配".to_string());
    }
    let version = u32::from_le_bytes(buf[8..12].try_into().unwrap());
    if version != SNAPSHOT_VERSION {
        return Err(format!("快照版本不兼容（{version}）"));
    }
    Ok(SnapshotHeader {
        roots_hash: u64::from_le_bytes(buf[12..20].try_into().unwrap()),
        dir_count: u32::from_le_bytes(buf[20..24].try_into().unwrap()),
        entry_count: u32::from_le_bytes(buf[24..28].try_into().unwrap()),
        name_arena_len: u32::from_le_bytes(buf[28..32].try_into().unwrap()),
        name_lc_arena_len: u32::from_le_bytes(buf[32..36].try_into().unwrap()),
        payload_checksum: u64::from_le_bytes(buf[36..44].try_into().unwrap()),
    })
}

fn read_string_pool(
    payload: &[u8],
    cursor: &mut usize,
    count: usize,
) -> Result<Vec<String>, String> {
    let mut pool = Vec::with_capacity(count.min(4096));
    for _ in 0..count {
        if *cursor + 4 > payload.len() {
            return Err("快照目录池意外截断".to_string());
        }
        let len = u32::from_le_bytes(payload[*cursor..*cursor + 4].try_into().unwrap()) as usize;
        *cursor += 4;
        pool.push(read_utf8_slice(payload, cursor, len)?);
    }
    Ok(pool)
}

fn read_utf8_slice(payload: &[u8], cursor: &mut usize, len: usize) -> Result<String, String> {
    let end = cursor
        .checked_add(len)
        .ok_or_else(|| "快照字符串长度溢出".to_string())?;
    if end > payload.len() {
        return Err("快照字符串区意外截断".to_string());
    }
    let s = std::str::from_utf8(&payload[*cursor..end])
        .map_err(|_| "快照包含非法 UTF-8 字节".to_string())?
        .to_string();
    *cursor = end;
    Ok(s)
}

fn strip_ext_lc(name_lc: &str) -> &str {
    match name_lc.rfind('.') {
        Some(pos) if pos > 0 => &name_lc[..pos],
        _ => name_lc,
    }
}

/// 仅读取 44 字节快照头与文件长度探测索引状态，不分配 Arena 内存（确保 FileButler 模式下 0 字节开销）。
pub fn inspect_quick_index_snapshot(cfg: &QuickSearchConfig) -> QuickSearchStatusSummary {
    let roots = scan_roots_for_config(cfg);
    let snapshot_path = resolve_quick_index_path(cfg.index_dir.as_deref());
    inspect_quick_index_snapshot_at_mode(
        &snapshot_path,
        &roots,
        cfg.max_depth.clamp(1, 12),
        cfg.max_entries.clamp(5_000, SNAPSHOT_MAX_ENTRIES_HARD_CAP),
        cfg.include_default_roots,
    )
}

#[cfg(test)]
fn inspect_quick_index_snapshot_at(
    snapshot_path: &Path,
    roots: &[PathBuf],
    max_depth: u32,
    max_entries: usize,
) -> QuickSearchStatusSummary {
    inspect_quick_index_snapshot_at_mode(snapshot_path, roots, max_depth, max_entries, true)
}

fn inspect_quick_index_snapshot_at_mode(
    snapshot_path: &Path,
    roots: &[PathBuf],
    max_depth: u32,
    max_entries: usize,
    include_default_roots: bool,
) -> QuickSearchStatusSummary {
    let expected_hash =
        compute_roots_signature_with_mode(roots, max_depth, max_entries, include_default_roots);

    if !snapshot_path.is_file() {
        return QuickSearchStatusSummary {
            indexed_count: 0,
            root_count: roots.len(),
            scanning: false,
            snapshot_path: snapshot_path.to_path_buf(),
            error: None,
            loaded_from_snapshot: false,
        };
    }

    let meta = match fs::metadata(snapshot_path) {
        Ok(m) => m,
        Err(e) => {
            return QuickSearchStatusSummary {
                indexed_count: 0,
                root_count: roots.len(),
                scanning: false,
                snapshot_path: snapshot_path.to_path_buf(),
                error: Some(format!("读取索引快照元信息失败: {e}")),
                loaded_from_snapshot: false,
            };
        }
    };
    if meta.len() < SNAPSHOT_HEADER_LEN as u64 || meta.len() > MAX_SNAPSHOT_FILE_BYTES {
        return QuickSearchStatusSummary {
            indexed_count: 0,
            root_count: roots.len(),
            scanning: false,
            snapshot_path: snapshot_path.to_path_buf(),
            error: Some("索引快照已损坏，将在刷新时自动重建".to_string()),
            loaded_from_snapshot: false,
        };
    }

    let mut file = match File::open(snapshot_path) {
        Ok(f) => f,
        Err(e) => {
            return QuickSearchStatusSummary {
                indexed_count: 0,
                root_count: roots.len(),
                scanning: false,
                snapshot_path: snapshot_path.to_path_buf(),
                error: Some(format!("读取索引快照失败: {e}")),
                loaded_from_snapshot: false,
            };
        }
    };
    let mut header_buf = [0u8; SNAPSHOT_HEADER_LEN];
    if file.read_exact(&mut header_buf).is_err() {
        return QuickSearchStatusSummary {
            indexed_count: 0,
            root_count: roots.len(),
            scanning: false,
            snapshot_path: snapshot_path.to_path_buf(),
            error: Some("索引快照已损坏，将在刷新时自动重建".to_string()),
            loaded_from_snapshot: false,
        };
    }
    match parse_snapshot_header(&header_buf) {
        Ok(hdr) if hdr.roots_hash == expected_hash => {
            let payload_len = meta.len() - SNAPSHOT_HEADER_LEN as u64;
            let min_payload = (hdr.dir_count as u64)
                .checked_mul(8)
                .and_then(|v| v.checked_add(hdr.name_arena_len as u64))
                .and_then(|v| v.checked_add(hdr.name_lc_arena_len as u64))
                .and_then(|v| {
                    (hdr.entry_count as u64)
                        .checked_mul(ENTRY_BIN_LEN as u64)
                        .and_then(|eb| v.checked_add(eb))
                });
            let valid_layout = (hdr.entry_count as usize) <= SNAPSHOT_MAX_ENTRIES_HARD_CAP
                && (hdr.entry_count == 0 || hdr.dir_count > 0)
                && min_payload.is_some_and(|min_len| payload_len >= min_len);
            if !valid_layout {
                return QuickSearchStatusSummary {
                    indexed_count: 0,
                    root_count: roots.len(),
                    scanning: false,
                    snapshot_path: snapshot_path.to_path_buf(),
                    error: Some("索引快照已损坏，将在刷新时自动重建".to_string()),
                    loaded_from_snapshot: false,
                };
            }
            QuickSearchStatusSummary {
                indexed_count: hdr.entry_count as usize,
                root_count: roots.len(),
                scanning: false,
                snapshot_path: snapshot_path.to_path_buf(),
                error: None,
                loaded_from_snapshot: true,
            }
        }
        Ok(_) => QuickSearchStatusSummary {
            indexed_count: 0,
            root_count: roots.len(),
            scanning: false,
            snapshot_path: snapshot_path.to_path_buf(),
            error: None,
            loaded_from_snapshot: false,
        },
        Err(_) => QuickSearchStatusSummary {
            indexed_count: 0,
            root_count: roots.len(),
            scanning: false,
            snapshot_path: snapshot_path.to_path_buf(),
            error: Some("索引快照版本不兼容，将在刷新时自动重建".to_string()),
            loaded_from_snapshot: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn touch_file(path: &Path, content: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    #[test]
    fn route_effective_engine_respects_mode_and_db_availability() {
        assert_eq!(
            resolve_effective_engine(SearchEngineMode::Auto, true),
            EffectiveSearchEngine::FileButler
        );
        assert_eq!(
            resolve_effective_engine(SearchEngineMode::Auto, false),
            EffectiveSearchEngine::Builtin
        );
        assert_eq!(
            resolve_effective_engine(SearchEngineMode::Builtin, true),
            EffectiveSearchEngine::Builtin
        );
        assert_eq!(
            resolve_effective_engine(SearchEngineMode::FileButler, false),
            EffectiveSearchEngine::FileButler
        );
    }

    #[test]
    fn build_filters_noise_dirs_and_allows_appdata_root() {
        let dir = tempdir().unwrap();
        let fake_root = dir.path().join("AppData").join("StartMenu");
        touch_file(&fake_root.join("Notes.lnk"), b"lnk");
        touch_file(&fake_root.join("node_modules").join("skip.js"), b"js");
        touch_file(&fake_root.join(".git").join("HEAD"), b"ref");
        touch_file(&fake_root.join(".hidden_tool").join("cfg.json"), b"{}");
        touch_file(&fake_root.join("target").join("out.exe"), b"exe");
        touch_file(&fake_root.join("Cache").join("c.bin"), b"c");
        touch_file(&fake_root.join("Code Cache").join("cc.bin"), b"cc");
        touch_file(&fake_root.join("GPUCache").join("gc.bin"), b"gc");
        touch_file(&fake_root.join("Temp").join("t.tmp"), b"t");
        touch_file(&fake_root.join("SubApp").join("Tool.exe"), b"exe");
        touch_file(&fake_root.join("SubApp").join("AppData").join("skip2.txt"), b"x");

        let idx = QuickIndex::build(&[fake_root], 6, 10_000, None).unwrap();
        let names: Vec<String> = idx.search("", 50).items.into_iter().map(|i| i.name).collect();
        assert!(names.is_empty(), "empty query must return empty results");

        assert_eq!(idx.len(), 2, "only Notes.lnk and Tool.exe should be indexed");
        assert_eq!(idx.search("notes", 10).items.len(), 1);
        assert_eq!(idx.search("tool", 10).items.len(), 1);
        assert!(idx.search("skip", 10).items.is_empty());
        assert!(idx.search("head", 10).items.is_empty());
    }

    #[test]
    fn search_supports_short_cn_en_multi_term_and_app_lnk_boost() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("Workspace");
        touch_file(&root.join("ab.txt"), b"123");
        touch_file(&root.join("report_2026.pdf"), b"pdf");
        touch_file(&root.join("Finance").join("季度报告.docx"), b"doc");
        touch_file(&root.join("Apps").join("code_notes.txt"), b"txt");
        touch_file(&root.join("Apps").join("Visual Studio Code.lnk"), b"lnk");
        touch_file(&root.join("Apps").join("Code.lnk"), b"lnk");
        touch_file(&root.join("Apps").join("code_guide.md"), b"md");

        let idx = QuickIndex::build(&[root], 6, 10_000, None).unwrap();

        // 1–2 字英文与中文检索
        let en_short = idx.search("ab", 10);
        assert_eq!(en_short.items.len(), 1);
        assert_eq!(en_short.items[0].name, "ab.txt");

        let cn_short = idx.search("报告", 10);
        assert_eq!(cn_short.items.len(), 1);
        assert_eq!(cn_short.items[0].name, "季度报告.docx");

        // 多词 AND（跨父目录与文件名）
        let multi = idx.search("finance 季度", 10);
        assert_eq!(multi.items.len(), 1);
        assert_eq!(multi.items[0].name, "季度报告.docx");

        // .lnk 应用加权：精确 stem Code.lnk 排第一，包含型 Visual Studio Code.lnk 排在普通前缀 code_notes.txt 之前
        let code_res = idx.search("code", 10);
        let names: Vec<&str> = code_res.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names[0], "Code.lnk");
        assert_eq!(names[1], "Visual Studio Code.lnk");
        assert!(names.contains(&"code_notes.txt"));
        assert!(names.contains(&"code_guide.md"));
    }

    #[test]
    fn snapshot_roundtrip_and_corruption_fallback_work() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("Data");
        touch_file(&root.join("alpha.txt"), b"hello");
        touch_file(&root.join("中文文件.md"), b"world");
        touch_file(&root.join("Sub").join("App.lnk"), b"lnk");

        let roots = vec![root.clone()];
        let idx = QuickIndex::build(&roots, 6, 10_000, None).unwrap();
        let snap_path = dir.path().join("quick_index.bin");
        idx.save_snapshot(&snap_path).unwrap();

        // 正常加载一致性
        let loaded = QuickIndex::load_snapshot(&snap_path, idx.roots_hash(), roots.len()).unwrap();
        assert_eq!(loaded.len(), idx.len());
        assert_eq!(loaded.search("中文", 10).items[0].name, "中文文件.md");
        assert_eq!(loaded.search("app", 10).items[0].name, "App.lnk");

        // 根目录签名变化应优雅拒载
        let wrong_hash = compute_roots_signature(&[dir.path().join("Other")], 6, 10_000);
        assert!(QuickIndex::load_snapshot(&snap_path, wrong_hash, 1).is_err());

        // 损坏/篡改字节应被校验和拦截
        let mut raw = fs::read(&snap_path).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0x5A;
        fs::write(&snap_path, &raw).unwrap();
        assert!(QuickIndex::load_snapshot(&snap_path, idx.roots_hash(), 1).is_err());

        // 截断头部/坏魔数
        fs::write(&snap_path, b"BADHDR").unwrap();
        assert!(QuickIndex::load_snapshot(&snap_path, idx.roots_hash(), 1).is_err());
    }

    #[test]
    fn max_entries_and_max_depth_limits_are_enforced() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("LimitTest");
        for i in 0..25 {
            touch_file(&root.join(format!("file_{i:02}.txt")), b"x");
        }
        touch_file(&root.join("L1").join("L2").join("L3").join("deep.txt"), b"x");

        let capped = QuickIndex::build(&[root.clone()], 6, 10, None).unwrap();
        assert_eq!(capped.len(), 10);

        let shallow = QuickIndex::build(&[root], 1, 100, None).unwrap();
        assert!(shallow.search("deep", 10).items.is_empty());
    }

    #[test]
    fn duplicate_extra_roots_do_not_duplicate_entries() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("Overlap");
        touch_file(&root.join("unique.txt"), b"u");

        let idx = QuickIndex::build(&[root.clone(), root], 4, 100, None).unwrap();
        assert_eq!(idx.len(), 1);
    }

    #[test]
    fn bfs_prevents_large_extra_root_from_starving_other_roots() {
        let dir = tempdir().unwrap();
        let app_root = dir.path().join("StartMenu");
        let huge_root = dir.path().join("HugeExtra");
        touch_file(&app_root.join("ImportantApp.lnk"), b"lnk");
        for i in 0..20 {
            touch_file(&huge_root.join("deep").join(format!("noise_{i:02}.txt")), b"x");
        }

        // 先放 app_root 再放 huge_root，限制 8 条：BFS 必须优先收录两个根第 0 层，绝不能被 huge_root\deep 饿死
        let idx = QuickIndex::build(&[app_root, huge_root], 4, 8, None).unwrap();
        assert_eq!(idx.len(), 8);
        assert_eq!(idx.search("importantapp", 5).items.len(), 1);
    }

    #[test]
    fn inspect_snapshot_rejects_truncated_header_only_file() {
        let dir = tempdir().unwrap();
        let roots = vec![dir.path().join("Root")];
        let hash = compute_roots_signature(&roots, 6, 5_000);
        let snap_path = dir.path().join("quick_index.bin");

        let mut header = [0u8; SNAPSHOT_HEADER_LEN];
        header[0..8].copy_from_slice(SNAPSHOT_MAGIC);
        header[8..12].copy_from_slice(&SNAPSHOT_VERSION.to_le_bytes());
        header[12..20].copy_from_slice(&hash.to_le_bytes());
        header[20..24].copy_from_slice(&1u32.to_le_bytes()); // dir_count = 1
        header[24..28].copy_from_slice(&50u32.to_le_bytes()); // entry_count = 50
        fs::write(&snap_path, header).unwrap();

        let status = inspect_quick_index_snapshot_at(&snap_path, &roots, 6, 5_000);
        assert!(!status.loaded_from_snapshot);
        assert_eq!(status.indexed_count, 0);
        assert!(status.error.is_some());
    }

    #[test]
    fn resolve_quick_index_path_handles_default_custom_file_and_env() {
        let base = Path::new(r"X:\DefaultData");
        assert_eq!(
            resolve_quick_index_path_with(None, base),
            PathBuf::from(r"X:\DefaultData\quick_index.bin")
        );
        assert_eq!(
            resolve_quick_index_path_with(Some("   "), base),
            PathBuf::from(r"X:\DefaultData\quick_index.bin")
        );
        assert_eq!(
            resolve_quick_index_path_with(Some(r#"  "X:\CustomIdx\"  "#), base),
            PathBuf::from(r"X:\CustomIdx\quick_index.bin")
        );
        assert_eq!(
            resolve_quick_index_path_with(Some(r"X:\CustomIdx\quick_index.bin"), base),
            PathBuf::from(r"X:\CustomIdx\quick_index.bin")
        );
        assert_eq!(
            resolve_quick_index_path_with(Some(r"X:\CustomIdx\QUICK_INDEX.BIN\"), base),
            PathBuf::from(r"X:\CustomIdx\quick_index.bin")
        );
        assert_eq!(
            resolve_quick_index_path_with(Some("D:"), base),
            PathBuf::from(r"D:\quick_index.bin")
        );
        assert_eq!(
            resolve_quick_index_path_with(Some(r#"  ""  "#), base),
            PathBuf::from(r"X:\DefaultData\quick_index.bin")
        );
        assert_eq!(
            resolve_quick_index_path_with(Some("quick_index.bin"), base),
            PathBuf::from(r"X:\DefaultData\quick_index.bin")
        );
        std::env::set_var("ONERING_TEST_QIDX", r"X:\EnvIdx");
        assert_eq!(
            resolve_quick_index_path_with(Some(r"%ONERING_TEST_QIDX%"), base),
            PathBuf::from(r"X:\EnvIdx\quick_index.bin")
        );
        std::env::remove_var("ONERING_TEST_QIDX");

        assert_eq!(default_quick_index_path(), default_data_dir().join("quick_index.bin"));
        assert_eq!(resolve_quick_index_path(None), default_quick_index_path());
    }

    #[test]
    fn scan_roots_respects_include_default_roots_and_signature_mode() {
        let dir = tempdir().unwrap();
        let custom = dir.path().join("MyWork");
        touch_file(&custom.join("note.txt"), b"ok");
        let extra = vec![custom.to_string_lossy().to_string()];

        let only_custom = scan_roots_with(false, &extra);
        assert_eq!(only_custom.len(), 1);
        assert_eq!(only_custom[0], custom);

        let empty_custom = scan_roots_with(false, &[]);
        assert!(empty_custom.is_empty());

        let h_default = compute_roots_signature_with_mode(&only_custom, 6, 120_000, true);
        let h_custom_only = compute_roots_signature_with_mode(&only_custom, 6, 120_000, false);
        assert_ne!(h_default, h_custom_only);

        let empty_idx = QuickIndex::build(&[], 6, 120_000, None).unwrap();
        assert_eq!(empty_idx.len(), 0);
        assert_eq!(empty_idx.root_count(), 0);
    }
}
