use crate::launcher::expand_env_vars;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tempfile::NamedTempFile;
use uuid::Uuid;

pub const CONFIG_VERSION: u32 = 2;
const LEGACY_V1_DEFAULT_INNER_RADIUS: u32 = 132;
const LEGACY_V1_DEFAULT_OUTER_GAP: u32 = 72;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TriggerKind {
    XButton1,
    XButton2,
    Middle,
    RightLongPress,
    Hotkey,
}

impl Default for TriggerKind {
    fn default() -> Self {
        Self::XButton1
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TriggerMode {
    Hold,
    Toggle,
}

impl Default for TriggerMode {
    fn default() -> Self {
        Self::Hold
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyBinding {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    /// Win32 Virtual-Key code（例如 Space = 0x20, 'O' = 0x4F, F8 = 0x77）。
    pub key_code: u32,
    pub display: String,
}

impl Default for HotkeyBinding {
    fn default() -> Self {
        Self {
            ctrl: false,
            alt: true,
            shift: false,
            win: false,
            key_code: 0x20, // VK_SPACE
            display: "Alt+Space".to_string(),
        }
    }
}

/// 将 Win32 Virtual-Key 码映射为可读显示名。
pub fn vk_to_display(vk: u32) -> String {
    match vk {
        112..=135 => format!("F{}", vk - 111),
        65..=90 => ((vk as u8) as char).to_string(),
        48..=57 => ((vk as u8) as char).to_string(),
        96..=105 => format!("Numpad{}", vk - 96),
        32 => "Space".to_string(),
        9 => "Tab".to_string(),
        13 => "Enter".to_string(),
        27 => "Esc".to_string(),
        8 => "Backspace".to_string(),
        46 => "Delete".to_string(),
        45 => "Insert".to_string(),
        36 => "Home".to_string(),
        35 => "End".to_string(),
        33 => "PageUp".to_string(),
        34 => "PageDown".to_string(),
        37 => "Left".to_string(),
        38 => "Up".to_string(),
        39 => "Right".to_string(),
        40 => "Down".to_string(),
        192 => "`".to_string(),
        189 => "-".to_string(),
        187 => "=".to_string(),
        219 => "[".to_string(),
        221 => "]".to_string(),
        220 => "\\".to_string(),
        186 => ";".to_string(),
        222 => "'".to_string(),
        188 => ",".to_string(),
        190 => ".".to_string(),
        191 => "/".to_string(),
        other => format!("VK_{other}"),
    }
}

fn default_exempt_mode() -> String {
    "black".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TriggerConfig {
    #[serde(default)]
    pub kind: TriggerKind,
    #[serde(default)]
    pub mode: TriggerMode,
    #[serde(default)]
    pub hotkey: HotkeyBinding,
    #[serde(default = "default_long_press_ms")]
    pub long_press_ms: u32,
    #[serde(default = "default_true")]
    pub exempt_fullscreen: bool,
    #[serde(default = "default_true")]
    pub click_outside_to_close: bool,
    #[serde(default = "default_exempt_mode")]
    pub exempt_mode: String,
    #[serde(default)]
    pub exempt_list: Vec<String>,
}

fn default_long_press_ms() -> u32 {
    260
}

impl Default for TriggerConfig {
    fn default() -> Self {
        Self {
            kind: TriggerKind::XButton1,
            mode: TriggerMode::Hold,
            hotkey: HotkeyBinding::default(),
            long_press_ms: default_long_press_ms(),
            exempt_fullscreen: true,
            click_outside_to_close: true,
            exempt_mode: default_exempt_mode(),
            exempt_list: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ThemeMode {
    Dark,
    Light,
    System,
}

impl Default for ThemeMode {
    fn default() -> Self {
        Self::Dark
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SubmenuStyle {
    /// 悬停直出的侧翼液态玻璃浮岛（高效扫掠多窗口与子应用）。
    SatelliteIsland,
    /// 悬停直出的同心外环独立胶囊（沿圆环外侧弧线展开，无侧翼底框）。
    OrbitalArc,
    /// 点击钻入、其余主图标退场的弧形子气泡菜单（极简安静、零邻居干扰）。
    DrilldownArc,
}

impl Default for SubmenuStyle {
    fn default() -> Self {
        Self::SatelliteIsland
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppearanceConfig {
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default = "default_glass_mode")]
    pub glass_mode: bool,
    #[serde(default)]
    pub submenu_style: SubmenuStyle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center_image_path: Option<String>,
    #[serde(default = "default_inner_radius")]
    pub inner_radius: u32,
    #[serde(default = "default_outer_gap")]
    pub outer_gap: u32,
    #[serde(default = "default_slots_per_page")]
    pub slots_per_page: u32,
    #[serde(default = "default_true")]
    pub preview_enabled: bool,
    #[serde(default = "default_preview_width")]
    pub preview_width: u32,
    #[serde(default = "default_preview_height")]
    pub preview_height: u32,
    #[serde(default)]
    pub scroll_by_page: bool,
    #[serde(default = "default_true")]
    pub show_hover_name: bool,
}

fn default_glass_mode() -> bool {
    true
}
fn default_inner_radius() -> u32 {
    96
}
fn default_outer_gap() -> u32 {
    40
}
fn default_slots_per_page() -> u32 {
    12
}
fn default_true() -> bool {
    true
}
fn default_preview_width() -> u32 {
    280
}
fn default_preview_height() -> u32 {
    176
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            glass_mode: default_glass_mode(),
            submenu_style: SubmenuStyle::default(),
            center_image_path: None,
            inner_radius: default_inner_radius(),
            outer_gap: default_outer_gap(),
            slots_per_page: default_slots_per_page(),
            preview_enabled: true,
            preview_width: default_preview_width(),
            preview_height: default_preview_height(),
            scroll_by_page: false,
            show_hover_name: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ModuleTransport {
    Builtin,
    Uri {
        uri: String,
    },
    Cli {
        executable: String,
        #[serde(default)]
        args: Vec<String>,
    },
    #[serde(rename_all = "camelCase")]
    NamedPipe {
        pipe_name: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum SlotAction {
    #[serde(rename_all = "camelCase")]
    LaunchApp {
        target: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        args: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        working_dir: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        match_exe: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wake_hotkey: Option<HotkeyBinding>,
    },
    OpenPath {
        path: String,
    },
    #[serde(rename_all = "camelCase")]
    ModuleAction {
        module_id: String,
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transport: Option<ModuleTransport>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<serde_json::Value>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RingSlot {
    pub id: String,
    pub label: String,
    pub action: SlotAction,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_path: Option<String>,
    #[serde(default)]
    pub children: Vec<RingSlot>,
}

/// 删除槽位时返回的原位快照，用于 5 秒内一键撤销恢复。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RemovedSlotSnapshot {
    pub slot: RingSlot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub index: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModuleEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub protocol: String,
    pub endpoint: String,
    pub enabled: bool,
    /// planned | available | connected
    pub status: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SlotSourceMode {
    /// 独立模式：使用 OneRing 本地手动管理的槽位与分组。
    Standalone,
    /// Stacky 分类模式：只读映射 Stacky 配置文件中的分类文件夹与子项。
    Stacky,
}

impl Default for SlotSourceMode {
    fn default() -> Self {
        Self::Standalone
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StackyIntegrationConfig {
    /// 自定义 Stacky `config.json` 路径；为空时自动使用 `%APPDATA%\Stacky\config.json`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_path: Option<String>,
    /// 是否隐藏没有任何子项的空分类。
    #[serde(default)]
    pub hide_empty_folders: bool,
    /// 是否在分类二级菜单末尾追加「打开分类目录」便捷项（仅当托管目录存在时生效）。
    #[serde(default = "default_true")]
    pub show_open_folder_entry: bool,
    /// OneRing 本地分类图标覆写表（分类名称 -> 图标文件路径），绝不写回 Stacky 配置。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub category_icons: BTreeMap<String, String>,
}

impl Default for StackyIntegrationConfig {
    fn default() -> Self {
        Self {
            config_path: None,
            hide_empty_folders: false,
            show_open_folder_entry: true,
            category_icons: BTreeMap::new(),
        }
    }
}

fn default_filebutler_max_results() -> usize {
    12
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileButlerIntegrationConfig {
    /// 自定义 FileButler 数据目录（含 `catalog.db`）；为空时自动解析 `datadir.txt` 或 `%APPDATA%\FileButler`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_dir: Option<String>,
    /// 自定义 `FileButler.exe` 路径；为空时自动探测常见安装路径。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe_path: Option<String>,
    /// 轮盘展开时直接敲击字母/数字键自动呼出内置文件检索浮层。
    #[serde(default = "default_true")]
    pub type_to_search: bool,
    /// 单次检索最大展示结果数（钳位 5..=30，默认 12）。
    #[serde(default = "default_filebutler_max_results")]
    pub max_results: usize,
}

impl Default for FileButlerIntegrationConfig {
    fn default() -> Self {
        Self {
            data_dir: None,
            exe_path: None,
            type_to_search: true,
            max_results: default_filebutler_max_results(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SearchEngineMode {
    /// 自动路由：探测到可用 FileButler `catalog.db` 时走 FileButler，否则走内置独立极速引擎。
    Auto,
    /// 强制使用 OneRing 内置独立极速检索。
    Builtin,
    /// 强制使用 FileButler 只读全盘库。
    FileButler,
}

impl Default for SearchEngineMode {
    fn default() -> Self {
        Self::Auto
    }
}

fn default_quick_search_max_depth() -> u32 {
    6
}

fn default_quick_search_max_entries() -> usize {
    120_000
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct QuickSearchConfig {
    #[serde(default)]
    pub engine: SearchEngineMode,
    /// 是否默认包含系统常用目录（桌面 / 下载 / 文档 / 开始菜单）；关闭后仅扫描 `extra_roots`。
    #[serde(default = "default_true")]
    pub include_default_roots: bool,
    /// 自定义独立索引库 `quick_index.bin` 存储目录；为空时回退 `default_data_dir()`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index_dir: Option<String>,
    #[serde(default)]
    pub extra_roots: Vec<String>,
    #[serde(default = "default_quick_search_max_depth")]
    pub max_depth: u32,
    #[serde(default = "default_quick_search_max_entries")]
    pub max_entries: usize,
}

impl Default for QuickSearchConfig {
    fn default() -> Self {
        Self {
            engine: SearchEngineMode::Auto,
            include_default_roots: true,
            index_dir: None,
            extra_roots: Vec::new(),
            max_depth: default_quick_search_max_depth(),
            max_entries: default_quick_search_max_entries(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateConfig {
    /// 可选 GitHub Release 下载镜像前缀（如 `https://mirror.example/`）；为空时仅走官方直连。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror_prefix: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RecommendationSourceMode {
    /// 自动融合：无 Stacky 时纯用 OneRing 本地，有 Stacky 时自动融合两者（只读 Stacky）。
    Auto,
    /// 仅使用 OneRing 本地学习记录，不读取 Stacky 统计。
    LocalOnly,
    /// 仅使用 Stacky 统计排序（仍尊重在 OneRing 中手动屏蔽的项，绝不写回 Stacky）。
    StackyOnly,
}

impl Default for RecommendationSourceMode {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecommendationConfig {
    /// 是否启用轮盘圆心「此刻建议」智能推荐（默认开启）。
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 推荐统计数据源模式（自动融合 / 仅 OneRing / 仅 Stacky）。
    #[serde(default)]
    pub source: RecommendationSourceMode,
}

impl Default for RecommendationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            source: RecommendationSourceMode::Auto,
        }
    }
}

/// 规范化可选下载镜像前缀：仅接受含非空 host 的 `http://` 或 `https://` 前缀，其余返回 `None`。
pub fn normalize_mirror_prefix(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .or_else(|| {
            let lower = trimmed.to_ascii_lowercase();
            if lower.starts_with("https://") {
                Some(&trimmed[8..])
            } else if lower.starts_with("http://") {
                Some(&trimmed[7..])
            } else {
                None
            }
        })?;
    let host_part = rest.split(&['/', '?', '#'][..]).next().unwrap_or("").trim();
    if host_part.is_empty() || host_part.chars().any(char::is_whitespace) {
        return None;
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    Some(trimmed.to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    #[serde(default = "default_config_version")]
    pub version: u32,
    #[serde(default)]
    pub trigger: TriggerConfig,
    #[serde(default)]
    pub appearance: AppearanceConfig,
    #[serde(default)]
    pub slot_source: SlotSourceMode,
    #[serde(default)]
    pub stacky: StackyIntegrationConfig,
    #[serde(default)]
    pub filebutler: FileButlerIntegrationConfig,
    #[serde(default)]
    pub quick_search: QuickSearchConfig,
    #[serde(default)]
    pub update: UpdateConfig,
    #[serde(default)]
    pub recommendation: RecommendationConfig,
    #[serde(default)]
    pub slots: Vec<RingSlot>,
    #[serde(default = "default_modules")]
    pub modules: Vec<ModuleEntry>,
}

fn default_config_version() -> u32 {
    CONFIG_VERSION
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            trigger: TriggerConfig::default(),
            appearance: AppearanceConfig::default(),
            slot_source: SlotSourceMode::default(),
            stacky: StackyIntegrationConfig::default(),
            filebutler: FileButlerIntegrationConfig::default(),
            quick_search: QuickSearchConfig::default(),
            update: UpdateConfig::default(),
            recommendation: RecommendationConfig::default(),
            slots: default_slots(),
            modules: default_modules(),
        }
    }
}

pub fn default_modules() -> Vec<ModuleEntry> {
    vec![
        ModuleEntry {
            id: "filebutler".to_string(),
            name: "FileButler".to_string(),
            description: "只读直查 FileButler 索引库（catalog.db），支持轮盘打字即搜与内置检索浮层。".to_string(),
            protocol: "sqliteReadOnly".to_string(),
            endpoint: r"%APPDATA%\FileButler\catalog.db".to_string(),
            enabled: true,
            status: "available".to_string(),
        },
        ModuleEntry {
            id: "stacky".to_string(),
            name: "Stacky".to_string(),
            description: "只读映射 Stacky 分类文件夹为轮盘槽位与子项，支持独立模式无缝热切换。".to_string(),
            protocol: "configJson".to_string(),
            endpoint: r"%APPDATA%\Stacky\config.json".to_string(),
            enabled: false,
            status: "available".to_string(),
        },
    ]
}

pub fn default_slots() -> Vec<RingSlot> {
    let user_profile = std::env::var("USERPROFILE").unwrap_or_else(|_| r"C:\Users\Public".to_string());
    let downloads = format!(r"{user_profile}\Downloads");
    let documents = format!(r"{user_profile}\Documents");

    vec![
        RingSlot {
            id: "builtin-explorer".to_string(),
            label: "资源管理器".to_string(),
            action: SlotAction::LaunchApp {
                target: r"C:\Windows\explorer.exe".to_string(),
                args: None,
                working_dir: None,
                match_exe: Some(r"C:\Windows\explorer.exe".to_string()),
                wake_hotkey: None,
            },
            enabled: true,
            icon_path: None,
            children: Vec::new(),
        },
        RingSlot {
            id: "builtin-systools".to_string(),
            label: "系统工具".to_string(),
            action: SlotAction::LaunchApp {
                target: r"C:\Windows\System32\Taskmgr.exe".to_string(),
                args: None,
                working_dir: None,
                match_exe: None,
                wake_hotkey: None,
            },
            enabled: true,
            icon_path: None,
            children: vec![
                RingSlot {
                    id: "builtin-taskmgr".to_string(),
                    label: "任务管理器".to_string(),
                    action: SlotAction::LaunchApp {
                        target: r"C:\Windows\System32\Taskmgr.exe".to_string(),
                        args: None,
                        working_dir: None,
                        match_exe: None,
                        wake_hotkey: None,
                    },
                    enabled: true,
                    icon_path: None,
                    children: Vec::new(),
                },
                RingSlot {
                    id: "builtin-cmd".to_string(),
                    label: "命令提示符".to_string(),
                    action: SlotAction::LaunchApp {
                        target: r"C:\Windows\System32\cmd.exe".to_string(),
                        args: None,
                        working_dir: Some(user_profile.clone()),
                        match_exe: None,
                        wake_hotkey: None,
                    },
                    enabled: true,
                    icon_path: None,
                    children: Vec::new(),
                },
                RingSlot {
                    id: "builtin-control".to_string(),
                    label: "控制面板".to_string(),
                    action: SlotAction::LaunchApp {
                        target: r"C:\Windows\System32\control.exe".to_string(),
                        args: None,
                        working_dir: None,
                        match_exe: None,
                        wake_hotkey: None,
                    },
                    enabled: true,
                    icon_path: None,
                    children: Vec::new(),
                },
            ],
        },
        RingSlot {
            id: "builtin-notepad".to_string(),
            label: "记事本".to_string(),
            action: SlotAction::LaunchApp {
                target: r"C:\Windows\System32\notepad.exe".to_string(),
                args: None,
                working_dir: None,
                match_exe: None,
                wake_hotkey: None,
            },
            enabled: true,
            icon_path: None,
            children: Vec::new(),
        },
        RingSlot {
            id: "builtin-folders".to_string(),
            label: "常用目录".to_string(),
            action: SlotAction::OpenPath {
                path: user_profile.clone(),
            },
            enabled: true,
            icon_path: None,
            children: vec![
                RingSlot {
                    id: "builtin-downloads".to_string(),
                    label: "下载目录".to_string(),
                    action: SlotAction::OpenPath { path: downloads },
                    enabled: true,
                    icon_path: None,
                    children: Vec::new(),
                },
                RingSlot {
                    id: "builtin-documents".to_string(),
                    label: "文档目录".to_string(),
                    action: SlotAction::OpenPath { path: documents },
                    enabled: true,
                    icon_path: None,
                    children: Vec::new(),
                },
            ],
        },
        RingSlot {
            id: "builtin-calc".to_string(),
            label: "计算器".to_string(),
            action: SlotAction::LaunchApp {
                target: r"C:\Windows\System32\calc.exe".to_string(),
                args: None,
                working_dir: None,
                match_exe: Some("calculatorapp.exe".to_string()),
                wake_hotkey: None,
            },
            enabled: true,
            icon_path: None,
            children: Vec::new(),
        },
        RingSlot {
            id: "builtin-win-settings".to_string(),
            label: "系统设置".to_string(),
            action: SlotAction::OpenPath {
                path: "ms-settings:".to_string(),
            },
            enabled: true,
            icon_path: None,
            children: Vec::new(),
        },
    ]
}

fn normalize_slot_leaf(slot: &mut RingSlot) {
    if slot.id.trim().is_empty() {
        slot.id = Uuid::new_v4().to_string();
    }
    if slot.label.trim().is_empty() {
        slot.label = "未命名槽位".to_string();
    }
}

impl AppConfig {
    /// 升级旧版配置默认参数：若读取到 `version < 2` 且尺寸仍为旧版默认 `132 / 72`，
    /// 平滑迁移至 v2 紧凑默认尺寸 `96 / 40` 并返回是否触发迁移（供加载后原子回写）。
    pub fn migrate_if_needed(&mut self) -> bool {
        if self.version >= CONFIG_VERSION {
            return false;
        }
        if self.appearance.inner_radius == LEGACY_V1_DEFAULT_INNER_RADIUS
            && self.appearance.outer_gap == LEGACY_V1_DEFAULT_OUTER_GAP
        {
            self.appearance.inner_radius = default_inner_radius();
            self.appearance.outer_gap = default_outer_gap();
        }
        self.version = CONFIG_VERSION;
        true
    }

    /// 校验与钳位所有数值字段，防止手工编辑配置越界导致异常渲染。
    pub fn normalize(&mut self) {
        self.migrate_if_needed();
        self.version = CONFIG_VERSION;
        self.trigger.long_press_ms = self.trigger.long_press_ms.clamp(150, 800);
        if self.trigger.hotkey.display.trim().is_empty() || self.trigger.hotkey.key_code == 0 {
            self.trigger.hotkey = HotkeyBinding::default();
        }
        let mode_lower = self.trigger.exempt_mode.trim().to_ascii_lowercase();
        self.trigger.exempt_mode = if mode_lower == "white" {
            "white".to_string()
        } else {
            "black".to_string()
        };
        let mut seen = std::collections::HashSet::new();
        self.trigger.exempt_list = self
            .trigger
            .exempt_list
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty() && seen.insert(s.clone()))
            .collect();

        self.appearance.center_image_path = self
            .appearance
            .center_image_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        self.appearance.inner_radius = self.appearance.inner_radius.clamp(76, 148);
        self.appearance.outer_gap = self.appearance.outer_gap.clamp(26, 96);
        self.appearance.slots_per_page = self.appearance.slots_per_page.clamp(6, 16);
        self.appearance.preview_width = self.appearance.preview_width.clamp(180, 420);
        self.appearance.preview_height = self.appearance.preview_height.clamp(120, 280);

        // 限制最多二层结构：若子槽位仍携带嵌套 children，扁平并入当前父槽位避免丢失
        for slot in &mut self.slots {
            normalize_slot_leaf(slot);
            let mut flat_children: Vec<RingSlot> = Vec::with_capacity(slot.children.len());
            for mut child in std::mem::take(&mut slot.children) {
                let mut grand = std::mem::take(&mut child.children);
                normalize_slot_leaf(&mut child);
                flat_children.push(child);
                for mut g in grand.drain(..) {
                    g.children.clear();
                    normalize_slot_leaf(&mut g);
                    flat_children.push(g);
                }
            }
            slot.children = flat_children;
        }

        if self.modules.is_empty() {
            self.modules = default_modules();
        }

        // 规范化 Stacky 集成配置：去除空白路径，清理空值本地图标覆写
        if let Some(ref p) = self.stacky.config_path {
            let trimmed = p.trim();
            if trimmed.is_empty() {
                self.stacky.config_path = None;
            } else if trimmed != p {
                self.stacky.config_path = Some(trimmed.to_string());
            }
        }
        self.stacky
            .category_icons
            .retain(|k, v| !k.trim().is_empty() && !v.trim().is_empty());

        // 规范化 FileButler 集成配置
        self.filebutler.data_dir = self
            .filebutler
            .data_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        self.filebutler.exe_path = self
            .filebutler
            .exe_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        self.filebutler.max_results = self.filebutler.max_results.clamp(5, 30);

        // 规范化独立极速检索配置：去空白/引号、统一斜杠、保护盘符根、大小写不敏感去重、钳位扫描参数
        self.quick_search.index_dir = self
            .quick_search
            .index_dir
            .as_deref()
            .map(normalize_root_path)
            .filter(|s| !s.is_empty());
        let mut seen_roots = std::collections::HashSet::new();
        self.quick_search.extra_roots = self
            .quick_search
            .extra_roots
            .iter()
            .map(|s| normalize_root_path(s))
            .filter(|s| !s.is_empty() && seen_roots.insert(s.to_lowercase()))
            .collect();
        self.quick_search.max_depth = self.quick_search.max_depth.clamp(1, 12);
        self.quick_search.max_entries = self.quick_search.max_entries.clamp(5_000, 300_000);

        // 规范化可选更新镜像前缀
        self.update.mirror_prefix = self
            .update
            .mirror_prefix
            .as_deref()
            .and_then(normalize_mirror_prefix);

        // 自动清理历史配置中遗留的私人预留占位模块（发布版不包含）
        self.modules.retain(|m| {
            !((m.id == "hub" || m.id == "youhua") && m.status == "planned")
        });

        // 同步 stacky 与 filebutler 扩展模块状态摘要
        for m in &mut self.modules {
            if m.id == "stacky" {
                m.enabled = self.slot_source == SlotSourceMode::Stacky;
                m.status = if self.slot_source == SlotSourceMode::Stacky {
                    "connected".to_string()
                } else {
                    "available".to_string()
                };
                m.description =
                    "只读映射 Stacky 分类文件夹为轮盘槽位与子项，支持独立模式无缝热切换。".to_string();
                m.protocol = "configJson".to_string();
                m.endpoint = self
                    .stacky
                    .config_path
                    .clone()
                    .unwrap_or_else(|| r"%APPDATA%\Stacky\config.json".to_string());
            } else if m.id == "filebutler" {
                m.name = "FileButler".to_string();
                m.enabled = self.filebutler.type_to_search;
                m.status = "available".to_string();
                m.description =
                    "只读直查 FileButler 索引库（catalog.db），支持轮盘打字即搜与内置检索浮层。".to_string();
                m.protocol = "sqliteReadOnly".to_string();
                m.endpoint = self
                    .filebutler
                    .data_dir
                    .clone()
                    .unwrap_or_else(|| r"%APPDATA%\FileButler\catalog.db".to_string());
            }
        }
    }
}

/// 规范化检索根目录路径：去空白与双引号、`/` 统一为 `\`、保护盘符根（如 `C:\` 不被截成 `C:`）、去非根尾部 `\`。
pub fn normalize_root_path(raw: &str) -> String {
    let s = raw.trim().trim_matches('"').trim().replace('/', "\\");
    if s.is_empty() {
        return String::new();
    }
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        if bytes.len() == 2 || bytes[2..].iter().all(|&b| b == b'\\') {
            return format!("{}:\\", &s[..1]);
        }
        return s.trim_end_matches('\\').to_string();
    }
    let trimmed = s.trim_end_matches('\\');
    if trimmed.is_empty() {
        "\\".to_string()
    } else {
        trimmed.to_string()
    }
}

/// 判断当前槽位是否仍全部是初始内置默认槽位（用于首次无痕自动迁移保护）。
#[cfg(test)]
pub fn is_only_builtin_slots(slots: &[RingSlot]) -> bool {
    !slots.is_empty() && slots.iter().all(|s| s.id.starts_with("builtin-"))
}

fn read_datadir_redirect(appdata_dir: &Path) -> Option<PathBuf> {
    let datadir_txt = appdata_dir.join("OneRing").join("datadir.txt");
    let content = fs::read_to_string(&datadir_txt).ok()?;
    let first_line = content
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let expanded = expand_env_vars(first_line.trim_matches('"'));
    let cleaned = normalize_root_path(&expanded);
    if cleaned.is_empty() {
        None
    } else {
        Some(PathBuf::from(cleaned))
    }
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

/// 解析 OneRing 数据目录（三级优先）：
/// 1. 便携模式：若 `exe_dir` 存在 `portable.flag` 或 `config.json`，直接返回 `exe_dir`；
/// 2. 安装重定向：若 `appdata_dir\OneRing\datadir.txt` 存在且非空（去 BOM/空白/引号，展开环境变量），返回指定目录；
/// 3. 默认回退：`appdata_dir\OneRing`。
pub fn resolve_onering_data_dir_with(exe_dir: Option<&Path>, appdata_dir: &Path) -> PathBuf {
    if let Some(dir) = exe_dir {
        if !dir.as_os_str().is_empty()
            && (dir.join("portable.flag").is_file() || dir.join("config.json").is_file())
        {
            return dir.to_path_buf();
        }
    }

    if let Some(redirected) = read_datadir_redirect(appdata_dir) {
        return redirected;
    }

    appdata_dir.join("OneRing")
}

/// 判断当前是否运行于便携模式（`exe` 同级存在 `portable.flag` 或 `config.json`）。
pub fn is_portable_mode() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .is_some_and(|dir| {
            dir.join("portable.flag").is_file() || dir.join("config.json").is_file()
        })
}

/// 判断当前是否通过 `%APPDATA%\OneRing\datadir.txt` 生效了数据目录重定向（便携模式优先时不计）。
pub fn is_datadir_redirected() -> bool {
    if is_portable_mode() {
        return false;
    }
    read_datadir_redirect(&default_appdata_dir()).is_some()
}

pub fn default_data_dir() -> PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    resolve_onering_data_dir_with(exe_dir.as_deref(), &default_appdata_dir())
}

pub fn default_config_path() -> PathBuf {
    default_data_dir().join("config.json")
}

/// 读取配置文件：
/// - 文件不存在：创建默认配置并原子写入；
/// - 文件存在且合法：严格尊重其 `slots` 内容（即使为空数组，也绝不合并默认项）；
/// - 文件存在但损坏：保留 `.corrupt-<ts>.json` 备份后再写入默认配置；
/// - 文件存在但读取失败（如短暂 IO 锁定）：退避重试 3 次，仍失败时尝试备份原文件并打印告警。
pub fn load_or_init_config(path: &Path) -> AppConfig {
    if !path.exists() {
        let mut cfg = AppConfig::default();
        cfg.normalize();
        let _ = save_config_atomic(path, &cfg);
        return cfg;
    }

    let mut last_err = None;
    for attempt in 0..3 {
        match fs::read_to_string(path) {
            Ok(raw) => {
                return match serde_json::from_str::<AppConfig>(&raw) {
                    Ok(mut cfg) => {
                        let migrated = cfg.migrate_if_needed();
                        cfg.normalize();
                        if migrated {
                            let _ = save_config_atomic(path, &cfg);
                        }
                        cfg
                    }
                    Err(e) => {
                        eprintln!("[OneRing] 配置文件解析失败，已备份原文件: {e}");
                        backup_corrupt_file(path);
                        let mut cfg = AppConfig::default();
                        cfg.normalize();
                        let _ = save_config_atomic(path, &cfg);
                        cfg
                    }
                };
            }
            Err(e) => {
                last_err = Some(e);
                if attempt < 2 {
                    std::thread::sleep(std::time::Duration::from_millis(25 * (attempt as u64 + 1)));
                }
            }
        }
    }

    eprintln!(
        "[OneRing] 读取配置文件持续失败，已尝试备份原文件: {}",
        last_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "unknown error".to_string())
    );
    backup_corrupt_file(path);
    let mut cfg = AppConfig::default();
    cfg.normalize();
    cfg
}

fn backup_corrupt_file(path: &Path) {
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let file_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("config");
    let backup = path.with_file_name(format!("{file_name}.corrupt-{ts_ms}.json"));
    let _ = fs::copy(path, backup);
}

/// 原子写入配置文件：同目录临时文件 -> flush + sync_all -> persist 原子替换。
pub fn save_config_atomic(path: &Path, config: &AppConfig) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "配置路径缺少父目录".to_string())?;
    fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败: {e}"))?;

    let mut normalized = config.clone();
    normalized.normalize();

    let json = serde_json::to_vec_pretty(&normalized)
        .map_err(|e| format!("序列化配置失败: {e}"))?;

    let mut tmp = NamedTempFile::new_in(parent)
        .map_err(|e| format!("创建临时配置文件失败: {e}"))?;
    tmp.write_all(&json)
        .map_err(|e| format!("写入临时配置文件失败: {e}"))?;
    tmp.flush()
        .map_err(|e| format!("刷新临时配置文件失败: {e}"))?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| format!("同步临时配置文件到磁盘失败: {e}"))?;

    // Windows 上杀软或索引器偶发短暂占用目标文件，做最多 3 次极短退避重试
    let mut last_err = None;
    let mut current_tmp = Some(tmp);
    for attempt in 0..3 {
        let candidate = current_tmp.take().ok_or_else(|| "内部错误：临时文件已丢失".to_string())?;
        match candidate.persist(path) {
            Ok(_) => return Ok(()),
            Err(err) => {
                last_err = Some(err.error.to_string());
                current_tmp = Some(err.file);
                if attempt < 2 {
                    std::thread::sleep(std::time::Duration::from_millis(20 * (attempt as u64 + 1)));
                }
            }
        }
    }

    Err(format!(
        "原子替换配置文件失败: {}",
        last_err.unwrap_or_else(|| "unknown error".to_string())
    ))
}

/// 在配置列表中按 id 重排槽位顺序（未提及的 id 保持在末尾）。
pub fn reorder_slots_by_ids(slots: &mut Vec<RingSlot>, ordered_ids: &[String]) {
    let mut reordered = Vec::with_capacity(slots.len());
    let mut remaining = std::mem::take(slots);

    for id in ordered_ids {
        if let Some(pos) = remaining.iter().position(|s| &s.id == id) {
            reordered.push(remaining.remove(pos));
        }
    }
    reordered.append(&mut remaining);
    *slots = reordered;
}

/// 删除指定 id 的槽位，返回是否确实移除了条目。
#[cfg(test)]
pub fn remove_slot_by_id(slots: &mut Vec<RingSlot>, slot_id: &str) -> bool {
    remove_slot_with_snapshot(slots, slot_id).is_some()
}

/// 查找主槽位或子槽位。
pub fn find_slot<'a>(slots: &'a [RingSlot], slot_id: &str) -> Option<&'a RingSlot> {
    for slot in slots {
        if slot.id == slot_id {
            return Some(slot);
        }
        if let Some(child) = slot.children.iter().find(|c| c.id == slot_id) {
            return Some(child);
        }
    }
    None
}

/// 在主槽位或子槽位中重命名指定槽位。
pub fn rename_slot_recursive(slots: &mut [RingSlot], slot_id: &str, new_label: &str) -> bool {
    for slot in slots.iter_mut() {
        if slot.id == slot_id {
            slot.label = new_label.to_string();
            return true;
        }
        if let Some(child) = slot.children.iter_mut().find(|c| c.id == slot_id) {
            child.label = new_label.to_string();
            return true;
        }
    }
    false
}

/// 移除主槽位或子槽位并返回原位快照（用于 5 秒撤销恢复）。
pub fn remove_slot_with_snapshot(
    slots: &mut Vec<RingSlot>,
    slot_id: &str,
) -> Option<RemovedSlotSnapshot> {
    if let Some(idx) = slots.iter().position(|s| s.id == slot_id) {
        let slot = slots.remove(idx);
        return Some(RemovedSlotSnapshot {
            slot,
            parent_id: None,
            index: idx,
        });
    }
    for parent in slots.iter_mut() {
        if let Some(idx) = parent.children.iter().position(|c| c.id == slot_id) {
            let child = parent.children.remove(idx);
            return Some(RemovedSlotSnapshot {
                slot: child,
                parent_id: Some(parent.id.clone()),
                index: idx,
            });
        }
    }
    None
}

/// 根据快照原位恢复被移除的主槽位或子槽位；若原父分组已不存在则降级恢复至顶层末尾。
pub fn restore_slot_from_snapshot(
    slots: &mut Vec<RingSlot>,
    snapshot: RemovedSlotSnapshot,
) -> Result<(), String> {
    if find_slot(slots, &snapshot.slot.id).is_some() {
        return Ok(());
    }
    if let Some(parent_id) = snapshot.parent_id {
        if let Some(parent) = slots.iter_mut().find(|s| s.id == parent_id) {
            let mut restored = snapshot.slot;
            restored.children.clear();
            let idx = snapshot.index.min(parent.children.len());
            parent.children.insert(idx, restored);
            return Ok(());
        }
    }
    let idx = snapshot.index.min(slots.len());
    slots.insert(idx, snapshot.slot);
    Ok(())
}

/// 将源槽位归入目标主槽位的 `children` 分组中：
/// - 不允许拖入自身；
/// - 目标必须是主槽位（最多二层）；
/// - 若源槽位本身含有 `children`，将其自身与全部子应用扁平并入目标，绝不丢失子应用。
pub fn group_slot_into_parent(
    slots: &mut Vec<RingSlot>,
    source_id: &str,
    target_parent_id: &str,
) -> Result<usize, String> {
    if source_id == target_parent_id {
        return Err("不能将槽位归入自身".to_string());
    }
    if !slots.iter().any(|s| s.id == target_parent_id) {
        return Err("目标分组必须是内环主槽位".to_string());
    }

    // 若已在目标分组内则直接视为无操作成功
    if let Some(target) = slots.iter().find(|s| s.id == target_parent_id) {
        if target.children.iter().any(|c| c.id == source_id) {
            return Ok(0);
        }
    }

    let Some(snapshot) = remove_slot_with_snapshot(slots, source_id) else {
        return Err("未找到源槽位".to_string());
    };
    let mut moved = snapshot.slot;
    let grand_children = std::mem::take(&mut moved.children);
    let mut merged_count = 1usize;

    let Some(target) = slots.iter_mut().find(|s| s.id == target_parent_id) else {
        // 理论不可达，防御性放回原位
        let _ = restore_slot_from_snapshot(
            slots,
            RemovedSlotSnapshot {
                slot: moved,
                parent_id: snapshot.parent_id,
                index: snapshot.index,
            },
        );
        return Err("目标分组已不存在".to_string());
    };

    target.children.push(moved);
    for mut g in grand_children {
        g.children.clear();
        target.children.push(g);
        merged_count += 1;
    }

    Ok(merged_count)
}

/// 将子槽位从分组移出为内环主槽位（可指定插入索引，默认末尾）。
pub fn ungroup_child_slot(
    slots: &mut Vec<RingSlot>,
    parent_id: &str,
    child_id: &str,
    insert_index: Option<usize>,
) -> Result<(), String> {
    let Some(parent) = slots.iter_mut().find(|s| s.id == parent_id) else {
        return Err("未找到父分组槽位".to_string());
    };
    let Some(pos) = parent.children.iter().position(|c| c.id == child_id) else {
        return Err("未找到目标子槽位".to_string());
    };
    let mut child = parent.children.remove(pos);
    child.children.clear();
    let idx = insert_index.map(|i| i.min(slots.len())).unwrap_or(slots.len());
    slots.insert(idx, child);
    Ok(())
}

/// 重排指定主槽位下的 `children` 顺序（未提及的子项保持在末尾）。
pub fn reorder_child_slots_by_ids(
    slots: &mut [RingSlot],
    parent_id: &str,
    ordered_child_ids: &[String],
) -> bool {
    let Some(parent) = slots.iter_mut().find(|s| s.id == parent_id) else {
        return false;
    };
    reorder_slots_by_ids(&mut parent.children, ordered_child_ids);
    true
}

/// 从路径列表批量添加槽位（`target_parent_id` 为 `Some` 时直接加入该主槽位的 `children` 分组）。
pub fn add_slots_from_paths_into(
    slots: &mut Vec<RingSlot>,
    paths: &[&str],
    target_parent_id: Option<&str>,
) -> Result<usize, String> {
    let new_items: Vec<RingSlot> = paths.iter().map(|p| build_slot_from_path(p)).collect();
    let count = new_items.len();
    if let Some(pid) = target_parent_id {
        let Some(parent) = slots.iter_mut().find(|s| s.id == pid) else {
            return Err("未找到目标分组槽位".to_string());
        };
        parent.children.extend(new_items);
    } else {
        slots.extend(new_items);
    }
    Ok(count)
}

/// 根据拖放路径创建新槽位（`.exe`/`.lnk` 设为 LaunchApp，其余设为 OpenPath）。
pub fn build_slot_from_path(raw_path: &str) -> RingSlot {
    let trimmed = raw_path.trim().trim_matches('"');
    let path = Path::new(trimmed);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let label = path
        .file_stem()
        .or_else(|| path.file_name())
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(trimmed)
        .to_string();

    let action = if ext == "exe" || ext == "lnk" {
        // 对 .lnk 不覆盖 working_dir，交由 ShellExecuteW 读取快捷方式内嵌的工作目录
        let working_dir = if ext == "exe" {
            path.parent().and_then(|p| p.to_str()).map(|s| s.to_string())
        } else {
            None
        };
        SlotAction::LaunchApp {
            target: trimmed.to_string(),
            args: None,
            working_dir,
            match_exe: None,
            wake_hotkey: None,
        }
    } else {
        SlotAction::OpenPath {
            path: trimmed.to_string(),
        }
    };

    RingSlot {
        id: Uuid::new_v4().to_string(),
        label,
        action,
        enabled: true,
        icon_path: None,
        children: Vec::new(),
    }
}

/// 构造内置 FileButler「文件检索」轮盘槽位（自动复用渲染器内置单色放大镜图标）。
pub fn build_filebutler_search_slot() -> RingSlot {
    RingSlot {
        id: Uuid::new_v4().to_string(),
        label: "文件检索".to_string(),
        action: SlotAction::ModuleAction {
            module_id: "filebutler".to_string(),
            action: "search".to_string(),
            transport: Some(ModuleTransport::Builtin),
            payload: None,
        },
        enabled: true,
        icon_path: None,
        children: Vec::new(),
    }
}

/// 判断槽位列表中是否已存在 FileButler 检索槽位（含子槽位）。
pub fn has_filebutler_search_slot(slots: &[RingSlot]) -> bool {
    let is_fb_search = |slot: &RingSlot| {
        matches!(
            &slot.action,
            SlotAction::ModuleAction { module_id, action, .. }
                if module_id.eq_ignore_ascii_case("filebutler")
                    && action.eq_ignore_ascii_case("search")
        )
    };
    slots
        .iter()
        .any(|s| is_fb_search(s) || s.children.iter().any(is_fb_search))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn atomic_save_and_reload_preserves_empty_slots() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("config.json");

        // 首次加载生成默认槽位
        let mut cfg = load_or_init_config(&cfg_path);
        assert!(!cfg.slots.is_empty());

        // 清空全部槽位并保存，模拟用户删除所有条目
        cfg.slots.clear();
        save_config_atomic(&cfg_path, &cfg).unwrap();

        // 重启重新加载，严禁复活默认槽位
        let reloaded = load_or_init_config(&cfg_path);
        assert!(reloaded.slots.is_empty(), "deleted slots must not resurrect");

        // 目录内不应残留临时文件
        let entries: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn corrupt_config_is_backed_up_before_recovery() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("config.json");
        fs::write(&cfg_path, "{broken json").unwrap();

        let recovered = load_or_init_config(&cfg_path);
        assert!(!recovered.slots.is_empty());

        let has_backup = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().contains(".corrupt-"));
        assert!(has_backup);
    }

    #[test]
    fn reorder_and_remove_slots_work_reliably() {
        let mut slots = vec![
            build_slot_from_path(r"C:\Tools\alpha.exe"),
            build_slot_from_path(r"C:\Tools\beta.lnk"),
            build_slot_from_path(r"C:\Docs\notes.txt"),
        ];
        let a = slots[0].id.clone();
        let b = slots[1].id.clone();
        let c = slots[2].id.clone();

        assert!(matches!(slots[0].action, SlotAction::LaunchApp { .. }));
        assert!(matches!(slots[1].action, SlotAction::LaunchApp { .. }));
        assert!(matches!(slots[2].action, SlotAction::OpenPath { .. }));
        // .exe 应带父目录 working_dir；.lnk 不应覆盖为快捷方式所在目录
        match &slots[0].action {
            SlotAction::LaunchApp { working_dir, .. } => {
                assert_eq!(working_dir.as_deref(), Some(r"C:\Tools"));
            }
            _ => panic!("expected LaunchApp"),
        }
        match &slots[1].action {
            SlotAction::LaunchApp { working_dir, .. } => {
                assert!(working_dir.is_none(), ".lnk must preserve embedded working directory");
            }
            _ => panic!("expected LaunchApp"),
        }

        reorder_slots_by_ids(&mut slots, &[c.clone(), a.clone()]);
        assert_eq!(slots.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), vec![c.as_str(), a.as_str(), b.as_str()]);

        assert!(remove_slot_by_id(&mut slots, &a));
        assert!(!remove_slot_by_id(&mut slots, "missing"));
        assert_eq!(slots.len(), 2);
    }

    #[test]
    fn normalize_clamps_out_of_range_values() {
        let mut cfg = AppConfig::default();
        cfg.trigger.long_press_ms = 50;
        cfg.appearance.inner_radius = 999;
        cfg.appearance.outer_gap = 10;
        cfg.appearance.slots_per_page = 1;
        cfg.appearance.center_image_path = Some("   ".to_string());
        cfg.normalize();

        assert_eq!(cfg.trigger.long_press_ms, 150);
        assert_eq!(cfg.appearance.inner_radius, 148);
        assert_eq!(cfg.appearance.outer_gap, 26);
        assert_eq!(cfg.appearance.slots_per_page, 6);
        assert!(cfg.appearance.center_image_path.is_none());
    }

    #[test]
    fn v1_default_compact_migration_updates_only_untouched_defaults() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("config.json");
        let legacy_default_json = r#"{
            "version": 1,
            "trigger": { "kind": "hotkey", "mode": "toggle" },
            "appearance": { "theme": "system", "innerRadius": 132, "outerGap": 72 },
            "slots": [
                {
                    "id": "slot-1",
                    "label": "WorkBuddy",
                    "action": { "type": "launchApp", "target": "C:\\Apps\\wb.exe" },
                    "enabled": true,
                    "children": [
                        {
                            "id": "child-1",
                            "label": "SubApp",
                            "action": { "type": "launchApp", "target": "C:\\Apps\\sub.exe" },
                            "enabled": true
                        }
                    ]
                }
            ]
        }"#;
        fs::write(&cfg_path, legacy_default_json).unwrap();

        let migrated = load_or_init_config(&cfg_path);
        assert_eq!(migrated.version, 2);
        assert_eq!(migrated.appearance.inner_radius, 96);
        assert_eq!(migrated.appearance.outer_gap, 40);
        assert!(migrated.appearance.glass_mode);
        assert!(migrated.appearance.center_image_path.is_none());
        assert_eq!(migrated.slots.len(), 1);
        assert_eq!(migrated.slots[0].children.len(), 1);

        // 应已原子落盘为 v2
        let saved_raw = fs::read_to_string(&cfg_path).unwrap();
        let persisted: serde_json::Value = serde_json::from_str(&saved_raw).unwrap();
        assert_eq!(persisted["version"], 2);
        assert_eq!(persisted["appearance"]["innerRadius"], 96);
        assert_eq!(persisted["appearance"]["outerGap"], 40);
        assert_eq!(persisted["appearance"]["glassMode"], true);

        // 若用户曾经手动调过非默认尺寸，升级到 v2 时应保留其自定尺寸（仅钳位至新范围）
        let custom_path = dir.path().join("custom.json");
        let legacy_custom_json = r#"{
            "version": 1,
            "appearance": { "theme": "light", "innerRadius": 118, "outerGap": 56 },
            "slots": []
        }"#;
        fs::write(&custom_path, legacy_custom_json).unwrap();
        let custom = load_or_init_config(&custom_path);
        assert_eq!(custom.version, 2);
        assert_eq!(custom.appearance.inner_radius, 118);
        assert_eq!(custom.appearance.outer_gap, 56);
    }

    #[test]
    fn slot_action_and_transport_serialize_camel_case_fields() {
        let launch = SlotAction::LaunchApp {
            target: r"C:\Windows\System32\cmd.exe".to_string(),
            args: None,
            working_dir: Some(r"C:\Users\Demo".to_string()),
            match_exe: Some("cmd.exe".to_string()),
            wake_hotkey: Some(HotkeyBinding {
                ctrl: true,
                alt: true,
                shift: false,
                win: false,
                key_code: 0x5A,
                display: "Ctrl+Alt+Z".to_string(),
            }),
        };
        let launch_json = serde_json::to_value(&launch).unwrap();
        assert_eq!(launch_json["type"], "launchApp");
        assert!(launch_json.get("workingDir").is_some());
        assert!(launch_json.get("matchExe").is_some());
        assert!(launch_json.get("wakeHotkey").is_some());
        assert!(launch_json.get("working_dir").is_none());

        let module = SlotAction::ModuleAction {
            module_id: "filebutler".to_string(),
            action: "open".to_string(),
            transport: Some(ModuleTransport::NamedPipe {
                pipe_name: r"\\.\pipe\onering-filebutler".to_string(),
            }),
            payload: None,
        };
        let mod_json = serde_json::to_value(&module).unwrap();
        assert_eq!(mod_json["type"], "moduleAction");
        assert_eq!(mod_json["moduleId"], "filebutler");
        assert_eq!(mod_json["transport"]["kind"], "namedPipe");
        assert!(mod_json["transport"].get("pipeName").is_some());
        assert!(mod_json["transport"].get("pipe_name").is_none());
        let roundtrip: SlotAction = serde_json::from_value(mod_json).unwrap();
        assert_eq!(roundtrip, module);
    }

    #[test]
    fn old_config_json_without_new_fields_deserializes_with_defaults() {
        let legacy_json = r#"{
            "version": 1,
            "trigger": { "kind": "xButton1", "mode": "hold" },
            "appearance": { "theme": "dark" },
            "slots": [
                {
                    "id": "builtin-notepad",
                    "label": "记事本",
                    "action": { "type": "launchApp", "target": "C:\\Windows\\System32\\notepad.exe" },
                    "enabled": true
                }
            ]
        }"#;
        let mut cfg: AppConfig = serde_json::from_str(legacy_json).unwrap();
        cfg.normalize();
        assert!(cfg.trigger.exempt_fullscreen);
        assert!(cfg.trigger.click_outside_to_close);
        assert_eq!(cfg.trigger.exempt_mode, "black");
        assert!(cfg.trigger.exempt_list.is_empty());
        assert!(cfg.appearance.glass_mode);
        assert!(cfg.appearance.center_image_path.is_none());
        assert_eq!(cfg.appearance.inner_radius, 96);
        assert_eq!(cfg.appearance.outer_gap, 40);
        assert!(!cfg.appearance.scroll_by_page);
        assert!(cfg.appearance.show_hover_name);
        assert!(cfg.slots[0].children.is_empty());
        assert!(is_only_builtin_slots(&cfg.slots));

        // 已移除的旧版字段（如 "importedFromLegacy": true）应被 serde 无损忽略以保持向后兼容
        let with_removed_field = r#"{
            "version": 2,
            "trigger": { "kind": "xButton1", "mode": "toggle" },
            "appearance": { "theme": "dark" },
            "importedFromLegacy": true,
            "slots": [
                {
                    "id": "builtin-notepad",
                    "label": "记事本",
                    "action": { "type": "launchApp", "target": "C:\\Windows\\System32\\notepad.exe" },
                    "enabled": true
                }
            ]
        }"#;
        let mut compat_cfg: AppConfig = serde_json::from_str(with_removed_field).unwrap();
        compat_cfg.normalize();
        assert_eq!(compat_cfg.version, CONFIG_VERSION);
        assert_eq!(compat_cfg.trigger.mode, TriggerMode::Toggle);
        assert_eq!(compat_cfg.appearance.theme, ThemeMode::Dark);
        assert_eq!(compat_cfg.slots.len(), 1);
        assert_eq!(compat_cfg.slots[0].label, "记事本");
    }

    #[test]
    fn vk_to_display_formats_common_and_unknown_keys() {
        assert_eq!(vk_to_display(119), "F8");
        assert_eq!(vk_to_display(65), "A");
        assert_eq!(vk_to_display(48), "0");
        assert_eq!(vk_to_display(96), "Numpad0");
        assert_eq!(vk_to_display(37), "Left");
        assert_eq!(vk_to_display(192), "`");
        assert_eq!(vk_to_display(32), "Space");
        assert_eq!(vk_to_display(999), "VK_999");
    }

    #[test]
    fn children_group_flatten_ungroup_reorder_rename_and_undo_snapshot() {
        let mut slots = vec![
            build_slot_from_path(r"C:\Apps\parentA.exe"),
            build_slot_from_path(r"C:\Apps\parentB.exe"),
            build_slot_from_path(r"C:\Apps\child1.lnk"),
            build_slot_from_path(r"C:\Apps\child2.lnk"),
        ];
        let a_id = slots[0].id.clone();
        let b_id = slots[1].id.clone();
        let c1_id = slots[2].id.clone();
        let c2_id = slots[3].id.clone();

        // 禁止归入自身
        assert!(group_slot_into_parent(&mut slots, &a_id, &a_id).is_err());

        // 先将 c1 和 c2 归入 parentB
        assert_eq!(group_slot_into_parent(&mut slots, &c1_id, &b_id).unwrap(), 1);
        assert_eq!(group_slot_into_parent(&mut slots, &c2_id, &b_id).unwrap(), 1);
        assert_eq!(slots.len(), 2);
        assert_eq!(slots[1].children.len(), 2);

        // 再把带 children 的 parentB 归入 parentA：应扁平并入 3 项（B + c1 + c2），零丢失
        assert_eq!(group_slot_into_parent(&mut slots, &b_id, &a_id).unwrap(), 3);
        assert_eq!(slots.len(), 1);
        assert_eq!(slots[0].children.len(), 3);
        assert!(slots[0].children.iter().all(|c| c.children.is_empty()));

        // 重排子槽位
        assert!(reorder_child_slots_by_ids(
            &mut slots,
            &a_id,
            &[c2_id.clone(), c1_id.clone(), b_id.clone()]
        ));
        assert_eq!(slots[0].children[0].id, c2_id);

        // 递归重命名子槽位
        assert!(rename_slot_recursive(&mut slots, &c1_id, "已重命名子项"));
        assert_eq!(find_slot(&slots, &c1_id).unwrap().label, "已重命名子项");

        // 移出子槽位为顶层主槽位
        ungroup_child_slot(&mut slots, &a_id, &c2_id, Some(1)).unwrap();
        assert_eq!(slots.len(), 2);
        assert_eq!(slots[1].id, c2_id);
        assert_eq!(slots[0].children.len(), 2);

        // 删除中间位置的子槽位 c1，并原位撤销恢复
        let snap = remove_slot_with_snapshot(&mut slots, &c1_id).unwrap();
        assert_eq!(snap.parent_id.as_deref(), Some(a_id.as_str()));
        assert_eq!(snap.index, 0);
        assert_eq!(slots[0].children.len(), 1);

        restore_slot_from_snapshot(&mut slots, snap.clone()).unwrap();
        assert_eq!(slots[0].children.len(), 2);
        assert_eq!(slots[0].children[0].id, c1_id);
        // 重复恢复同快照应保持幂等，不生成重复 ID
        restore_slot_from_snapshot(&mut slots, snap).unwrap();
        assert_eq!(slots[0].children.len(), 2);

        // 批量添加路径至指定分组
        assert_eq!(
            add_slots_from_paths_into(&mut slots, &[r"C:\Apps\extra.lnk"], Some(&a_id)).unwrap(),
            1
        );
        assert_eq!(slots[0].children.len(), 3);
    }

    #[test]
    fn submenu_style_orbital_arc_json_roundtrip() {
        let style_json = serde_json::to_string(&SubmenuStyle::OrbitalArc).unwrap();
        assert_eq!(style_json, "\"orbitalArc\"");
        let parsed: SubmenuStyle = serde_json::from_str(&style_json).unwrap();
        assert_eq!(parsed, SubmenuStyle::OrbitalArc);

        let mut cfg = AppConfig::default();
        assert_eq!(cfg.appearance.submenu_style, SubmenuStyle::SatelliteIsland);
        cfg.appearance.submenu_style = SubmenuStyle::OrbitalArc;
        let raw = serde_json::to_string(&cfg).unwrap();
        let val: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(val["appearance"]["submenuStyle"], "orbitalArc");

        let roundtrip: AppConfig = serde_json::from_str(&raw).unwrap();
        assert_eq!(roundtrip.appearance.submenu_style, SubmenuStyle::OrbitalArc);
    }

    #[test]
    fn click_outside_to_close_defaults_true_and_roundtrips_json() {
        let mut cfg = AppConfig::default();
        assert!(cfg.trigger.click_outside_to_close);

        let raw_true = serde_json::to_string(&cfg).unwrap();
        let val_true: serde_json::Value = serde_json::from_str(&raw_true).unwrap();
        assert_eq!(val_true["trigger"]["clickOutsideToClose"], true);
        let parsed_true: AppConfig = serde_json::from_str(&raw_true).unwrap();
        assert!(parsed_true.trigger.click_outside_to_close);

        cfg.trigger.click_outside_to_close = false;
        let raw_false = serde_json::to_string(&cfg).unwrap();
        let val_false: serde_json::Value = serde_json::from_str(&raw_false).unwrap();
        assert_eq!(val_false["trigger"]["clickOutsideToClose"], false);
        let parsed_false: AppConfig = serde_json::from_str(&raw_false).unwrap();
        assert!(!parsed_false.trigger.click_outside_to_close);
    }

    #[test]
    fn filebutler_config_defaults_camel_case_and_legacy_compat() {
        // 旧版 config.json 缺少 filebutler 字段时应无缝回退默认值
        let legacy_json = r#"{
            "version": 2,
            "trigger": { "kind": "xButton1", "mode": "hold" },
            "appearance": { "theme": "dark" },
            "slots": []
        }"#;
        let mut cfg: AppConfig = serde_json::from_str(legacy_json).unwrap();
        cfg.normalize();
        assert!(cfg.filebutler.data_dir.is_none());
        assert!(cfg.filebutler.exe_path.is_none());
        assert!(cfg.filebutler.type_to_search);
        assert_eq!(cfg.filebutler.max_results, 12);
        let fb_mod = cfg.modules.iter().find(|m| m.id == "filebutler").unwrap();
        assert_eq!(fb_mod.status, "available");

        // 序列化为 camelCase，且 normalize 正确钳位与清理空白路径
        cfg.filebutler.data_dir = Some("  C:\\Data\\FB  ".to_string());
        cfg.filebutler.exe_path = Some("   ".to_string());
        cfg.filebutler.type_to_search = false;
        cfg.filebutler.max_results = 99;
        cfg.normalize();

        assert_eq!(cfg.filebutler.data_dir.as_deref(), Some(r"C:\Data\FB"));
        assert!(cfg.filebutler.exe_path.is_none());
        assert_eq!(cfg.filebutler.max_results, 30);

        let val = serde_json::to_value(&cfg).unwrap();
        assert_eq!(val["filebutler"]["dataDir"], r"C:\Data\FB");
        assert!(val["filebutler"].get("exePath").is_none());
        assert_eq!(val["filebutler"]["typeToSearch"], false);
        assert_eq!(val["filebutler"]["maxResults"], 30);

        let roundtrip: AppConfig = serde_json::from_value(val).unwrap();
        assert_eq!(roundtrip.filebutler, cfg.filebutler);

        // 内置槽位构造函数与重复检测
        assert!(!has_filebutler_search_slot(&cfg.slots));
        cfg.slots.push(build_filebutler_search_slot());
        assert!(has_filebutler_search_slot(&cfg.slots));
    }

    #[test]
    fn quick_search_config_legacy_compat_serde_and_normalize() {
        // 旧版 JSON 缺少 quickSearch 字段时应无缝回退默认值
        let legacy_json = r#"{
            "version": 2,
            "trigger": { "kind": "xButton1", "mode": "hold" },
            "appearance": { "theme": "dark" },
            "slots": []
        }"#;
        let mut cfg: AppConfig = serde_json::from_str(legacy_json).unwrap();
        cfg.normalize();
        assert_eq!(cfg.quick_search.engine, SearchEngineMode::Auto);
        assert!(cfg.quick_search.include_default_roots);
        assert!(cfg.quick_search.index_dir.is_none());
        assert!(cfg.quick_search.extra_roots.is_empty());
        assert_eq!(cfg.quick_search.max_depth, 6);
        assert_eq!(cfg.quick_search.max_entries, 120_000);

        // SearchEngineMode camelCase 序列化与往返
        for (mode, expected) in [
            (SearchEngineMode::Auto, "\"auto\""),
            (SearchEngineMode::Builtin, "\"builtin\""),
            (SearchEngineMode::FileButler, "\"fileButler\""),
        ] {
            let s = serde_json::to_string(&mode).unwrap();
            assert_eq!(s, expected);
            let parsed: SearchEngineMode = serde_json::from_str(&s).unwrap();
            assert_eq!(parsed, mode);
        }

        // extra_roots 去空白、统一斜杠、保护盘符根、去重复（大小写不敏感与末尾斜杠）、数值钳位
        cfg.quick_search.engine = SearchEngineMode::Builtin;
        cfg.quick_search.extra_roots = vec![
            "   ".to_string(),
            "  \"D:\\Projects\\Demo\\\"  ".to_string(),
            "d:/projects/demo/".to_string(),
            "C:\\".to_string(),
            "c:///".to_string(),
            "E:\\Notes".to_string(),
        ];
        cfg.quick_search.max_depth = 0;
        cfg.quick_search.max_entries = 999_999;
        cfg.normalize();

        assert_eq!(
            cfg.quick_search.extra_roots,
            vec![
                r"D:\Projects\Demo".to_string(),
                r"C:\".to_string(),
                r"E:\Notes".to_string(),
            ]
        );
        assert_eq!(cfg.quick_search.max_depth, 1);
        assert_eq!(cfg.quick_search.max_entries, 300_000);

        cfg.quick_search.max_depth = 42;
        cfg.quick_search.max_entries = 100;
        cfg.normalize();
        assert_eq!(cfg.quick_search.max_depth, 12);
        assert_eq!(cfg.quick_search.max_entries, 5_000);

        let val = serde_json::to_value(&cfg).unwrap();
        assert_eq!(val["quickSearch"]["engine"], "builtin");
        assert_eq!(val["quickSearch"]["includeDefaultRoots"], true);
        assert_eq!(val["quickSearch"]["maxDepth"], 12);
        assert_eq!(val["quickSearch"]["maxEntries"], 5_000);
        assert_eq!(val["quickSearch"]["extraRoots"].as_array().unwrap().len(), 3);

        // 验证默认模块及 normalize 自动移除历史遗留的私人预留占位模块
        let defaults = default_modules();
        assert!(defaults.iter().all(|m| m.id != "hub" && m.id != "youhua"));
        cfg.modules.push(ModuleEntry {
            id: "hub".to_string(),
            name: "hub".to_string(),
            description: "legacy".to_string(),
            protocol: "uri".to_string(),
            endpoint: "example://open".to_string(),
            enabled: false,
            status: "planned".to_string(),
        });
        cfg.modules.push(ModuleEntry {
            id: "youhua".to_string(),
            name: "youhua".to_string(),
            description: "legacy".to_string(),
            protocol: "cli".to_string(),
            endpoint: "tool.exe".to_string(),
            enabled: false,
            status: "planned".to_string(),
        });
        cfg.normalize();
        assert!(cfg.modules.iter().all(|m| m.id != "hub" && m.id != "youhua"));

        let roundtrip: AppConfig = serde_json::from_value(val).unwrap();
        assert_eq!(roundtrip.quick_search, cfg.quick_search);

        // index_dir 规范化与空串归一
        cfg.quick_search.index_dir = Some("   ".to_string());
        cfg.normalize();
        assert!(cfg.quick_search.index_dir.is_none());
        let val_none = serde_json::to_value(&cfg).unwrap();
        assert!(val_none["quickSearch"].get("indexDir").is_none());

        cfg.quick_search.index_dir = Some("  \"X:/MyIndex/Data/\"  ".to_string());
        cfg.normalize();
        assert_eq!(
            cfg.quick_search.index_dir.as_deref(),
            Some(r"X:\MyIndex\Data")
        );
        let val_some = serde_json::to_value(&cfg).unwrap();
        assert_eq!(val_some["quickSearch"]["indexDir"], r"X:\MyIndex\Data");
        let rt_some: AppConfig = serde_json::from_value(val_some).unwrap();
        assert_eq!(rt_some.quick_search.index_dir, cfg.quick_search.index_dir);
    }

    #[test]
    fn onering_data_dir_three_tier_resolution_works() {
        let dir = tempdir().unwrap();
        let appdata = dir.path().join("AppData");
        let default_dir = appdata.join("OneRing");
        let exe_dir = dir.path().join("PortableApp");
        fs::create_dir_all(&default_dir).unwrap();
        fs::create_dir_all(&exe_dir).unwrap();

        // 1. 默认回退
        assert_eq!(
            resolve_onering_data_dir_with(Some(&exe_dir), &appdata),
            default_dir
        );
        assert_eq!(resolve_onering_data_dir_with(None, &appdata), default_dir);

        // 2. datadir.txt（含 BOM、引号、环境变量、空行/尾行）
        std::env::set_var("ONERING_TEST_DATADIR", r"X:\Redirected\OneRing");
        fs::write(
            default_dir.join("datadir.txt"),
            "\u{feff}\r\n  \"%ONERING_TEST_DATADIR%\"  \r\nignored second line",
        )
        .unwrap();
        assert_eq!(
            resolve_onering_data_dir_with(Some(&exe_dir), &appdata),
            PathBuf::from(r"X:\Redirected\OneRing")
        );
        std::env::remove_var("ONERING_TEST_DATADIR");

        // 空白或纯引号 datadir.txt 应回退默认目录；裸盘符 D: 应补齐为 D:\
        fs::write(default_dir.join("datadir.txt"), "\u{feff}   \r\n  ").unwrap();
        assert_eq!(
            resolve_onering_data_dir_with(Some(&exe_dir), &appdata),
            default_dir
        );
        fs::write(default_dir.join("datadir.txt"), "  \"\"  ").unwrap();
        assert_eq!(
            resolve_onering_data_dir_with(Some(&exe_dir), &appdata),
            default_dir
        );
        fs::write(default_dir.join("datadir.txt"), "D:").unwrap();
        assert_eq!(
            resolve_onering_data_dir_with(Some(&exe_dir), &appdata),
            PathBuf::from(r"D:\")
        );
        assert_eq!(normalize_root_path("d:"), r"d:\");

        // 3. 便携模式优先级高于 datadir.txt：portable.flag 或 config.json
        fs::write(default_dir.join("datadir.txt"), r"X:\Redirected\OneRing").unwrap();
        fs::write(exe_dir.join("portable.flag"), "").unwrap();
        assert_eq!(
            resolve_onering_data_dir_with(Some(&exe_dir), &appdata),
            exe_dir
        );
        fs::remove_file(exe_dir.join("portable.flag")).unwrap();
        assert_eq!(
            resolve_onering_data_dir_with(Some(&exe_dir), &appdata),
            PathBuf::from(r"X:\Redirected\OneRing")
        );
        fs::write(exe_dir.join("config.json"), "{}").unwrap();
        assert_eq!(
            resolve_onering_data_dir_with(Some(&exe_dir), &appdata),
            exe_dir
        );
    }

    #[test]
    fn update_config_backcompat_and_mirror_prefix_normalization() {
        // 旧版配置缺省 update 字段应正常反序列化且默认为空
        let legacy_json = r#"{ "version": 2, "slots": [] }"#;
        let parsed: AppConfig = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(parsed.update.mirror_prefix, None);

        // 合法前缀
        assert_eq!(
            normalize_mirror_prefix("  https://mirror.example/  "),
            Some("https://mirror.example/".to_string())
        );
        assert_eq!(
            normalize_mirror_prefix("http://127.0.0.1:8080/gh"),
            Some("http://127.0.0.1:8080/gh".to_string())
        );
        assert_eq!(
            normalize_mirror_prefix("HTTPS://mirror.example/prefix"),
            Some("HTTPS://mirror.example/prefix".to_string())
        );

        // 空值与非法前缀
        assert_eq!(normalize_mirror_prefix(""), None);
        assert_eq!(normalize_mirror_prefix("   "), None);
        assert_eq!(normalize_mirror_prefix("javascript:alert(1)"), None);
        assert_eq!(normalize_mirror_prefix("file:///C:/temp"), None);
        assert_eq!(normalize_mirror_prefix("mirror.example"), None);
        assert_eq!(normalize_mirror_prefix("https://"), None);
        assert_eq!(normalize_mirror_prefix("https://bad host/path"), None);

        // normalize() 自动清洗非法值
        let mut cfg = AppConfig::default();
        cfg.update.mirror_prefix = Some("ftp://invalid.example/".to_string());
        cfg.normalize();
        assert_eq!(cfg.update.mirror_prefix, None);

        cfg.update.mirror_prefix = Some("  https://mirror.example/  ".to_string());
        cfg.normalize();
        assert_eq!(
            cfg.update.mirror_prefix.as_deref(),
            Some("https://mirror.example/")
        );
    }

    #[test]
    fn recommendation_config_legacy_compat_and_camel_case_roundtrip() {
        // 旧版配置缺省 recommendation 字段时默认开启且为 Auto 模式
        let legacy_json = r#"{ "version": 2, "slots": [] }"#;
        let parsed: AppConfig = serde_json::from_str(legacy_json).unwrap();
        assert!(parsed.recommendation.enabled);
        assert_eq!(parsed.recommendation.source, RecommendationSourceMode::Auto);

        // 旧版仅含 enabled 字段时 source 默认为 Auto
        let partial_json = r#"{ "version": 2, "recommendation": { "enabled": true }, "slots": [] }"#;
        let partial: AppConfig = serde_json::from_str(partial_json).unwrap();
        assert_eq!(partial.recommendation.source, RecommendationSourceMode::Auto);

        // recommendation.enabled 与 source 按 camelCase 序列化并可无损往返
        let mut cfg = AppConfig::default();
        cfg.recommendation.enabled = false;
        cfg.recommendation.source = RecommendationSourceMode::LocalOnly;
        let raw = serde_json::to_string(&cfg).unwrap();
        let val: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(val["recommendation"]["enabled"], false);
        assert_eq!(val["recommendation"]["source"], "localOnly");
        let roundtrip: AppConfig = serde_json::from_str(&raw).unwrap();
        assert!(!roundtrip.recommendation.enabled);
        assert_eq!(
            roundtrip.recommendation.source,
            RecommendationSourceMode::LocalOnly
        );

        cfg.recommendation.source = RecommendationSourceMode::StackyOnly;
        let raw_s = serde_json::to_string(&cfg).unwrap();
        let val_s: serde_json::Value = serde_json::from_str(&raw_s).unwrap();
        assert_eq!(val_s["recommendation"]["source"], "stackyOnly");
        let rt_s: AppConfig = serde_json::from_str(&raw_s).unwrap();
        assert_eq!(
            rt_s.recommendation.source,
            RecommendationSourceMode::StackyOnly
        );
    }
}
