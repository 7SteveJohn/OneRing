use crate::config::{AppConfig, RingSlot, SlotAction, SlotSourceMode, StackyIntegrationConfig};
use crate::launcher::{expand_env_vars, normalize_path_key};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) const HALF_LIFE_SECS: f64 = 7.0 * 24.0 * 3600.0;
pub(crate) const SLOT_HALF_LIFE_SECS: f64 = 14.0 * 24.0 * 3600.0;
pub(crate) const GLOBAL_WEIGHT: f64 = 0.4;
pub(crate) const SLOT_WEIGHT: f64 = 0.6;
pub(crate) const RECOMMEND_MIN_SCORE: f64 = 0.12;

const DOC_EXTS: &[&str] = &[
    "txt", "md", "log", "ini", "cfg", "json", "yaml", "yml", "xml", "csv", "pdf", "doc", "docx",
    "xls", "xlsx", "ppt", "pptx", "zip", "rar", "7z", "tar", "gz", "png", "jpg", "jpeg", "webp",
    "gif", "bmp", "mp3", "wav", "flac", "mp4", "mkv", "avi",
];

const NOISE_APP_KEYWORDS: &[&str] = &[
    "uninstall",
    "uninst",
    "hibit uninstaller",
    "geek uninstaller",
    "mchose hub",
    "akko cloud",
    "akko hub",
    "vxe hub",
    "atk hub",
];

#[repr(C)]
struct WinSystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetLocalTime(lp_system_time: *mut WinSystemTime);
}

/// 读取当前本机本地时间 `(hour, minute)`（零额外 crate 依赖）。
pub fn local_time_hm() -> (u16, u16) {
    let mut st = WinSystemTime {
        year: 0,
        month: 0,
        day_of_week: 0,
        day: 0,
        hour: 0,
        minute: 0,
        second: 0,
        milliseconds: 0,
    };
    unsafe {
        GetLocalTime(&mut st);
    }
    (st.hour % 24, st.minute % 60)
}

/// 将小时映射到与 Stacky `usage_tracker._slot_of` 一致的 4 个时段桶。
pub fn time_slot_index(hour: u16) -> usize {
    if (5..11).contains(&hour) {
        0
    } else if (11..18).contains(&hour) {
        1
    } else if (18..23).contains(&hour) {
        2
    } else {
        3
    }
}

pub fn time_slot_label(hour: u16) -> &'static str {
    match time_slot_index(hour) {
        0 => "早晨",
        1 => "白天",
        2 => "晚间",
        _ => "深夜",
    }
}

/// Stacky 配置文件的轻量变更指纹（仅读文件元数据，零内容解析、零后台监视线程）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackyFileStamp {
    pub path: PathBuf,
    pub modified_secs: u64,
    pub modified_nanos: u32,
    pub len: u64,
}

#[derive(Debug, Clone)]
pub struct StackyLoadResult {
    pub config_path: PathBuf,
    pub slots: Vec<RingSlot>,
    pub category_count: usize,
    pub item_count: usize,
    pub stamp: Option<StackyFileStamp>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EffectiveSlots {
    pub slots: Vec<RingSlot>,
    pub read_only: bool,
    pub stacky_stamp: Option<StackyFileStamp>,
    pub stacky_summary: Option<StackyStatusSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackyStatusSummary {
    pub config_path: PathBuf,
    pub category_count: usize,
    pub item_count: usize,
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct StackyRawConfig {
    #[serde(default)]
    managed_storage_root: String,
    #[serde(default)]
    folders: Vec<StackyRawFolder>,
}

#[derive(Debug, Deserialize)]
struct StackyRawFolder {
    #[serde(default)]
    name: String,
    #[serde(default)]
    items: Vec<StackyRawItem>,
}

#[derive(Debug, Deserialize)]
struct StackyRawItem {
    #[serde(default)]
    name: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    args: String,
    #[serde(default)]
    is_dir: bool,
}

/// 返回 Stacky 默认配置文件路径：`%APPDATA%\Stacky\config.json`。
pub fn default_stacky_config_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(|p| PathBuf::from(p).join("AppData").join("Roaming"))
        })
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Stacky").join("config.json")
}

/// 返回 Stacky 默认托管根目录：`%USERPROFILE%\Stacky`（与 Stacky `config_manager.py` 约定一致）。
pub fn default_stacky_storage_root() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(|p| PathBuf::from(p).join("Stacky"))
        .unwrap_or_else(|| PathBuf::from(r"C:\Users\Public\Stacky"))
}

/// 解析最终生效的 Stacky `config.json` 路径（支持环境变量展开与自定义路径覆盖）。
pub fn resolve_stacky_config_path(cfg: &StackyIntegrationConfig) -> PathBuf {
    if let Some(ref custom) = cfg.config_path {
        let expanded = expand_env_vars(custom.trim().trim_matches('"'));
        if !expanded.is_empty() {
            return PathBuf::from(expanded);
        }
    }
    default_stacky_config_path()
}

/// 读取 Stacky 配置文件的轻量元数据指纹；若文件不存在或不可读则返回 `None`。
pub fn read_stacky_file_stamp(cfg: &StackyIntegrationConfig) -> Option<StackyFileStamp> {
    let path = resolve_stacky_config_path(cfg);
    read_file_stamp(&path)
}

fn read_file_stamp(path: &Path) -> Option<StackyFileStamp> {
    let meta = fs::metadata(path).ok()?;
    let (secs, nanos) = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| (d.as_secs(), d.subsec_nanos()))
        .unwrap_or((0, 0));
    Some(StackyFileStamp {
        path: path.to_path_buf(),
        modified_secs: secs,
        modified_nanos: nanos,
        len: meta.len(),
    })
}

/// 严格只读加载并映射 Stacky `config.json` 中的 `folders` 为 OneRing 槽位列表。
pub fn load_stacky_slots(cfg: &StackyIntegrationConfig) -> StackyLoadResult {
    let config_path = resolve_stacky_config_path(cfg);
    load_stacky_slots_from_path(&config_path, cfg)
}

pub fn load_stacky_slots_from_path(
    config_path: &Path,
    cfg: &StackyIntegrationConfig,
) -> StackyLoadResult {
    let fallback_root = default_stacky_storage_root();
    if !config_path.exists() {
        return StackyLoadResult {
            config_path: config_path.to_path_buf(),
            slots: Vec::new(),
            category_count: 0,
            item_count: 0,
            stamp: None,
            error: Some(format!("未找到 Stacky 配置文件：{}", config_path.display())),
        };
    }

    let stamp = read_file_stamp(config_path);
    let raw_text = match fs::read_to_string(config_path) {
        Ok(t) => t,
        Err(e) => {
            return StackyLoadResult {
                config_path: config_path.to_path_buf(),
                slots: Vec::new(),
                category_count: 0,
                item_count: 0,
                stamp,
                error: Some(format!("读取 Stacky 配置文件失败：{e}")),
            };
        }
    };

    let parsed: StackyRawConfig = match serde_json::from_str(&raw_text) {
        Ok(v) => v,
        Err(e) => {
            return StackyLoadResult {
                config_path: config_path.to_path_buf(),
                slots: Vec::new(),
                category_count: 0,
                item_count: 0,
                stamp,
                error: Some(format!("解析 Stacky 配置 JSON 失败：{e}")),
            };
        }
    };

    let root_trimmed = expand_env_vars(parsed.managed_storage_root.trim().trim_matches('"'));
    let managed_root = if root_trimmed.is_empty() {
        fallback_root
    } else {
        PathBuf::from(root_trimmed)
    };

    let mut slots = Vec::new();
    let mut total_items = 0usize;

    for (cat_idx, folder) in parsed.folders.into_iter().enumerate() {
        let cat_name = folder.name.trim().to_string();
        if cat_name.is_empty() {
            continue;
        }
        if cfg.hide_empty_folders && folder.items.is_empty() {
            continue;
        }

        let folder_dir = managed_root.join(&cat_name);
        let folder_dir_exists = folder_dir.exists() && folder_dir.is_dir();
        let folder_dir_str = folder_dir.to_string_lossy().to_string();

        let mut children = Vec::with_capacity(folder.items.len() + 1);
        let mut first_item_path: Option<String> = None;

        for (item_idx, item) in folder.items.into_iter().enumerate() {
            let item_path = expand_env_vars(item.path.trim().trim_matches('"'));
            if item_path.is_empty() {
                continue;
            }
            if first_item_path.is_none() {
                first_item_path = Some(item_path.clone());
            }

            let label = {
                let n = item.name.trim();
                if !n.is_empty() {
                    n.to_string()
                } else {
                    Path::new(&item_path)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .map(str::to_string)
                        .unwrap_or_else(|| item_path.clone())
                }
            };

            let args_opt = {
                let a = item.args.trim();
                if a.is_empty() {
                    None
                } else {
                    Some(a.to_string())
                }
            };

            let is_dir_target = item.is_dir || Path::new(&item_path).is_dir();
            let action = if is_dir_target {
                SlotAction::OpenPath {
                    path: item_path.clone(),
                }
            } else {
                SlotAction::LaunchApp {
                    target: item_path.clone(),
                    args: args_opt,
                    working_dir: None,
                    match_exe: None,
                    wake_hotkey: None,
                }
            };

            children.push(RingSlot {
                id: format!("stacky-item:{cat_idx}:{item_idx}:{cat_name}"),
                label,
                action,
                enabled: true,
                icon_path: None,
                children: Vec::new(),
            });
            total_items += 1;
        }

        if cfg.show_open_folder_entry && folder_dir_exists {
            children.push(RingSlot {
                id: format!("stacky-open-dir:{cat_idx}:{cat_name}"),
                label: format!("打开「{cat_name}」目录"),
                action: SlotAction::OpenPath {
                    path: folder_dir_str.clone(),
                },
                enabled: true,
                icon_path: None,
                children: Vec::new(),
            });
        }

        // 主槽位图标优先级：OneRing 本地分类图标覆写 > 分类首项路径 > 托管目录路径（自动渲染文件夹图标）
        let icon_override = cfg
            .category_icons
            .get(&cat_name)
            .map(|s| expand_env_vars(s.trim().trim_matches('"')))
            .filter(|s| !s.is_empty());
        let icon_path = icon_override
            .or_else(|| first_item_path.clone())
            .or_else(|| {
                if folder_dir_exists {
                    Some(folder_dir_str.clone())
                } else {
                    None
                }
            });

        // 主槽位默认动作：托管分类目录存在则打开该目录；否则回退首项或托管根目录
        let main_action = if folder_dir_exists {
            SlotAction::OpenPath {
                path: folder_dir_str,
            }
        } else if let Some(first) = first_item_path {
            SlotAction::LaunchApp {
                target: first,
                args: None,
                working_dir: None,
                match_exe: None,
                wake_hotkey: None,
            }
        } else {
            SlotAction::OpenPath {
                path: managed_root.to_string_lossy().to_string(),
            }
        };

        slots.push(RingSlot {
            id: format!("stacky-cat:{cat_name}"),
            label: cat_name,
            action: main_action,
            enabled: true,
            icon_path,
            children,
        });
    }

    let category_count = slots.len();
    StackyLoadResult {
        config_path: config_path.to_path_buf(),
        slots,
        category_count,
        item_count: total_items,
        stamp,
        error: None,
    }
}

/// 根据当前数据源模式解析最终供给轮盘与设置页的有效槽位列表。
pub fn resolve_effective_slots(config: &AppConfig) -> EffectiveSlots {
    match config.slot_source {
        SlotSourceMode::Standalone => EffectiveSlots {
            slots: config.slots.clone(),
            read_only: false,
            stacky_stamp: None,
            stacky_summary: None,
        },
        SlotSourceMode::Stacky => {
            let loaded = load_stacky_slots(&config.stacky);
            EffectiveSlots {
                slots: loaded.slots,
                read_only: true,
                stacky_stamp: loaded.stamp,
                stacky_summary: Some(StackyStatusSummary {
                    config_path: loaded.config_path,
                    category_count: loaded.category_count,
                    item_count: loaded.item_count,
                    error: loaded.error,
                }),
            }
        }
    }
}

/// 仅探测 Stacky 配置摘要（供设置页在独立模式下也可预览可连接状态）。
pub fn probe_stacky_status(cfg: &StackyIntegrationConfig) -> StackyStatusSummary {
    let loaded = load_stacky_slots(cfg);
    StackyStatusSummary {
        config_path: loaded.config_path,
        category_count: loaded.category_count,
        item_count: loaded.item_count,
        error: loaded.error,
    }
}

/// 从 Stacky 映射槽位 ID 中还原分类名称（`stacky-cat:<name>`）。
pub fn stacky_category_name_from_slot_id(slot_id: &str) -> Option<&str> {
    slot_id.strip_prefix("stacky-cat:")
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct UsageStatEntry {
    #[serde(default)]
    score: Option<f64>,
    #[serde(default)]
    count: Option<f64>,
    #[serde(default)]
    slots: Vec<f64>,
    #[serde(default)]
    last: Option<f64>,
    #[serde(default)]
    dismissed: bool,
}

/// 返回与 Stacky `config.json` 同级目录的 `.usage_stats.json` 路径。
pub fn resolve_stacky_usage_stats_path(cfg: &StackyIntegrationConfig) -> PathBuf {
    let config_path = resolve_stacky_config_path(cfg);
    config_path
        .parent()
        .map(|p| p.join(".usage_stats.json"))
        .unwrap_or_else(|| PathBuf::from(".usage_stats.json"))
}

pub(crate) fn decay_score(score: f64, elapsed_secs: f64, half_life: f64) -> f64 {
    if elapsed_secs <= 0.0 {
        score
    } else {
        score * 0.5f64.powf(elapsed_secs / half_life)
    }
}

pub(crate) fn is_recommendable_slot(slot: &RingSlot) -> bool {
    let target = match &slot.action {
        SlotAction::LaunchApp { target, .. } => target.as_str(),
        _ => return false,
    };
    let lower_label = slot.label.to_ascii_lowercase();
    let lower_path = target.to_ascii_lowercase();
    if NOISE_APP_KEYWORDS
        .iter()
        .any(|k| lower_label.contains(k) || lower_path.contains(k))
    {
        return false;
    }
    if let Some(ext) = Path::new(target).extension().and_then(|e| e.to_str()) {
        let ext_low = ext.to_ascii_lowercase();
        if DOC_EXTS.contains(&ext_low.as_str()) {
            return false;
        }
    }
    true
}

/// 纯函数：复刻 Stacky `usage_tracker.py` 的半衰期 + 4 时段加权推荐算法，从候选槽位中选出此刻最常使用的 Top N 应用。
/// 运行时主路径已由 `crate::recommendations` 融合引擎接管，保留本函数以兼容既有单测。
#[allow(dead_code)]
pub fn compute_recommendations_from_stats(
    stats_json: &str,
    slots: &[RingSlot],
    now_unix_secs: f64,
    local_hour: u16,
    limit: usize,
) -> Vec<RingSlot> {
    if limit == 0 || slots.is_empty() {
        return Vec::new();
    }
    let raw_map: HashMap<String, UsageStatEntry> = match serde_json::from_str(stats_json) {
        Ok(m) => m,
        Err(_) => return Vec::new(),
    };

    // 将统计键规范化（小写反斜杠）以便与槽位路径精准匹配
    let mut norm_stats: HashMap<String, &UsageStatEntry> = HashMap::with_capacity(raw_map.len());
    for (k, v) in &raw_map {
        norm_stats.insert(normalize_path_key(k), v);
    }

    let cur_slot = time_slot_index(local_hour);
    let mut scored: Vec<(f64, RingSlot)> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();

    let mut visit_candidate = |cand: &RingSlot| {
        if !is_recommendable_slot(cand) {
            return;
        }
        let target = match &cand.action {
            SlotAction::LaunchApp { target, .. } => target.as_str(),
            _ => return,
        };
        let key = normalize_path_key(&expand_env_vars(target));
        if !seen_paths.insert(key.clone()) {
            return;
        }
        let Some(entry) = norm_stats.get(&key) else {
            return;
        };
        if entry.dismissed {
            return;
        }
        let raw_global = entry.score.or(entry.count).unwrap_or(0.0);
        let last = entry.last.unwrap_or(now_unix_secs);
        let age = (now_unix_secs - last).max(0.0);
        let g = decay_score(raw_global, age, HALF_LIFE_SECS);
        let s_raw = entry.slots.get(cur_slot).copied().unwrap_or(0.0);
        let s = decay_score(s_raw, age, SLOT_HALF_LIFE_SECS);
        let final_score = GLOBAL_WEIGHT * g + SLOT_WEIGHT * s;
        if final_score < RECOMMEND_MIN_SCORE {
            return;
        }

        let mut rec_slot = cand.clone();
        rec_slot.id = format!("hub-rec:{}", cand.id);
        rec_slot.children.clear();
        scored.push((final_score, rec_slot));
    };

    for root in slots {
        visit_candidate(root);
        for child in &root.children {
            visit_candidate(child);
        }
    }

    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.into_iter().take(limit).map(|(_, s)| s).collect()
}

/// 严格只读加载 Stacky `.usage_stats.json` 并计算「此刻建议」推荐应用列表（绝不写盘、零常驻线程）。
/// 运行时主路径已由 `crate::recommendations::load_recommendations` 接管，保留本函数以维持向后兼容。
#[allow(dead_code)]
pub fn load_stacky_recommendations(
    cfg: &StackyIntegrationConfig,
    slots: &[RingSlot],
    limit: usize,
) -> Vec<RingSlot> {
    let stats_path = resolve_stacky_usage_stats_path(cfg);
    let Ok(raw) = fs::read_to_string(&stats_path) else {
        return Vec::new();
    };
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let (hour, _) = local_time_hm();
    compute_recommendations_from_stats(&raw, slots, now_secs, hour, limit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::tempdir;

    #[test]
    fn parse_stacky_config_maps_categories_items_args_and_icon_priority() {
        let dir = tempdir().unwrap();
        let managed = dir.path().join("StackyRoot");
        fs::create_dir_all(managed.join("常用应用")).unwrap();
        fs::create_dir_all(managed.join("空分类")).unwrap();

        let cfg_file = dir.path().join("config.json");
        let raw = serde_json::json!({
            "managed_storage_root": managed.to_string_lossy(),
            "folders": [
                {
                    "name": "常用应用",
                    "storage_mapped": true,
                    "items": [
                        {
                            "name": "Chrome",
                            "path": r"C:\Program Files\Chrome\chrome.exe",
                            "args": "--profile-directory=Default",
                            "is_dir": false,
                            "ext": ".exe"
                        },
                        {
                            "name": "工作区",
                            "path": managed.join("常用应用").to_string_lossy(),
                            "args": "",
                            "is_dir": true,
                            "ext": ""
                        }
                    ]
                },
                {
                    "name": "空分类",
                    "storage_mapped": true,
                    "items": []
                }
            ]
        });
        fs::write(&cfg_file, serde_json::to_string_pretty(&raw).unwrap()).unwrap();

        let mut integration = StackyIntegrationConfig::default();
        integration
            .category_icons
            .insert("常用应用".to_string(), r"C:\Icons\custom.ico".to_string());

        let res = load_stacky_slots_from_path(&cfg_file, &integration);
        assert!(res.error.is_none());
        assert_eq!(res.category_count, 2);
        assert_eq!(res.item_count, 2);
        assert!(res.stamp.is_some());

        // 分类 1：优先使用本地图标覆写，保留 2 个子项 + 1 个打开目录项
        let cat0 = &res.slots[0];
        assert_eq!(cat0.id, "stacky-cat:常用应用");
        assert_eq!(stacky_category_name_from_slot_id(&cat0.id), Some("常用应用"));
        assert_eq!(cat0.icon_path.as_deref(), Some(r"C:\Icons\custom.ico"));
        assert_eq!(cat0.children.len(), 3);
        match &cat0.children[0].action {
            SlotAction::LaunchApp { target, args, .. } => {
                assert_eq!(target, r"C:\Program Files\Chrome\chrome.exe");
                assert_eq!(args.as_deref(), Some("--profile-directory=Default"));
            }
            other => panic!("expected LaunchApp, got {other:?}"),
        }
        assert!(matches!(cat0.children[1].action, SlotAction::OpenPath { .. }));
        assert_eq!(cat0.children[2].label, "打开「常用应用」目录");

        // 分类 2（空分类）：未隐藏时保留，图标回退为托管目录路径
        let cat1 = &res.slots[1];
        assert_eq!(cat1.label, "空分类");
        assert_eq!(
            cat1.icon_path.as_deref(),
            Some(managed.join("空分类").to_string_lossy().as_ref())
        );

        // 开启 hide_empty_folders 与关闭 show_open_folder_entry
        integration.hide_empty_folders = true;
        integration.show_open_folder_entry = false;
        integration.category_icons.clear();
        let res2 = load_stacky_slots_from_path(&cfg_file, &integration);
        assert_eq!(res2.category_count, 1);
        assert_eq!(res2.slots[0].children.len(), 2);
        // 无本地覆写时，主槽位图标默认取分类首项路径
        assert_eq!(
            res2.slots[0].icon_path.as_deref(),
            Some(r"C:\Program Files\Chrome\chrome.exe")
        );
    }

    #[test]
    fn missing_or_corrupt_stacky_config_degrades_gracefully() {
        let dir = tempdir().unwrap();
        let missing = dir.path().join("not_exists.json");
        let cfg = StackyIntegrationConfig::default();
        let res = load_stacky_slots_from_path(&missing, &cfg);
        assert!(res.error.is_some());
        assert!(res.slots.is_empty());

        let corrupt = dir.path().join("bad.json");
        let mut f = fs::File::create(&corrupt).unwrap();
        writeln!(f, "{{ invalid json").unwrap();
        let res2 = load_stacky_slots_from_path(&corrupt, &cfg);
        assert!(res2.error.is_some());
        assert!(res2.slots.is_empty());
    }

    #[test]
    fn switching_between_standalone_and_stacky_preserves_standalone_slots() {
        let dir = tempdir().unwrap();
        let cfg_file = dir.path().join("stacky.json");
        fs::write(
            &cfg_file,
            r#"{"folders":[{"name":"开发","items":[{"name":"VSCode","path":"C:\\code.exe"}]}]}"#,
        )
        .unwrap();

        let mut app = AppConfig::default();
        let original_count = app.slots.len();
        app.stacky.config_path = Some(cfg_file.to_string_lossy().to_string());
        app.slot_source = SlotSourceMode::Stacky;

        let eff_stacky = resolve_effective_slots(&app);
        assert!(eff_stacky.read_only);
        assert_eq!(eff_stacky.slots.len(), 1);
        assert_eq!(eff_stacky.slots[0].label, "开发");

        app.slot_source = SlotSourceMode::Standalone;
        let eff_standalone = resolve_effective_slots(&app);
        assert!(!eff_standalone.read_only);
        assert_eq!(eff_standalone.slots.len(), original_count);
    }

    #[test]
    fn recommendations_respect_time_slot_decay_and_filter_docs_and_dismissed() {
        let now = 1_800_000_000.0;
        let stats = serde_json::json!({
            r"c:\apps\chrome.lnk": {
                "score": 8.0,
                "slots": [1.0, 2.0, 10.0, 0.5],
                "last": now - 600.0
            },
            r"c:\apps\code.lnk": {
                "score": 9.0,
                "slots": [9.0, 8.0, 1.0, 0.0],
                "last": now - 600.0
            },
            r"c:\apps\token.txt": {
                "score": 50.0,
                "slots": [50.0, 50.0, 50.0, 50.0],
                "last": now - 60.0
            },
            r"c:\apps\dismissed.lnk": {
                "score": 50.0,
                "slots": [50.0, 50.0, 50.0, 50.0],
                "last": now - 60.0,
                "dismissed": true
            }
        })
        .to_string();

        let mk = |id: &str, label: &str, path: &str| RingSlot {
            id: id.to_string(),
            label: label.to_string(),
            action: SlotAction::LaunchApp {
                target: path.to_string(),
                args: None,
                working_dir: None,
                match_exe: None,
                wake_hotkey: None,
            },
            enabled: true,
            icon_path: None,
            children: Vec::new(),
        };

        let slots = vec![RingSlot {
            id: "stacky-cat:常用".to_string(),
            label: "常用".to_string(),
            action: SlotAction::OpenPath {
                path: r"C:\Apps".to_string(),
            },
            enabled: true,
            icon_path: None,
            children: vec![
                mk("c1", "Chrome", r"C:\Apps\chrome.lnk"),
                mk("c2", "VSCode", r"C:\Apps\code.lnk"),
                mk("c3", "Token", r"C:\Apps\token.txt"),
                mk("c4", "Dismissed", r"C:\Apps\dismissed.lnk"),
            ],
        }];

        // 晚间（20点，slot 2）：Chrome 晚间权重高，应排第一；文档与 dismissed 必须被过滤
        let evening = compute_recommendations_from_stats(&stats, &slots, now, 20, 8);
        assert_eq!(evening.len(), 2);
        assert_eq!(evening[0].label, "Chrome");
        assert_eq!(evening[1].label, "VSCode");

        // 早晨（9点，slot 0）：VSCode 早晨权重高，应排第一
        let morning = compute_recommendations_from_stats(&stats, &slots, now, 9, 8);
        assert_eq!(morning.len(), 2);
        assert_eq!(morning[0].label, "VSCode");
        assert_eq!(morning[1].label, "Chrome");
    }
}
