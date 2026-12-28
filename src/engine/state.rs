use crate::config::{
    add_slots_from_paths_into, find_slot, group_slot_into_parent, remove_slot_with_snapshot,
    rename_slot_recursive, reorder_child_slots_by_ids, reorder_slots_by_ids,
    restore_slot_from_snapshot, ungroup_child_slot, AppConfig, RemovedSlotSnapshot, RingSlot,
    SlotAction, SubmenuStyle,
};
use crate::engine::layout::{
    angle_to_inner_insert_index, compute_drag_shifts, compute_drilldown_arc, compute_inner_layout,
    compute_orbital_arc, compute_outer_capsules, distance_to_outer_target, hit_test_outer_capsules,
    is_in_hover_bridge, is_in_outer_safe_corridor, orbital_edit_overlay_rect, InnerSlotLayout,
    OuterArcLayout, OuterCapsuleSpec, WheelMetrics,
};
use crate::engine::physics::{
    converged, converged_angle, exp_smooth, exp_smooth_angle,
};
use crate::polar::ScreenRect;
use crate::stacky::resolve_effective_slots;
use crate::win32::windows::WindowInfo;
use std::collections::HashMap;
use std::f32::consts::FRAC_PI_2;
use std::time::{Duration, Instant};

const DRAG_THRESHOLD_PX: f32 = 6.0;
const DOUBLE_CLICK_MS: u64 = 280;
const DOUBLE_CLICK_SECS: f32 = 0.28;
const UNDO_TIMEOUT_SECS: f32 = 5.0;
const TOAST_TIMEOUT_SECS: f32 = 2.6;
/// 中心圆盘「此刻建议」虚拟展开父 ID（无缝复用三种二级菜单布局与点击启动链）。
pub const HUB_RECOMMEND_PARENT_ID: &str = "__hub_recommend__";
/// 光标处于安全走廊（Amazon Safe Triangle）且停留在其他主槽位上时的切换确认缓冲时间。
const HOVER_SWITCH_DELAY_SECS: f32 = 0.32;
/// 在安全走廊内途经无子项/无窗口的空槽位（如「检索」）时的防误灭缓冲时间。
const HOVER_SWITCH_EMPTY_SLOT_DELAY_SECS: f32 = 0.45;
/// 光标略微滑出面板或走廊边缘进入空白区时的宽限期，防止手部微弧线导致二级菜单瞬间闪灭。
const PANEL_COLLAPSE_GRACE_SECS: f32 = 0.20;
/// 空间抽样最小步长（px）：滤除 1000Hz 游戏鼠标单帧 1~2px 楼梯状像素抖动。
const MOTION_TRAIL_MIN_STEP_PX: f32 = 3.0;
/// 判定宏观移动方向的最小位移窗（px）：短于此位移视为原地微抖，绝不视为背离面板。
const MACRO_MOTION_WINDOW_PX: f32 = 10.0;
const SAFE_CORRIDOR_PAD_PX: f32 = 24.0;
const PANEL_KEEP_ALIVE_PAD_PX: f32 = 10.0;

#[derive(Debug, Clone, PartialEq)]
pub enum OuterItemKind {
    Window {
        parent_id: String,
        hwnd: isize,
        title: String,
        is_minimized: bool,
        is_foreground: bool,
    },
    ChildSlot {
        parent_id: String,
        child_id: String,
        label: String,
        icon_path: Option<String>,
        target_path: Option<String>,
        running_windows: Vec<WindowInfo>,
    },
}

#[derive(Debug, Clone)]
pub enum StateEffect {
    SaveConfig,
    PrewarmIcons(Vec<String>),
    LaunchAction(SlotAction),
    ActivateWindow(isize),
    ShowPreview {
        target_hwnd: isize,
        capsule_rect: ScreenRect,
    },
    HidePreview,
    HideOverlay,
    BeginImeEdit {
        anchor_logical: (f32, f32),
    },
    UpdateImeAnchor {
        anchor_logical: (f32, f32),
    },
    EndImeEdit,
    OpenContextMenu {
        slot_id: String,
        parent_id: Option<String>,
        screen_pos: (i32, i32),
    },
    OpenSettings,
}

#[derive(Debug, Clone)]
pub struct DragState {
    pub is_child: bool,
    pub source_id: String,
    pub source_label: String,
    pub source_icon_path: Option<String>,
    pub source_parent_id: Option<String>,
    pub source_index: usize,
    pub start_x: f32,
    pub start_y: f32,
    pub cur_x: f32,
    pub cur_y: f32,
    pub active: bool,
    pub hover_group_parent_id: Option<String>,
    pub hover_insert_idx: Option<usize>,
    pub hover_remove_zone: bool,
    pub hover_ungroup_ring: bool,
}

#[derive(Debug, Clone)]
pub struct InlineEditState {
    pub slot_id: String,
    pub text: String,
    pub original_text: String,
    pub cursor_chars: usize,
    pub select_all: bool,
    pub ime_comp: String,
    pub blink_phase: f32,
}

#[derive(Debug, Clone)]
pub struct UndoBanner {
    pub snapshot: RemovedSlotSnapshot,
    pub label: String,
    pub remaining_secs: f32,
    pub hovered: bool,
}

#[derive(Debug, Clone)]
pub struct ToastState {
    pub message: String,
    pub remaining_secs: f32,
}

#[derive(Debug, Clone)]
struct LastClick {
    key: String,
    at: Instant,
}

pub struct WheelState {
    pub visible: bool,
    pub closing: bool,
    pub open_progress: f32,
    pub open_target: f32,

    pub is_dark: bool,
    pub metrics: WheelMetrics,
    pub scale_factor: f64,
    pub window_origin_px: (i32, i32),

    pub slots: Vec<RingSlot>,
    pub window_map: HashMap<String, Vec<WindowInfo>>,

    // 内环连续滚动与动画
    pub ring_off: f32,
    pub ring_to: f32,
    pub slot_shifts: Vec<f32>,
    pub slot_shift_targets: Vec<f32>,
    pub slot_scales: Vec<f32>,
    pub active_angle: f32,
    pub active_angle_target: f32,
    pub active_arc_alpha: f32,
    pub remove_ring_alpha: f32,
    pub remove_ring_phase: f32,

    // 悬停与外环展开
    pub hovered_inner_idx: Option<usize>,
    pub expanded_parent_id: Option<String>,
    pub outer_open_progress: f32,
    pub outer_page: usize,
    pub outer_items: Vec<OuterItemKind>,
    pub outer_arc: OuterArcLayout,
    /// 浮岛平滑变形的当前可视化外框 `(left, top, width, height)`：
    /// 仅在同一主槽位内翻页/增删行时原地平滑调整高度；切换不同主槽位时立即钉死新锚点，绝不滑来滑去乱跑。
    pub panel_morph_rect: Option<(f32, f32, f32, f32)>,
    /// 当前光标是否正处于通往二级浮岛的安全走廊或浮岛内部（用于视觉上柔和淡退其余无关主图标，吸收罗技焦点隔离感）。
    pub in_corridor_lock: bool,
    /// 退场钻入进度：`0.0` = 主圆环态，`1.0` = 其余 7 个主图标退场、仅留锚点 + 弧形子气泡态。
    pub drilldown_progress: f32,
    pub hovered_drilldown_back: bool,
    pub hovered_drilldown_anchor: bool,
    pub hovered_outer_idx: Option<usize>,
    pub outer_scales: Vec<f32>,
    pub last_preview_hwnd: Option<isize>,

    // 交互态
    pub pointer_x: f32,
    pub pointer_y: f32,
    pub pointer_inside: bool,
    pub drag: Option<DragState>,
    pub return_anim: Option<(String, f32, f32, f32, f32, f32)>, // (id, cur_x, cur_y, tgt_x, tgt_y, progress)
    pub edit: Option<InlineEditState>,
    pub context_menu_open: bool,
    pub undo: Option<UndoBanner>,
    pub toast: Option<ToastState>,

    // OLE 拖放外部文件
    pub ole_drag_active: bool,
    pub ole_hover_parent_id: Option<String>,
    pub ole_hover_ring: bool,

    // 内部双击跟踪与外环配置快照
    last_click: Option<LastClick>,
    pending_child_click: Option<(String, f32)>,
    /// 安全走廊（Amazon Safe Triangle）起点：记录光标在当前已展开主槽位上最后一次停留的位置，
    /// 用于与当前浮岛四角构成凸包，确保斜向滑向浮岛经过邻居图标时绝不误切！
    safe_corridor_anchor: Option<(f32, f32)>,
    /// 经过空间抽样（步长 >= 3px）的光标近期轨迹，用于计算抗 1000Hz 鼠标楼梯抖动的宏观移动方向。
    motion_trail: Vec<(f32, f32)>,
    /// 当光标在安全走廊内停留在另一主槽位上时的切换确认缓冲 `(target_idx, remaining_secs)`。
    pending_hover_switch: Option<(usize, f32)>,
    /// 当光标略微滑出面板/安全走廊进入空白区时的延迟收起倒计时（避免微偏轨迹导致菜单秒灭）。
    pending_collapse: Option<f32>,
    pub glass_mode: bool,
    pub submenu_style: SubmenuStyle,
    pub center_image_path: Option<String>,
    pub preview_enabled: bool,
    pub scroll_by_page: bool,
    pub show_hover_name: bool,
    pub click_outside_to_close: bool,
    /// 当前槽位是否处于外部只读数据源模式（如 Stacky 分类映射）：禁止原地拖拽重排、删除、改名与外部拖放建槽。
    pub slots_read_only: bool,
    /// Stacky 同源「此刻建议」推荐应用列表（呼出轮盘前按需现算注入）。
    pub recommendations: Vec<RingSlot>,
    /// 光标当前是否正悬停在中心圆盘（Hub）上。
    pub hovered_hub: bool,
    /// 最近一次由轮盘窗口自身 `WM_LBUTTONDOWN` 处理的坐标与时刻，
    /// 用于对同一点击延迟到达的全局钩子 `OutsideClick` 去重（防止点击返回键/撤销按钮后状态变化导致误关闭）。
    last_internal_left_down: Option<(Instant, f32, f32)>,
    pub inner_layout_cache: Vec<InnerSlotLayout>,
}

impl WheelState {
    pub fn new(config: &AppConfig) -> Self {
        let metrics = WheelMetrics::new(
            380.0,
            380.0,
            760.0,
            760.0,
            config.appearance.inner_radius,
            config.appearance.outer_gap,
            config.appearance.slots_per_page,
        );
        let effective = resolve_effective_slots(config);
        let n = effective.slots.len();
        let mut st = Self {
            visible: false,
            closing: false,
            open_progress: 0.0,
            open_target: 0.0,
            is_dark: true,
            metrics,
            scale_factor: 1.0,
            window_origin_px: (0, 0),
            slots: effective.slots,
            window_map: HashMap::new(),
            ring_off: 0.0,
            ring_to: 0.0,
            slot_shifts: vec![0.0; n],
            slot_shift_targets: vec![0.0; n],
            slot_scales: vec![1.0; n],
            active_angle: -FRAC_PI_2,
            active_angle_target: -FRAC_PI_2,
            active_arc_alpha: 0.0,
            remove_ring_alpha: 0.0,
            remove_ring_phase: 0.0,
            hovered_inner_idx: None,
            expanded_parent_id: None,
            outer_open_progress: 0.0,
            outer_page: 0,
            outer_items: Vec::new(),
            outer_arc: OuterArcLayout {
                capsules: Vec::new(),
                panel: None,
                orbital: None,
                drilldown: None,
                center_angle_rad: -FRAC_PI_2,
                half_span_rad: 0.0,
                min_radius: metrics.ring_outer_radius() + 14.0,
                max_radius: metrics.ring_outer_radius() + 14.0,
                outer_page: 0,
                total_outer_pages: 1,
            },
            panel_morph_rect: None,
            in_corridor_lock: false,
            drilldown_progress: 0.0,
            hovered_drilldown_back: false,
            hovered_drilldown_anchor: false,
            hovered_outer_idx: None,
            outer_scales: Vec::new(),
            last_preview_hwnd: None,
            pointer_x: metrics.center_x,
            pointer_y: metrics.center_y,
            pointer_inside: false,
            drag: None,
            return_anim: None,
            edit: None,
            context_menu_open: false,
            undo: None,
            toast: None,
            ole_drag_active: false,
            ole_hover_parent_id: None,
            ole_hover_ring: false,
            last_click: None,
            pending_child_click: None,
            safe_corridor_anchor: None,
            motion_trail: Vec::with_capacity(16),
            pending_hover_switch: None,
            pending_collapse: None,
            glass_mode: config.appearance.glass_mode,
            submenu_style: config.appearance.submenu_style,
            center_image_path: config.appearance.center_image_path.clone(),
            preview_enabled: config.appearance.preview_enabled,
            scroll_by_page: config.appearance.scroll_by_page,
            show_hover_name: config.appearance.show_hover_name,
            click_outside_to_close: config.trigger.click_outside_to_close,
            slots_read_only: effective.read_only,
            recommendations: Vec::new(),
            hovered_hub: false,
            last_internal_left_down: None,
            inner_layout_cache: Vec::new(),
        };
        st.rebuild_inner_layout();
        st
    }

    #[cfg(test)]
    pub fn sync_from_config(&mut self, config: &AppConfig, is_dark: bool) {
        let effective = resolve_effective_slots(config);
        self.sync_from_config_with_slots(config, is_dark, Some((effective.slots, effective.read_only)));
    }

    /// 同步配置到轮盘状态；当 `slots_override` 为 `None` 时保留当前已加载的槽位与只读态（用于 Stacky 指纹未变时零解析热呼出）。
    pub fn sync_from_config_with_slots(
        &mut self,
        config: &AppConfig,
        is_dark: bool,
        slots_override: Option<(Vec<RingSlot>, bool)>,
    ) {
        let style_changed = self.submenu_style != config.appearance.submenu_style;
        let mut slots_changed = false;
        if let Some((slots, read_only)) = slots_override {
            if self.slots != slots || self.slots_read_only != read_only {
                self.slots = slots;
                self.slots_read_only = read_only;
                slots_changed = true;
            }
        }
        self.is_dark = is_dark;
        self.glass_mode = config.appearance.glass_mode;
        self.submenu_style = config.appearance.submenu_style;
        self.center_image_path = config.appearance.center_image_path.clone();
        self.preview_enabled = config.appearance.preview_enabled;
        self.scroll_by_page = config.appearance.scroll_by_page;
        self.show_hover_name = config.appearance.show_hover_name;
        self.click_outside_to_close = config.trigger.click_outside_to_close;
        if self.slots_read_only {
            self.edit = None;
            self.undo = None;
            self.ole_drag_active = false;
            self.ole_hover_parent_id = None;
            self.ole_hover_ring = false;
        }
        self.metrics = WheelMetrics::new(
            self.metrics.center_x,
            self.metrics.center_y,
            self.metrics.logical_w,
            self.metrics.logical_h,
            config.appearance.inner_radius,
            config.appearance.outer_gap,
            config.appearance.slots_per_page,
        );
        self.resize_slot_anim_buffers();
        self.clamp_ring_target();
        self.rebuild_inner_layout();
        if style_changed || slots_changed {
            self.expanded_parent_id = None;
            self.drilldown_progress = 0.0;
            self.outer_open_progress = 0.0;
            self.hovered_outer_idx = None;
            self.hovered_drilldown_back = false;
            self.hovered_drilldown_anchor = false;
            self.rebuild_outer_layout();
        } else if self.expanded_parent_id.is_some() {
            self.rebuild_outer_layout();
        }
    }

    fn resize_slot_anim_buffers(&mut self) {
        let n = self.slots.len();
        self.slot_shifts.resize(n, 0.0);
        self.slot_shift_targets.resize(n, 0.0);
        self.slot_scales.resize(n, 1.0);
    }

    pub fn apply_to_config(&self, config: &mut AppConfig) {
        if self.slots_read_only {
            return;
        }
        config.slots = self.slots.clone();
    }

    pub fn open_at(
        &mut self,
        metrics: WheelMetrics,
        window_origin_px: (i32, i32),
        scale_factor: f64,
        is_dark: bool,
        window_map: HashMap<String, Vec<WindowInfo>>,
    ) {
        self.metrics = metrics;
        self.window_origin_px = window_origin_px;
        self.scale_factor = scale_factor;
        self.is_dark = is_dark;
        self.window_map = window_map;
        self.visible = true;
        self.closing = false;
        self.open_progress = 0.01;
        self.open_target = 1.0;
        self.hovered_inner_idx = None;
        self.hovered_outer_idx = None;
        self.hovered_hub = false;
        self.pending_hover_switch = None;
        self.pending_collapse = None;
        self.safe_corridor_anchor = None;
        self.motion_trail.clear();
        self.expanded_parent_id = None;
        self.outer_items.clear();
        self.outer_open_progress = 0.0;
        self.outer_page = 0;
        self.panel_morph_rect = None;
        self.in_corridor_lock = false;
        self.drilldown_progress = 0.0;
        self.hovered_drilldown_back = false;
        self.hovered_drilldown_anchor = false;
        self.drag = None;
        self.return_anim = None;
        self.edit = None;
        self.context_menu_open = false;
        self.ole_drag_active = false;
        self.ole_hover_parent_id = None;
        self.ole_hover_ring = false;
        self.last_click = None;
        self.pending_child_click = None;
        self.last_internal_left_down = None;
        self.last_preview_hwnd = None;
        self.active_arc_alpha = 0.0;
        self.remove_ring_alpha = 0.0;
        self.pointer_x = metrics.center_x;
        self.pointer_y = metrics.center_y;
        self.slot_shift_targets.fill(0.0);
        self.slot_shifts.fill(0.0);
        self.slot_scales.fill(1.0);
        self.resize_slot_anim_buffers();
        self.clamp_ring_target();
        self.ring_off = self.ring_to;
        self.rebuild_inner_layout();
        self.rebuild_outer_layout();
    }

    pub fn begin_close(&mut self) -> Vec<StateEffect> {
        let mut effects = Vec::new();
        if self.edit.is_some() {
            self.edit = None;
            effects.push(StateEffect::EndImeEdit);
        }
        if self.last_preview_hwnd.take().is_some() {
            effects.push(StateEffect::HidePreview);
        }
        self.drag = None;
        self.context_menu_open = false;
        self.ole_drag_active = false;
        self.ole_hover_parent_id = None;
        self.ole_hover_ring = false;
        self.last_click = None;
        self.pending_child_click = None;
        self.last_internal_left_down = None;
        self.safe_corridor_anchor = None;
        self.motion_trail.clear();
        self.pending_hover_switch = None;
        self.pending_collapse = None;
        if !self.visible {
            return effects;
        }
        self.closing = true;
        self.open_target = 0.0;
        effects
    }

    pub fn force_hidden(&mut self) {
        self.visible = false;
        self.closing = false;
        self.open_progress = 0.0;
        self.open_target = 0.0;
        self.expanded_parent_id = None;
        self.outer_items.clear();
        self.outer_arc.capsules.clear();
        self.outer_arc.panel = None;
        self.outer_arc.orbital = None;
        self.outer_arc.drilldown = None;
        self.panel_morph_rect = None;
        self.in_corridor_lock = false;
        self.drilldown_progress = 0.0;
        self.hovered_drilldown_back = false;
        self.hovered_drilldown_anchor = false;
        self.hovered_inner_idx = None;
        self.hovered_outer_idx = None;
        self.hovered_hub = false;
        self.pending_hover_switch = None;
        self.pending_collapse = None;
        self.safe_corridor_anchor = None;
        self.motion_trail.clear();
        self.drag = None;
        self.edit = None;
        self.last_click = None;
        self.pending_child_click = None;
        self.last_internal_left_down = None;
        self.last_preview_hwnd = None;
        self.undo = None;
    }

    pub fn clamp_ring_target(&mut self) {
        let max_off = self.slots.len().saturating_sub(self.metrics.per_page) as f32;
        self.ring_to = self.ring_to.clamp(0.0, max_off);
        self.ring_off = self.ring_off.clamp(0.0, max_off);
    }

    pub fn rebuild_inner_layout(&mut self) {
        self.inner_layout_cache = compute_inner_layout(
            &self.metrics,
            self.slots.len(),
            self.ring_off,
            &self.slot_shifts,
        );
    }

    pub fn slot_icon_target(slot: &RingSlot) -> Option<String> {
        if let Some(icon) = slot.icon_path.as_deref() {
            let expanded = crate::launcher::expand_env_vars(icon.trim().trim_matches('"'));
            if !expanded.is_empty()
                && (std::path::Path::new(&expanded).exists()
                    || crate::launcher::relocate_versioned_file_path(&expanded).is_some())
            {
                return Some(expanded);
            }
        }
        match &slot.action {
            SlotAction::LaunchApp { target, .. } => Some(target.clone()),
            SlotAction::OpenPath { path } => Some(path.clone()),
            SlotAction::ModuleAction { .. } => None,
        }
    }

    /// 收集当前需在启动/同步时预热的图标路径：
    /// - 独立模式（槽位精简）：全量预热主槽位与子项；
    /// - Stacky 只读大数据集模式：仅预热主槽位（如 11 个分类），子项在首次展开对应分类时按需懒预热，大幅降低冷启动内存与磁盘 IO。
    pub fn all_icon_paths(&self) -> Vec<String> {
        let mut out = Vec::new();
        for s in &self.slots {
            if let Some(p) = Self::slot_icon_target(s) {
                out.push(p);
            }
            if !self.slots_read_only {
                for c in &s.children {
                    if let Some(p) = Self::slot_icon_target(c) {
                        out.push(p);
                    }
                }
            }
        }
        out
    }

    /// 收集指定父槽位下所有子项的图标路径（用于 Stacky 模式展开分类时按需懒预热）。
    pub fn children_icon_paths(&self, parent_id: &str) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(parent) = self.slots.iter().find(|s| s.id == parent_id) {
            for c in &parent.children {
                if let Some(p) = Self::slot_icon_target(c) {
                    out.push(p);
                }
            }
        }
        out
    }

    pub fn rebuild_outer_layout(&mut self) {
        let Some(parent_id) = self.expanded_parent_id.clone() else {
            self.outer_items.clear();
            self.outer_arc = OuterArcLayout {
                capsules: Vec::new(),
                panel: None,
                orbital: None,
                drilldown: None,
                center_angle_rad: -FRAC_PI_2,
                half_span_rad: 0.0,
                min_radius: self.metrics.ring_outer_radius() + 14.0,
                max_radius: self.metrics.ring_outer_radius() + 14.0,
                outer_page: 0,
                total_outer_pages: 1,
            };
            self.panel_morph_rect = None;
            self.in_corridor_lock = false;
            self.hovered_drilldown_back = false;
            self.hovered_drilldown_anchor = false;
            self.outer_scales.clear();
            return;
        };

        let (parent_angle, items) = if parent_id == HUB_RECOMMEND_PARENT_ID {
            let mut items = Vec::with_capacity(self.recommendations.len());
            for rec in &self.recommendations {
                let running = self.window_map.get(&rec.id).cloned().unwrap_or_default();
                items.push(OuterItemKind::ChildSlot {
                    parent_id: HUB_RECOMMEND_PARENT_ID.to_string(),
                    child_id: rec.id.clone(),
                    label: rec.label.clone(),
                    icon_path: rec.icon_path.clone(),
                    target_path: Self::slot_icon_target(rec),
                    running_windows: running,
                });
            }
            (-FRAC_PI_2, items)
        } else {
            let Some(parent_pos) = self.slots.iter().position(|s| s.id == parent_id) else {
                self.expanded_parent_id = None;
                self.outer_items.clear();
                self.outer_arc.capsules.clear();
                self.outer_arc.panel = None;
                self.outer_arc.orbital = None;
                self.outer_arc.drilldown = None;
                self.panel_morph_rect = None;
                self.in_corridor_lock = false;
                self.hovered_drilldown_back = false;
                self.hovered_drilldown_anchor = false;
                self.outer_scales.clear();
                return;
            };

            let parent_angle = self
                .inner_layout_cache
                .iter()
                .find(|l| l.slot_index == parent_pos)
                .map(|l| l.angle_rad)
                .unwrap_or(-FRAC_PI_2);

            let parent = &self.slots[parent_pos];
            let mut items = Vec::new();

            if let Some(wins) = self.window_map.get(&parent.id) {
                for win in wins {
                    items.push(OuterItemKind::Window {
                        parent_id: parent.id.clone(),
                        hwnd: win.hwnd,
                        title: win.title.clone(),
                        is_minimized: win.is_minimized,
                        is_foreground: win.is_foreground,
                    });
                }
            }

            for child in &parent.children {
                let running = self
                    .window_map
                    .get(&child.id)
                    .cloned()
                    .unwrap_or_default();
                items.push(OuterItemKind::ChildSlot {
                    parent_id: parent.id.clone(),
                    child_id: child.id.clone(),
                    label: child.label.clone(),
                    icon_path: child.icon_path.clone(),
                    target_path: Self::slot_icon_target(child),
                    running_windows: running,
                });
            }
            (parent_angle, items)
        };

        let specs: Vec<OuterCapsuleSpec> = items
            .iter()
            .map(|item| match item {
                OuterItemKind::Window { title, hwnd, .. } => OuterCapsuleSpec {
                    key: format!("win-{hwnd}"),
                    label: title.clone(),
                    is_window: true,
                    width_override: None,
                },
                OuterItemKind::ChildSlot {
                    child_id, label, ..
                } => OuterCapsuleSpec {
                    key: format!("child-{child_id}"),
                    label: label.clone(),
                    is_window: false,
                    width_override: None,
                },
            })
            .collect();

        match self.submenu_style {
            SubmenuStyle::DrilldownArc => {
                let arc = compute_drilldown_arc(&self.metrics, parent_angle, &specs, self.outer_page);
                self.outer_page = arc.outer_page;
                self.outer_items = items;
                self.panel_morph_rect = None;
                self.in_corridor_lock = arc.drilldown.is_some();
                self.outer_arc = arc;
                self.outer_scales.resize(self.outer_arc.capsules.len(), 1.0);
            }
            SubmenuStyle::OrbitalArc => {
                let arc = compute_orbital_arc(&self.metrics, parent_angle, &specs, self.outer_page);
                self.outer_page = arc.outer_page;
                self.outer_items = items;
                self.panel_morph_rect = None;
                if arc.orbital.is_none() {
                    self.in_corridor_lock = false;
                }
                self.outer_arc = arc;
                self.outer_scales.resize(self.outer_arc.capsules.len(), 1.0);
            }
            SubmenuStyle::SatelliteIsland => {
                let old_panel = self.outer_arc.panel;
                let arc =
                    compute_outer_capsules(&self.metrics, parent_angle, &specs, self.outer_page);
                self.outer_page = arc.outer_page;
                self.outer_items = items;
                if let Some(p) = arc.panel {
                    let in_place_resize = old_panel.is_some_and(|prev| {
                        prev.dock_side == p.dock_side
                            && (prev.left - p.left).abs() <= 4.0
                            && (prev.top - p.top).abs() <= 16.0
                            && self.outer_open_progress >= 0.08
                    });
                    if !in_place_resize || self.panel_morph_rect.is_none() {
                        self.panel_morph_rect =
                            Some((p.left, p.top, p.right - p.left, p.bottom - p.top));
                    }
                } else {
                    self.panel_morph_rect = None;
                    self.in_corridor_lock = false;
                }
                self.outer_arc = arc;
                self.outer_scales.resize(self.outer_arc.capsules.len(), 1.0);
            }
        }
    }

    /// 退出二级退场弧形菜单，丝滑返回主圆环态。
    pub fn exit_drilldown(&mut self, effects: &mut Vec<StateEffect>) {
        self.expanded_parent_id = None;
        self.outer_page = 0;
        self.hovered_outer_idx = None;
        self.hovered_drilldown_back = false;
        self.hovered_drilldown_anchor = false;
        self.pending_child_click = None;
        self.pending_hover_switch = None;
        self.pending_collapse = None;
        self.clear_preview(effects);
        self.rebuild_outer_layout();
    }

    /// 底部 5 秒「撤销」胶囊的逻辑矩形 `(left, top, right, bottom)`；
    /// 若底部有向下停靠的二级浮岛可能重叠，自动避让到窗口顶部居中。
    pub fn undo_button_rect(&self) -> Option<(f32, f32, f32, f32)> {
        self.undo.as_ref()?;
        let w = 232.0;
        let h = 38.0;
        let cx = self.metrics.logical_w * 0.5;
        let bottom_y = (self.metrics.logical_h - 18.0).max(h + 8.0);
        let default_rect = (cx - w * 0.5, bottom_y - h, cx + w * 0.5, bottom_y);

        let overlaps_panel = self.outer_arc.hover_bounds().is_some_and(|(l, t, r, b)| {
            r > default_rect.0 - 6.0
                && l < default_rect.2 + 6.0
                && b > default_rect.1 - 6.0
                && t < default_rect.3 + 6.0
        });
        if overlaps_panel {
            Some((cx - w * 0.5, 16.0, cx + w * 0.5, 16.0 + h))
        } else {
            Some(default_rect)
        }
    }

    pub fn is_in_undo_button(&self, mx: f32, my: f32) -> bool {
        if let Some((l, t, r, b)) = self.undo_button_rect() {
            mx >= l && mx <= r && my >= t && my <= b
        } else {
            false
        }
    }

    /// 逐帧物理阻尼步进；返回 `true` 表示仍有活跃动画需要下一帧，`false` 表示已完全收敛可停止 `WM_TIMER`。
    pub fn tick(&mut self, dt: f32) -> (bool, Vec<StateEffect>) {
        let mut effects = Vec::new();
        let clamped_dt = dt.clamp(0.0, 0.05);
        let mut dirty = false;

        // 1. 整体入场 / 收起进度
        let open_speed = if self.closing { 18.0 } else { 15.0 };
        if !converged(self.open_progress, self.open_target, 0.002) {
            self.open_progress = exp_smooth(self.open_progress, self.open_target, open_speed, clamped_dt);
            dirty = true;
        } else {
            self.open_progress = self.open_target;
            if self.closing {
                self.force_hidden();
                effects.push(StateEffect::HideOverlay);
                return (false, effects);
            }
        }

        // 2. 内环连续滚动追随
        if !converged(self.ring_off, self.ring_to, 0.002) {
            self.ring_off = exp_smooth(self.ring_off, self.ring_to, 15.0, clamped_dt);
            dirty = true;
        } else if self.ring_off != self.ring_to {
            self.ring_off = self.ring_to;
        }

        // 3. 拖拽让位平滑滑动
        let mut shift_changed = false;
        for (cur, &tgt) in self.slot_shifts.iter_mut().zip(self.slot_shift_targets.iter()) {
            if !converged(*cur, tgt, 0.003) {
                *cur = exp_smooth(*cur, tgt, 16.0, clamped_dt);
                shift_changed = true;
                dirty = true;
            } else if *cur != tgt {
                *cur = tgt;
                shift_changed = true;
            }
        }
        if shift_changed || dirty {
            self.rebuild_inner_layout();
        }

        // 4. 内环无框图标悬停轻盈放大（~1.13x，其余温和保持克制重心）
        for (i, sc) in self.slot_scales.iter_mut().enumerate() {
            let tgt = if self.drag.as_ref().is_some_and(|d| d.active && !d.is_child && d.source_index == i) {
                0.88
            } else if self.hovered_inner_idx == Some(i)
                || self
                    .ole_hover_parent_id
                    .as_deref()
                    .is_some_and(|id| self.slots.get(i).is_some_and(|s| s.id == id))
                || self
                    .drag
                    .as_ref()
                    .and_then(|d| d.hover_group_parent_id.as_deref())
                    .is_some_and(|id| self.slots.get(i).is_some_and(|s| s.id == id))
            {
                1.13
            } else if self.hovered_inner_idx.is_some() {
                0.96
            } else {
                1.0
            };
            if !converged(*sc, tgt, 0.002) {
                *sc = exp_smooth(*sc, tgt, 19.0, clamped_dt);
                dirty = true;
            } else {
                *sc = tgt;
            }
        }

        // 5. 圆弧磁吸高亮扇段旋转追随
        let target_arc_alpha = if self.hovered_inner_idx.is_some() || self.expanded_parent_id.is_some() {
            1.0
        } else {
            0.0
        };
        if !converged_angle(self.active_angle, self.active_angle_target, 0.002) {
            self.active_angle =
                exp_smooth_angle(self.active_angle, self.active_angle_target, 18.0, clamped_dt);
            dirty = true;
        } else {
            self.active_angle = self.active_angle_target;
        }
        if !converged(self.active_arc_alpha, target_arc_alpha, 0.004) {
            self.active_arc_alpha =
                exp_smooth(self.active_arc_alpha, target_arc_alpha, 14.0, clamped_dt);
            dirty = true;
        } else {
            self.active_arc_alpha = target_arc_alpha;
        }

        // 6. 退场钻入进度（仅 DrilldownArc 模式生效）、外环绽放与行悬停微放大
        let outer_target = if self.expanded_parent_id.is_some() && !self.outer_arc.capsules.is_empty() {
            1.0
        } else {
            0.0
        };
        let drilldown_target = if self.submenu_style == SubmenuStyle::DrilldownArc {
            outer_target
        } else {
            0.0
        };
        if !converged(self.drilldown_progress, drilldown_target, 0.003) {
            let speed = if drilldown_target > 0.5 { 18.0 } else { 20.0 };
            self.drilldown_progress =
                exp_smooth(self.drilldown_progress, drilldown_target, speed, clamped_dt);
            dirty = true;
        } else {
            self.drilldown_progress = drilldown_target;
        }
        if !converged(self.outer_open_progress, outer_target, 0.003) {
            let speed = if outer_target > 0.5 { 19.0 } else { 22.0 };
            self.outer_open_progress =
                exp_smooth(self.outer_open_progress, outer_target, speed, clamped_dt);
            dirty = true;
        } else {
            self.outer_open_progress = outer_target;
            if outer_target <= 0.0 {
                self.panel_morph_rect = None;
            }
        }

        if let Some(target_p) = self.outer_arc.panel {
            let tgt_l = target_p.left;
            let tgt_t = target_p.top;
            let tgt_w = target_p.right - target_p.left;
            let tgt_h = target_p.bottom - target_p.top;
            match self.panel_morph_rect {
                Some((mut l, mut t, mut w, mut h)) => {
                    let speed = 28.0;
                    let eps = 0.25;
                    let mut moved = false;
                    if !converged(l, tgt_l, eps) {
                        l = exp_smooth(l, tgt_l, speed, clamped_dt);
                        moved = true;
                    } else {
                        l = tgt_l;
                    }
                    if !converged(t, tgt_t, eps) {
                        t = exp_smooth(t, tgt_t, speed, clamped_dt);
                        moved = true;
                    } else {
                        t = tgt_t;
                    }
                    if !converged(w, tgt_w, eps) {
                        w = exp_smooth(w, tgt_w, speed, clamped_dt);
                        moved = true;
                    } else {
                        w = tgt_w;
                    }
                    if !converged(h, tgt_h, eps) {
                        h = exp_smooth(h, tgt_h, speed, clamped_dt);
                        moved = true;
                    } else {
                        h = tgt_h;
                    }
                    self.panel_morph_rect = Some((l, t, w, h));
                    if moved {
                        dirty = true;
                    }
                }
                None => {
                    self.panel_morph_rect = Some((tgt_l, tgt_t, tgt_w, tgt_h));
                }
            }
        }

        for (i, sc) in self.outer_scales.iter_mut().enumerate() {
            let cap_idx = self.outer_arc.capsules.get(i).map(|c| c.index);
            let tgt = if self.hovered_outer_idx.is_some() && self.hovered_outer_idx == cap_idx {
                1.07
            } else {
                1.0
            };
            if !converged(*sc, tgt, 0.002) {
                *sc = exp_smooth(*sc, tgt, 20.0, clamped_dt);
                dirty = true;
            } else {
                *sc = tgt;
            }
        }

        // 7. 移除虚线环旋转
        let rm_target = if self.drag.as_ref().is_some_and(|d| d.active) {
            if self.drag.as_ref().is_some_and(|d| d.hover_remove_zone) {
                1.0
            } else {
                0.55
            }
        } else {
            0.0
        };
        if !converged(self.remove_ring_alpha, rm_target, 0.005) {
            self.remove_ring_alpha = exp_smooth(self.remove_ring_alpha, rm_target, 14.0, clamped_dt);
            dirty = true;
        } else {
            self.remove_ring_alpha = rm_target;
        }
        if self.remove_ring_alpha > 0.02 {
            self.remove_ring_phase = (self.remove_ring_phase + clamped_dt * 1.4) % 100.0;
            dirty = true;
        }

        // 8. 松手飞回动画（0.22s 弹性归位）
        if let Some((_, ref mut cx, ref mut cy, tx, ty, ref mut p)) = self.return_anim {
            *p += clamped_dt / 0.22;
            if *p >= 1.0 {
                self.return_anim = None;
            } else {
                *cx = exp_smooth(*cx, tx, 20.0, clamped_dt);
                *cy = exp_smooth(*cy, ty, 20.0, clamped_dt);
                dirty = true;
            }
        }

        // 9. 编辑光标闪烁
        if let Some(edit) = &mut self.edit {
            edit.blink_phase = (edit.blink_phase + clamped_dt) % 1.0;
            dirty = true;
        }

        // 9.5 子应用单击延迟触发（留出双击原地改名窗口，避免双击误启动并关窗）
        if let Some((child_id, rem)) = self.pending_child_click.take() {
            let next_rem = rem - clamped_dt;
            if next_rem <= 0.0 {
                self.launch_or_activate_slot(&child_id, true, &mut effects);
            } else {
                self.pending_child_click = Some((child_id, next_rem));
            }
            dirty = true;
        }

        // 9.6 安全走廊切换缓冲倒计时：若用户在安全走廊内的另一个主槽位上确实停稳达到阈值，
        // 则切换到该新主槽位；若用户持续朝浮岛移动，则在 on_pointer_move 中自动续期绝不抢走浮岛。
        if let Some((target_idx, rem)) = self.pending_hover_switch.take() {
            let next_rem = rem - clamped_dt;
            if next_rem <= 0.0 {
                if self.hit_test_inner_tile(self.pointer_x, self.pointer_y) == Some(target_idx) {
                    self.switch_inner_hover_to(target_idx, &mut effects);
                }
            } else {
                self.pending_hover_switch = Some((target_idx, next_rem));
            }
            dirty = true;
        }

        // 9.7 离开面板/安全走廊后的空白区宽限倒计时：避免手部微弧线稍微擦出走廊边界 1 帧就瞬间闪灭菜单。
        if let Some(rem) = self.pending_collapse.take() {
            let next_rem = rem - clamped_dt;
            if next_rem <= 0.0 {
                if self.expanded_parent_id.take().is_some() {
                    self.safe_corridor_anchor = None;
                    self.outer_page = 0;
                    self.hovered_outer_idx = None;
                    self.rebuild_outer_layout();
                    self.clear_preview(&mut effects);
                }
            } else {
                self.pending_collapse = Some(next_rem);
            }
            dirty = true;
        }

        // 10. 撤销倒计时与轻提示倒计时
        if let Some(undo) = &mut self.undo {
            undo.remaining_secs -= clamped_dt;
            if undo.remaining_secs <= 0.0 {
                self.undo = None;
            }
            dirty = true;
        }
        if let Some(toast) = &mut self.toast {
            toast.remaining_secs -= clamped_dt;
            if toast.remaining_secs <= 0.0 {
                self.toast = None;
            }
            dirty = true;
        }

        // 如果外环正在变化且未处于拖出移除态，保持几何同步
        if self.expanded_parent_id.is_some() && shift_changed {
            self.rebuild_outer_layout();
        }

        (dirty, effects)
    }

    pub fn on_wheel(&mut self, delta: i32) -> (bool, Vec<StateEffect>) {
        let mut effects = Vec::new();
        if !self.visible || self.closing || self.edit.is_some() {
            return (false, effects);
        }
        let step_dir = if delta > 0 { -1.0 } else { 1.0 };

        // 二级菜单翻页（侧翼浮岛按面板矩形判定；同心外环按极坐标扇环/环带与页码区判定，绝不误吞主圆环滚轮）
        let in_outer_wheel_zone = if let Some(p) = self.outer_arc.panel {
            self.pointer_x >= p.left - 8.0
                && self.pointer_x <= p.right + 8.0
                && self.pointer_y >= p.top - 8.0
                && self.pointer_y <= p.bottom + 8.0
        } else if let Some(ref orbital) = self.outer_arc.orbital {
            let (ix, iy) = orbital.page_indicator_pos;
            let on_indicator =
                (self.pointer_x - ix).abs() <= 26.0 && (self.pointer_y - iy).abs() <= 14.0;
            let dist_c = (self.pointer_x - orbital.center_x).hypot(self.pointer_y - orbital.center_y);
            on_indicator
                || hit_test_outer_capsules(self.pointer_x, self.pointer_y, &self.outer_arc, 8.0)
                    .is_some()
                || (dist_c >= orbital.r_in - 6.0
                    && distance_to_outer_target(self.pointer_x, self.pointer_y, &self.outer_arc)
                        <= 14.0)
        } else {
            false
        };
        if self.outer_arc.total_outer_pages > 1
            && self.expanded_parent_id.is_some()
            && (self.outer_arc.drilldown.is_some()
                || self.hovered_outer_idx.is_some()
                || in_outer_wheel_zone)
        {
            let next = if step_dir > 0.0 {
                (self.outer_page + 1).min(self.outer_arc.total_outer_pages - 1)
            } else {
                self.outer_page.saturating_sub(1)
            };
            if next != self.outer_page {
                self.outer_page = next;
                self.hovered_outer_idx = None;
                self.pending_child_click = None;
                self.clear_preview(&mut effects);
                self.rebuild_outer_layout();
                return (true, effects);
            }
        }

        if self.slots.len() <= self.metrics.per_page {
            return (false, effects);
        }

        let delta_slots = if self.scroll_by_page {
            step_dir * self.metrics.per_page as f32
        } else {
            step_dir
        };
        let max_off = self.slots.len().saturating_sub(self.metrics.per_page) as f32;
        let next = (self.ring_to + delta_slots).clamp(0.0, max_off);
        if (next - self.ring_to).abs() > 0.001 {
            self.ring_to = next;
            self.hovered_outer_idx = None;
            self.pending_child_click = None;
            self.clear_preview(&mut effects);
            self.rebuild_inner_layout();
            if self.expanded_parent_id.is_some() {
                self.rebuild_outer_layout();
            }
            return (true, effects);
        }
        (false, effects)
    }

    /// 按住呼出（Hold）模式松手触发：若光标正悬停在某个外环窗口/子应用或内环主槽位上，
    /// 直接激活/启动该项并收起；否则直接优雅收起。
    pub fn on_hold_release(&mut self) -> Vec<StateEffect> {
        let mut effects = Vec::new();
        if !self.visible || self.closing {
            return effects;
        }
        if self.edit.is_some() || self.context_menu_open || self.drag.is_some() {
            return effects;
        }
        self.pending_child_click = None;

        if let Some(cap_idx) = self.hovered_outer_idx {
            match self.outer_items.get(cap_idx).cloned() {
                Some(OuterItemKind::Window { hwnd, .. }) => {
                    self.clear_preview(&mut effects);
                    effects.push(StateEffect::ActivateWindow(hwnd));
                    effects.extend(self.begin_close());
                    return effects;
                }
                Some(OuterItemKind::ChildSlot { child_id, .. }) => {
                    self.launch_or_activate_slot(&child_id, true, &mut effects);
                    return effects;
                }
                None => {}
            }
        }

        if let Some(idx) = self.hovered_inner_idx {
            if let Some(slot_id) = self.slots.get(idx).map(|s| s.id.clone()) {
                self.launch_or_activate_slot(&slot_id, false, &mut effects);
                return effects;
            }
        }

        effects.extend(self.begin_close());
        effects
    }

    /// 记录经过空间抽样（>= 3px）的光标轨迹点，天然滤除 1000Hz 高回报率鼠标单帧 1~2px 楼梯抖动。
    fn push_motion_sample(&mut self, mx: f32, my: f32) {
        if let Some(&(lx, ly)) = self.motion_trail.last() {
            if (mx - lx).hypot(my - ly) < MOTION_TRAIL_MIN_STEP_PX {
                return;
            }
        }
        if self.motion_trail.len() >= 16 {
            self.motion_trail.remove(0);
        }
        self.motion_trail.push((mx, my));
    }

    /// 取距离当前点至少 `MACRO_MOTION_WINDOW_PX`（10px）的最近历史参考点，计算宏观移动向量；
    /// 若近期累计移动不足 10px，返回 `None`（视作原地微停/手抖，绝不触发背离判定）。
    fn macro_motion_reference(&self, mx: f32, my: f32) -> Option<(f32, f32)> {
        for &(px, py) in self.motion_trail.iter().rev() {
            if (mx - px).hypot(my - py) >= MACRO_MOTION_WINDOW_PX {
                return Some((px, py));
            }
        }
        None
    }

    /// 评估某内环槽位是否拥有二级菜单（已有运行窗口或分组子应用）。
    fn slot_has_outer_menu(&self, idx: usize) -> bool {
        let Some(slot) = self.slots.get(idx) else {
            return false;
        };
        !slot.children.is_empty()
            || self
                .window_map
                .get(&slot.id)
                .is_some_and(|wins| !wins.is_empty())
    }

    /// 立即切换悬停与展开态到指定的内环主槽位索引。
    fn switch_inner_hover_to(&mut self, idx: usize, effects: &mut Vec<StateEffect>) {
        self.hovered_inner_idx = Some(idx);
        self.pending_hover_switch = None;
        self.pending_collapse = None;
        self.in_corridor_lock = false;
        if let Some(layout) = self.inner_layout_cache.iter().find(|l| l.slot_index == idx) {
            self.active_angle_target = layout.angle_rad;
            self.safe_corridor_anchor = Some((self.pointer_x, self.pointer_y));
        }
        let new_parent_id = self.slots.get(idx).map(|s| s.id.clone());
        if new_parent_id != self.expanded_parent_id {
            self.expanded_parent_id = new_parent_id;
            self.outer_page = 0;
            self.rebuild_outer_layout();
            // 每次切换到不同主槽位，一律直接钉死新目标位置并原地极速淡入，绝不再让面板跟着滑来滑去！
            if let Some(p) = self.outer_arc.panel {
                self.panel_morph_rect =
                    Some((p.left, p.top, p.right - p.left, p.bottom - p.top));
            }
            self.outer_open_progress = 0.0;
        }
        self.clear_preview(effects);
    }

    pub fn on_pointer_move(&mut self, mx: f32, my: f32) -> Vec<StateEffect> {
        let mut effects = Vec::new();
        self.push_motion_sample(mx, my);
        let macro_ref = self.macro_motion_reference(mx, my);
        self.pointer_x = mx;
        self.pointer_y = my;
        self.pointer_inside = true;
        self.hovered_hub = self.outer_arc.drilldown.is_none()
            && (mx - self.metrics.center_x).hypot(my - self.metrics.center_y)
                <= self.metrics.hub_radius() + 2.0;

        let undo_hovered = self.is_in_undo_button(mx, my);
        if let Some(undo) = &mut self.undo {
            undo.hovered = undo_hovered;
        }

        // 若正在拖拽，实时计算让位开缝、归组目标或移除环
        if self.drag.is_some() {
            self.pending_hover_switch = None;
            self.pending_collapse = None;
            if self.last_preview_hwnd.take().is_some() {
                effects.push(StateEffect::HidePreview);
            }
            self.update_drag_move(mx, my);
            return effects;
        }

        if self.edit.is_some() || self.context_menu_open {
            return effects;
        }

        // ── 模式 B：退场钻入式弧形二级菜单（DrilldownArc）──
        if self.submenu_style == SubmenuStyle::DrilldownArc {
            if let Some(dd) = self.outer_arc.drilldown.clone() {
                self.hovered_inner_idx = None;
                let (bl, bt, br, bb) = dd.back_rect;
                self.hovered_drilldown_back =
                    mx >= bl - 4.0 && mx <= br + 4.0 && my >= bt - 4.0 && my <= bb + 4.0;
                self.hovered_drilldown_anchor = !self.hovered_drilldown_back
                    && (mx - dd.anchor_cx).hypot(my - dd.anchor_cy) <= dd.anchor_r + 5.0;

                if self.hovered_drilldown_back || self.hovered_drilldown_anchor {
                    self.hovered_outer_idx = None;
                    self.clear_preview(&mut effects);
                    return effects;
                }

                if let Some(cap_idx) = hit_test_outer_capsules(mx, my, &self.outer_arc, 4.0) {
                    self.hovered_outer_idx = Some(cap_idx);
                    self.update_preview_for_outer(cap_idx, &mut effects);
                    return effects;
                }
                self.hovered_outer_idx = None;
                self.clear_preview(&mut effects);
                return effects;
            }

            // 主圆环态：悬停只高亮当前主图标，不自动弹出任何浮动面板
            self.hovered_outer_idx = None;
            self.hovered_drilldown_back = false;
            self.hovered_drilldown_anchor = false;
            let hit_inner = self.hit_test_inner_tile(mx, my);
            self.hovered_inner_idx = hit_inner;
            if let Some(idx) = hit_inner {
                if let Some(layout) = self.inner_layout_cache.iter().find(|l| l.slot_index == idx) {
                    self.active_angle_target = layout.angle_rad;
                }
            }
            self.clear_preview(&mut effects);
            return effects;
        }

        // ── 模式 A / C：悬停直出二级菜单（SatelliteIsland 侧翼浮岛 & OrbitalArc 同心外环）──
        self.hovered_drilldown_back = false;
        self.hovered_drilldown_anchor = false;

        // 1. 整卡/外环包络保活 + 外环条目命中（0ms 生效不卡动画进度门槛）
        if self.expanded_parent_id.is_some() && !self.outer_arc.capsules.is_empty() {
            if let Some(cap_idx) = hit_test_outer_capsules(mx, my, &self.outer_arc, 4.0) {
                self.hovered_outer_idx = Some(cap_idx);
                self.hovered_inner_idx = None;
                self.pending_hover_switch = None;
                self.pending_collapse = None;
                self.in_corridor_lock = true;
                self.update_preview_for_outer(cap_idx, &mut effects);
                return effects;
            }
            if let Some(panel) = self.outer_arc.panel {
                let (keep_l, keep_t, keep_r, keep_b) =
                    if let Some((ml, mt, mw, mh)) = self.panel_morph_rect {
                        (
                            panel.left.min(ml),
                            panel.top.min(mt),
                            panel.right.max(ml + mw),
                            panel.bottom.max(mt + mh),
                        )
                    } else {
                        (panel.left, panel.top, panel.right, panel.bottom)
                    };
                if mx >= keep_l - PANEL_KEEP_ALIVE_PAD_PX
                    && mx <= keep_r + PANEL_KEEP_ALIVE_PAD_PX
                    && my >= keep_t - PANEL_KEEP_ALIVE_PAD_PX
                    && my <= keep_b + PANEL_KEEP_ALIVE_PAD_PX
                {
                    self.hovered_outer_idx = None;
                    self.hovered_inner_idx = None;
                    self.pending_hover_switch = None;
                    self.pending_collapse = None;
                    self.in_corridor_lock = true;
                    self.clear_preview(&mut effects);
                    return effects;
                }
            } else if self.outer_arc.orbital.is_some() {
                // 紧贴同心扇环：在主环外沿 4.5px 缝隙及切片间 3.5px 细缝内无缝保活，
                // 避免松散外接矩形把镂空圆环内侧或圆心空白区误保活。
                let dist_center = (mx - self.metrics.center_x).hypot(my - self.metrics.center_y);
                let ring_out = self.metrics.ring_outer_radius();
                if dist_center >= ring_out - 1.5
                    && distance_to_outer_target(mx, my, &self.outer_arc)
                        <= PANEL_KEEP_ALIVE_PAD_PX + 4.0
                    && self.hit_test_inner_tile(mx, my).is_none()
                {
                    self.hovered_outer_idx = None;
                    self.hovered_inner_idx = None;
                    self.pending_hover_switch = None;
                    self.pending_collapse = None;
                    self.in_corridor_lock = true;
                    self.clear_preview(&mut effects);
                    return effects;
                }
            }
        }
        self.hovered_outer_idx = None;

        // 当中心圆盘「此刻建议」由用户主动点击展开时，锁定推荐焦点：
        // 光标从圆心向上滑向推荐浮岛/外环经过 12 点钟主槽位时绝不误切，同时柔和淡退无关内环图标。
        if self.expanded_parent_id.as_deref() == Some(HUB_RECOMMEND_PARENT_ID) {
            self.hovered_inner_idx = None;
            self.pending_hover_switch = None;
            self.pending_collapse = None;
            self.in_corridor_lock = true;
            self.clear_preview(&mut effects);
            return effects;
        }

        // 2. 检测内环磁贴命中（叠加抗 1K/8K 鼠标单帧抖动的宏观安全走廊保护）
        let hit_inner = self.hit_test_inner_tile(mx, my);
        if let Some(idx) = hit_inner {
            let was_collapsing = self.pending_collapse.is_some();
            self.pending_collapse = None;
            let hit_slot_id = self.slots.get(idx).map(|s| s.id.as_str());
            let is_same_expanded =
                hit_slot_id.is_some() && hit_slot_id == self.expanded_parent_id.as_deref();

            if is_same_expanded {
                self.hovered_inner_idx = Some(idx);
                self.pending_hover_switch = None;
                self.in_corridor_lock = false;
                self.safe_corridor_anchor = Some((mx, my));
                if let Some(layout) = self.inner_layout_cache.iter().find(|l| l.slot_index == idx) {
                    self.active_angle_target = layout.angle_rad;
                }
                self.clear_preview(&mut effects);
                return effects;
            }

            if !was_collapsing {
                if let Some(pid) = self.expanded_parent_id.as_deref() {
                if self.outer_arc.hover_bounds().is_some() && !self.outer_arc.capsules.is_empty() {
                    let parent_center = self
                        .slots
                        .iter()
                        .position(|s| s.id == pid)
                        .and_then(|pos| {
                            self.inner_layout_cache
                                .iter()
                                .find(|l| l.slot_index == pos)
                                .map(|l| (l.cx, l.cy))
                        });

                    let in_corridor_from_parent = parent_center.is_some_and(|(px, py)| {
                        is_in_outer_safe_corridor(
                            mx,
                            my,
                            px,
                            py,
                            &self.outer_arc,
                            SAFE_CORRIDOR_PAD_PX,
                        )
                    });
                    let in_corridor_from_anchor = self.safe_corridor_anchor.is_some_and(|(ax, ay)| {
                        is_in_outer_safe_corridor(
                            mx,
                            my,
                            ax,
                            ay,
                            &self.outer_arc,
                            SAFE_CORRIDOR_PAD_PX,
                        )
                    });

                    if in_corridor_from_parent || in_corridor_from_anchor {
                        let is_orbital = self.outer_arc.orbital.is_some();
                        let (moving_toward_or_hovering, actively_approaching) =
                            if let Some((rx, ry)) = macro_ref {
                                let vx = mx - rx;
                                let vy = my - ry;
                                let move_len = vx.hypot(vy).max(1e-4);
                                let d_ref = distance_to_outer_target(rx, ry, &self.outer_arc);
                                let d_cur = distance_to_outer_target(mx, my, &self.outer_arc);
                                let mut max_cos = -1.0f32;
                                if let Some(p) = self.outer_arc.panel {
                                    let panel_cx = (p.left + p.right) * 0.5;
                                    let panel_cy = (p.top + p.bottom) * 0.5;
                                    let anchors = [
                                        (p.left, p.top),
                                        (p.right, p.top),
                                        (p.right, p.bottom),
                                        (p.left, p.bottom),
                                        (panel_cx, p.top),
                                        (panel_cx, p.bottom),
                                        (p.left, panel_cy),
                                        (p.right, panel_cy),
                                    ];
                                    for &(ax, ay) in &anchors {
                                        let tx = ax - rx;
                                        let ty = ay - ry;
                                        let tl = tx.hypot(ty).max(1e-4);
                                        let c = (vx * tx + vy * ty) / (move_len * tl);
                                        if c > max_cos {
                                            max_cos = c;
                                        }
                                    }
                                    let toward = d_cur <= d_ref + 6.0 || max_cos > 0.08;
                                    let approaching = d_cur < d_ref - 1.5 || max_cos > 0.42;
                                    (toward, approaching)
                                } else {
                                    // 紧贴同心弯曲扇环（OrbitalArc）：沿内环切向在相邻主槽位间滑动（如 6 点 <-> 4:30）
                                    // 应 0ms 瞬切无卡顿；仅当光标明显径向向外冲出内环奔向扇环时才短暂防擦碰保护。
                                    let r_ref = (rx - self.metrics.center_x)
                                        .hypot(ry - self.metrics.center_y);
                                    let r_cur = (mx - self.metrics.center_x)
                                        .hypot(my - self.metrics.center_y);
                                    let radial_outward = r_cur > r_ref + 1.2 && d_cur < d_ref - 1.2;
                                    (radial_outward, radial_outward)
                                }
                            } else if is_orbital {
                                (false, false)
                            } else {
                                (true, false)
                            };

                        if moving_toward_or_hovering {
                            self.in_corridor_lock = true;
                            let switch_delay = if is_orbital {
                                0.14
                            } else if self.slot_has_outer_menu(idx) {
                                HOVER_SWITCH_DELAY_SECS
                            } else {
                                HOVER_SWITCH_EMPTY_SLOT_DELAY_SECS
                            };
                            if actively_approaching {
                                self.pending_hover_switch = Some((idx, switch_delay));
                            } else if !matches!(self.pending_hover_switch, Some((t, _)) if t == idx)
                            {
                                self.pending_hover_switch = Some((idx, switch_delay));
                            }
                            self.clear_preview(&mut effects);
                            return effects;
                        }
                    }
                }
            }
            }

            self.switch_inner_hover_to(idx, &mut effects);
            return effects;
        }

        self.hovered_inner_idx = None;
        self.pending_hover_switch = None;

        // 3. Hover Bridge + 200ms 空白区宽限
        if let Some(pid) = self.expanded_parent_id.clone() {
            let mut keep_open = false;
            if self.outer_arc.hover_bounds().is_some() {
                if let Some((ax, ay)) = self.safe_corridor_anchor {
                    if is_in_outer_safe_corridor(
                        mx,
                        my,
                        ax,
                        ay,
                        &self.outer_arc,
                        SAFE_CORRIDOR_PAD_PX,
                    ) {
                        keep_open = true;
                    }
                }
            }
            if !keep_open {
                if let Some(parent_pos) = self.slots.iter().position(|s| s.id == pid) {
                    if let Some(layout) = self
                        .inner_layout_cache
                        .iter()
                        .find(|l| l.slot_index == parent_pos)
                    {
                        if is_in_hover_bridge(mx, my, &self.metrics, layout.angle_rad, &self.outer_arc)
                        {
                            keep_open = true;
                        }
                    }
                }
            }
            if self.expanded_parent_id.as_deref() == Some(HUB_RECOMMEND_PARENT_ID) {
                keep_open = true;
            }
            if keep_open {
                self.pending_collapse = None;
                self.in_corridor_lock = true;
                self.clear_preview(&mut effects);
                return effects;
            }
            self.in_corridor_lock = false;
            if self.pending_collapse.is_none() {
                self.pending_collapse = Some(PANEL_COLLAPSE_GRACE_SECS);
            }
        }

        self.clear_preview(&mut effects);
        effects
    }

    pub fn on_pointer_leave(&mut self) -> Vec<StateEffect> {
        let mut effects = Vec::new();
        self.pointer_inside = false;
        if self.drag.is_some()
            || self.edit.is_some()
            || self.context_menu_open
            || self.ole_drag_active
        {
            return effects;
        }
        self.hovered_inner_idx = None;
        self.hovered_outer_idx = None;
        self.hovered_hub = false;
        self.hovered_drilldown_back = false;
        self.hovered_drilldown_anchor = false;
        self.pending_hover_switch = None;
        self.pending_collapse = None;
        self.safe_corridor_anchor = None;
        self.motion_trail.clear();
        if let Some(undo) = &mut self.undo {
            undo.hovered = false;
        }
        if matches!(
            self.submenu_style,
            SubmenuStyle::SatelliteIsland | SubmenuStyle::OrbitalArc
        ) && self.expanded_parent_id.is_some()
        {
            if self.pending_collapse.is_none() {
                self.pending_collapse = Some(PANEL_COLLAPSE_GRACE_SECS);
            }
        }
        self.clear_preview(&mut effects);
        effects
    }

    pub fn cancel_drag(&mut self) {
        self.drag = None;
        self.slot_shift_targets.fill(0.0);
    }

    fn clear_preview(&mut self, effects: &mut Vec<StateEffect>) {
        if self.last_preview_hwnd.take().is_some() {
            effects.push(StateEffect::HidePreview);
        }
    }

    fn update_preview_for_outer(&mut self, cap_idx: usize, effects: &mut Vec<StateEffect>) {
        if !self.preview_enabled {
            self.clear_preview(effects);
            return;
        }
        let target_hwnd = match self.outer_items.get(cap_idx) {
            Some(OuterItemKind::Window { hwnd, .. }) => Some(*hwnd),
            Some(OuterItemKind::ChildSlot {
                running_windows, ..
            }) => running_windows.first().map(|w| w.hwnd),
            None => None,
        };
        let Some(hwnd) = target_hwnd else {
            self.clear_preview(effects);
            return;
        };
        let Some(cap) = self.outer_arc.capsules.iter().find(|c| c.index == cap_idx) else {
            self.clear_preview(effects);
            return;
        };
        if self.last_preview_hwnd == Some(hwnd) {
            return;
        }
        self.last_preview_hwnd = Some(hwnd);
        let (ex, ey) = crate::engine::layout::capsule_aabb_extents(cap);
        let rect = self.logical_rect_to_screen(cap.cx - ex, cap.cy - ey, cap.cx + ex, cap.cy + ey);
        effects.push(StateEffect::ShowPreview {
            target_hwnd: hwnd,
            capsule_rect: rect,
        });
    }

    pub fn logical_rect_to_screen(&self, l: f32, t: f32, r: f32, b: f32) -> ScreenRect {
        let s = self.scale_factor;
        let (ox, oy) = self.window_origin_px;
        ScreenRect {
            left: ox + (l as f64 * s).round() as i32,
            top: oy + (t as f64 * s).round() as i32,
            right: ox + (r as f64 * s).round() as i32,
            bottom: oy + (b as f64 * s).round() as i32,
        }
    }

    fn hit_test_inner_tile(&self, mx: f32, my: f32) -> Option<usize> {
        let half = self.metrics.tile_size * 0.54;
        for item in &self.inner_layout_cache {
            if item.edge_alpha < 0.25 {
                continue;
            }
            if (mx - item.cx).abs() <= half && (my - item.cy).abs() <= half {
                return Some(item.slot_index);
            }
        }
        None
    }

    fn hit_test_inner_tile_center(
        &self,
        mx: f32,
        my: f32,
        exclude_id: &str,
        exclude_parent_id: Option<&str>,
    ) -> Option<usize> {
        // 判定是否拖到了某个主槽位的中心核心区（用于归组；排除自身及其原父分组）
        let core_r = self.metrics.tile_size * 0.42;
        for item in &self.inner_layout_cache {
            if item.edge_alpha < 0.3 {
                continue;
            }
            if self.slots.get(item.slot_index).is_some_and(|s| {
                s.id == exclude_id || exclude_parent_id.is_some_and(|pid| s.id == pid)
            }) {
                continue;
            }
            if (mx - item.cx).hypot(my - item.cy) <= core_r {
                return Some(item.slot_index);
            }
        }
        None
    }

    fn update_drag_move(&mut self, mx: f32, my: f32) {
        if self.slots_read_only {
            return;
        }
        let Some(drag) = &mut self.drag else {
            return;
        };
        drag.cur_x = mx;
        drag.cur_y = my;
        if !drag.active && (mx - drag.start_x).hypot(my - drag.start_y) >= DRAG_THRESHOLD_PX {
            drag.active = true;
        }
        if !drag.active {
            return;
        }
        self.pending_child_click = None;

        let dx = mx - self.metrics.center_x;
        let dy = my - self.metrics.center_y;
        let dist = dx.hypot(dy);
        drag.hover_remove_zone = dist > self.metrics.remove_ring_radius;
        drag.hover_group_parent_id = None;
        drag.hover_insert_idx = None;
        drag.hover_ungroup_ring = false;

        if drag.hover_remove_zone {
            self.slot_shift_targets.fill(0.0);
            return;
        }

        let source_id = drag.source_id.clone();
        let source_parent_id = drag.source_parent_id.clone();
        let is_child = drag.is_child;
        let source_idx = drag.source_index;

        // 拖动主槽位时收起外环胶囊避免干扰归组与让位视线；拖动子应用时保留外环以便重排
        if !is_child && self.expanded_parent_id.is_some() {
            self.expanded_parent_id = None;
            self.hovered_outer_idx = None;
            self.rebuild_outer_layout();
        }

        let group_target =
            self.hit_test_inner_tile_center(mx, my, &source_id, source_parent_id.as_deref());
        if let Some(target_idx) = group_target {
            if let Some(drag) = &mut self.drag {
                drag.hover_group_parent_id = self.slots.get(target_idx).map(|s| s.id.clone());
            }
            self.slot_shift_targets.fill(0.0);
            return;
        }

        if is_child {
            // 若拖回自身原父图标上，视为无操作避免误移出分组；拖回内环空白区则提示移出为顶层主槽位
            let on_own_parent = source_parent_id.as_deref().is_some_and(|pid| {
                self.slots.iter().position(|s| s.id == pid).is_some_and(|pos| {
                    self.inner_layout_cache
                        .iter()
                        .find(|l| l.slot_index == pos)
                        .is_some_and(|l| (mx - l.cx).hypot(my - l.cy) <= self.metrics.tile_size * 0.54)
                })
            });
            let on_inner_ring =
                !on_own_parent && (dist - self.metrics.inner_radius).abs() <= self.metrics.tile_size * 0.72;
            if on_inner_ring {
                let ins = angle_to_inner_insert_index(
                    dx,
                    dy,
                    self.slots.len() + 1,
                    self.metrics.per_page,
                    self.ring_off,
                );
                if let Some(drag) = &mut self.drag {
                    drag.hover_ungroup_ring = true;
                    drag.hover_insert_idx = Some(ins);
                }
            }
            self.slot_shift_targets.fill(0.0);
        } else {
            let insert = angle_to_inner_insert_index(
                dx,
                dy,
                self.slots.len(),
                self.metrics.per_page,
                self.ring_off,
            );
            if let Some(drag) = &mut self.drag {
                drag.hover_insert_idx = Some(insert);
            }
            self.slot_shift_targets = compute_drag_shifts(self.slots.len(), source_idx, insert);
        }
    }

    /// 判断给定轮盘逻辑坐标是否命中任意轮盘交互元素或实体环带（撤销胶囊、退场弧形返回键/主锚点、
    /// 多页页码指示器、外环胶囊/扇环、侧翼浮岛区域、内环槽位或主圆环玻璃环带），
    /// 与 `on_left_down` 的非关闭区域保持严格语义一致。
    pub fn is_point_on_interactive_target(&self, mx: f32, my: f32) -> bool {
        if self.is_in_undo_button(mx, my) {
            return true;
        }
        if !self.recommendations.is_empty()
            && self.outer_arc.drilldown.is_none()
            && (mx - self.metrics.center_x).hypot(my - self.metrics.center_y)
                <= self.metrics.hub_radius() + 2.0
        {
            return true;
        }
        if self.outer_arc.total_outer_pages > 1 {
            if let Some(ref orbital) = self.outer_arc.orbital {
                let (px, py) = orbital.page_indicator_pos;
                if (mx - px).abs() <= 24.0 && (my - py).abs() <= 12.0 {
                    return true;
                }
            }
        }
        if let Some(ref dd) = self.outer_arc.drilldown {
            let (bl, bt, br, bb) = dd.back_rect;
            if mx >= bl - 4.0 && mx <= br + 4.0 && my >= bt - 4.0 && my <= bb + 4.0 {
                return true;
            }
            if (mx - dd.anchor_cx).hypot(my - dd.anchor_cy) <= dd.anchor_r + 5.0 {
                return true;
            }
            return hit_test_outer_capsules(mx, my, &self.outer_arc, 4.0).is_some();
        }
        if self.expanded_parent_id.is_some()
            && !self.outer_arc.capsules.is_empty()
            && hit_test_outer_capsules(mx, my, &self.outer_arc, 4.0).is_some()
        {
            return true;
        }
        if let Some(p) = self.outer_arc.panel {
            if mx >= p.left - 4.0
                && mx <= p.right + 4.0
                && my >= p.top - 4.0
                && my <= p.bottom + 4.0
            {
                return true;
            }
        }
        if self.hit_test_inner_tile(mx, my).is_some() {
            return true;
        }
        let dist = (mx - self.metrics.center_x).hypot(my - self.metrics.center_y);
        let ring_in = self.metrics.ring_inner_radius();
        let ring_out = self.metrics.ring_outer_radius();
        dist >= ring_in && dist <= ring_out + 2.0
    }

    /// 处理全局低级鼠标钩子转发的左键按下事件：仅当轮盘可见、允许点击空白关闭、
    /// 未处于编辑/拖拽/右键菜单/外部拖放态，且未命中任何交互元素时优雅淡出关闭轮盘。
    pub fn on_outside_click(&mut self, mx: f32, my: f32) -> Vec<StateEffect> {
        if !self.visible
            || self.closing
            || !self.click_outside_to_close
            || self.edit.is_some()
            || self.drag.is_some()
            || self.context_menu_open
            || self.ole_drag_active
        {
            return Vec::new();
        }
        if let Some((at, ix, iy)) = self.last_internal_left_down {
            if at.elapsed() <= Duration::from_millis(120) && (mx - ix).hypot(my - iy) <= 6.0 {
                self.last_internal_left_down = None;
                return Vec::new();
            }
        }
        if self.is_point_on_interactive_target(mx, my) {
            return Vec::new();
        }
        self.begin_close()
    }

    pub fn on_left_down(&mut self, mx: f32, my: f32) -> Vec<StateEffect> {
        let mut effects = Vec::new();
        if !self.visible || self.closing {
            return effects;
        }
        self.last_internal_left_down = Some((Instant::now(), mx, my));
        self.pointer_x = mx;
        self.pointer_y = my;

        // 撤销按钮最优先
        if self.is_in_undo_button(mx, my) {
            self.pending_child_click = None;
            if let Some(undo) = self.undo.take() {
                if restore_slot_from_snapshot(&mut self.slots, undo.snapshot).is_ok() {
                    self.resize_slot_anim_buffers();
                    self.rebuild_inner_layout();
                    self.rebuild_outer_layout();
                    effects.push(StateEffect::SaveConfig);
                    effects.push(StateEffect::PrewarmIcons(self.all_icon_paths()));
                    self.push_toast(format!("已撤销移除「{}」", undo.label));
                }
            }
            return effects;
        }

        // 若处于原地改名态，点击外部自动提交保存并退出编辑
        if let Some(edit) = &self.edit {
            let hit_editing = self
                .outer_arc
                .capsules
                .iter()
                .find(|c| {
                    matches!(self.outer_items.get(c.index), Some(OuterItemKind::ChildSlot { child_id, .. }) if child_id == &edit.slot_id)
                })
                .is_some_and(|c| {
                    if self.outer_arc.orbital.is_some() {
                        let (ecx, ecy, ew, eh) = orbital_edit_overlay_rect(
                            c.cx,
                            c.cy,
                            self.metrics.logical_w,
                            self.metrics.logical_h,
                        );
                        (mx - ecx).abs() <= ew * 0.5 + 4.0 && (my - ecy).abs() <= eh * 0.5 + 4.0
                    } else {
                        crate::engine::layout::hit_test_capsule(mx, my, c, 4.0)
                    }
                });
            if !hit_editing {
                effects.extend(self.commit_inline_edit());
            }
            return effects;
        }

        // 点击同心外环多页页码指示器（渲染于顶层）优先切换下一页，不误触底层槽位或关闭轮盘
        if self.outer_arc.total_outer_pages > 1 {
            if let Some(ref orbital) = self.outer_arc.orbital {
                let (px, py) = orbital.page_indicator_pos;
                if (mx - px).abs() <= 24.0 && (my - py).abs() <= 12.0 {
                    self.outer_page = (self.outer_page + 1) % self.outer_arc.total_outer_pages;
                    self.rebuild_outer_layout();
                    self.clear_preview(&mut effects);
                    return effects;
                }
            }
        }

        // 退场钻入态下的左键点击：
        // 1. 点「← 返回」胶囊 -> 丝滑退回主圆环；
        // 2. 点主图标锚点气泡 -> 直接打开/切回该主应用（如 QQ / WorkBuddy）；
        // 3. 点外侧弧形子气泡 -> 激活窗口或启动/双击改名子应用；
        // 4. 点空白处 -> 收起轮盘。
        if let Some(dd) = self.outer_arc.drilldown.clone() {
            let (bl, bt, br, bb) = dd.back_rect;
            if mx >= bl - 4.0 && mx <= br + 4.0 && my >= bt - 4.0 && my <= bb + 4.0 {
                self.exit_drilldown(&mut effects);
                return effects;
            }
            if (mx - dd.anchor_cx).hypot(my - dd.anchor_cy) <= dd.anchor_r + 5.0 {
                if let Some(pid) = self.expanded_parent_id.clone() {
                    self.launch_or_activate_slot(&pid, false, &mut effects);
                }
                return effects;
            }
            if let Some(cap_idx) = hit_test_outer_capsules(mx, my, &self.outer_arc, 4.0) {
                if let Some(OuterItemKind::ChildSlot {
                    parent_id,
                    child_id,
                    label,
                    icon_path,
                    target_path,
                    ..
                }) = self.outer_items.get(cap_idx).cloned()
                {
                    let child_pos = self
                        .slots
                        .iter()
                        .find(|s| s.id == parent_id)
                        .and_then(|p| p.children.iter().position(|c| c.id == child_id))
                        .unwrap_or(0);
                    self.drag = Some(DragState {
                        is_child: true,
                        source_id: child_id,
                        source_label: label,
                        source_icon_path: icon_path.or(target_path),
                        source_parent_id: Some(parent_id),
                        source_index: child_pos,
                        start_x: mx,
                        start_y: my,
                        cur_x: mx,
                        cur_y: my,
                        active: false,
                        hover_group_parent_id: None,
                        hover_insert_idx: None,
                        hover_remove_zone: false,
                        hover_ungroup_ring: false,
                    });
                    return effects;
                }
                if let Some(OuterItemKind::Window { hwnd, .. }) = self.outer_items.get(cap_idx) {
                    let target = *hwnd;
                    self.clear_preview(&mut effects);
                    effects.push(StateEffect::ActivateWindow(target));
                    effects.extend(self.begin_close());
                    return effects;
                }
            }
            if self.click_outside_to_close {
                effects.extend(self.begin_close());
            }
            return effects;
        }

        // 侧翼浮岛模式下的外环胶囊按下
        if self.expanded_parent_id.is_some() && !self.outer_arc.capsules.is_empty() {
            if let Some(cap_idx) = hit_test_outer_capsules(mx, my, &self.outer_arc, 4.0) {
                if let Some(OuterItemKind::ChildSlot {
                    parent_id,
                    child_id,
                    label,
                    icon_path,
                    target_path,
                    ..
                }) = self.outer_items.get(cap_idx).cloned()
                {
                    let child_pos = self
                        .slots
                        .iter()
                        .find(|s| s.id == parent_id)
                        .and_then(|p| p.children.iter().position(|c| c.id == child_id))
                        .unwrap_or(0);
                    self.drag = Some(DragState {
                        is_child: true,
                        source_id: child_id,
                        source_label: label,
                        source_icon_path: icon_path.or(target_path),
                        source_parent_id: Some(parent_id),
                        source_index: child_pos,
                        start_x: mx,
                        start_y: my,
                        cur_x: mx,
                        cur_y: my,
                        active: false,
                        hover_group_parent_id: None,
                        hover_insert_idx: None,
                        hover_remove_zone: false,
                        hover_ungroup_ring: false,
                    });
                    return effects;
                }
                if let Some(OuterItemKind::Window { hwnd, .. }) = self.outer_items.get(cap_idx) {
                    let target = *hwnd;
                    self.clear_preview(&mut effects);
                    effects.push(StateEffect::ActivateWindow(target));
                    effects.extend(self.begin_close());
                    return effects;
                }
            }
        }

        // 主圆环态：检测内环主槽位按下
        if let Some(idx) = self.hit_test_inner_tile(mx, my) {
            if let Some(slot) = self.slots.get(idx) {
                self.drag = Some(DragState {
                    is_child: false,
                    source_id: slot.id.clone(),
                    source_label: slot.label.clone(),
                    source_icon_path: Self::slot_icon_target(slot),
                    source_parent_id: None,
                    source_index: idx,
                    start_x: mx,
                    start_y: my,
                    cur_x: mx,
                    cur_y: my,
                    active: false,
                    hover_group_parent_id: None,
                    hover_insert_idx: None,
                    hover_remove_zone: false,
                    hover_ungroup_ring: false,
                });
            }
            return effects;
        }

        // 点击中心圆盘（Hub）：当存在「此刻建议」推荐项时，切换展开/收起推荐菜单
        let dist = (mx - self.metrics.center_x).hypot(my - self.metrics.center_y);
        if dist <= self.metrics.hub_radius() + 2.0 && !self.recommendations.is_empty() {
            if self.expanded_parent_id.as_deref() == Some(HUB_RECOMMEND_PARENT_ID) {
                self.expanded_parent_id = None;
                self.outer_open_progress = 0.0;
                self.hovered_outer_idx = None;
                self.rebuild_outer_layout();
            } else {
                self.expanded_parent_id = Some(HUB_RECOMMEND_PARENT_ID.to_string());
                self.outer_page = 0;
                self.outer_open_progress = 0.0;
                self.hovered_inner_idx = None;
                self.hovered_outer_idx = None;
                self.pending_collapse = None;
                self.in_corridor_lock = true;
                self.rebuild_outer_layout();
                let rec_paths: Vec<String> = self
                    .recommendations
                    .iter()
                    .filter_map(Self::slot_icon_target)
                    .collect();
                if !rec_paths.is_empty() {
                    effects.push(StateEffect::PrewarmIcons(rec_paths));
                }
            }
            return effects;
        }

        // 点击镂空环带的透明内孔（无推荐时含圆心）或外部空白背景均优雅收起轮盘；
        // 点击悬浮侧翼玻璃卡内空白标题区不误关闭。
        let ring_in = self.metrics.ring_inner_radius();
        let ring_out = self.metrics.ring_outer_radius();
        let in_panel = self.outer_arc.panel.is_some_and(|p| {
            mx >= p.left - 4.0 && mx <= p.right + 4.0 && my >= p.top - 4.0 && my <= p.bottom + 4.0
        });
        if self.click_outside_to_close && (dist < ring_in || (dist > ring_out + 2.0 && !in_panel)) {
            effects.extend(self.begin_close());
        }
        effects
    }

    fn launch_or_activate_slot(&mut self, slot_id: &str, _is_child: bool, effects: &mut Vec<StateEffect>) {
        let found = find_slot(&self.slots, slot_id)
            .cloned()
            .or_else(|| self.recommendations.iter().find(|r| r.id == slot_id).cloned());
        if let Some(slot) = found {
            // 只要该槽位已有运行中的可见窗口（无论 1 个还是多个，如 QQ 主窗 + QQ 设置），
            // 左键单击主图标/子图标一律切回已有窗口，避免误开第二个进程/第二个账号；
            // 若确需多开新实例，可通过右键菜单「启动 / 打开」显式触发。
            if let Some(wins) = self.window_map.get(&slot.id) {
                if !wins.is_empty() {
                    // 按 Z-order 优先唤醒最靠前且非当前前台的未最小化窗口，其次非前台窗口，最后首窗口
                    let chosen = wins
                        .iter()
                        .find(|w| !w.is_foreground && !w.is_minimized)
                        .or_else(|| wins.iter().find(|w| !w.is_foreground))
                        .or_else(|| wins.first());
                    if let Some(win) = chosen {
                        let hwnd = win.hwnd;
                        self.clear_preview(effects);
                        effects.push(StateEffect::ActivateWindow(hwnd));
                        effects.extend(self.begin_close());
                        return;
                    }
                }
            }
            self.clear_preview(effects);
            effects.push(StateEffect::LaunchAction(slot.action));
            effects.extend(self.begin_close());
        }
    }

    pub fn on_left_up(&mut self, mx: f32, my: f32) -> Vec<StateEffect> {
        let mut effects = Vec::new();
        let Some(drag) = self.drag.take() else {
            return effects;
        };
        self.slot_shift_targets.fill(0.0);
        if !self.visible || self.closing {
            return effects;
        }

        if drag.active {
            // 1. 拖出移除环 -> 删除并弹出 5 秒撤销胶囊
            if drag.hover_remove_zone {
                if let Some(snap) = remove_slot_with_snapshot(&mut self.slots, &drag.source_id) {
                    let label = snap.slot.label.clone();
                    self.undo = Some(UndoBanner {
                        snapshot: snap,
                        label: label.clone(),
                        remaining_secs: UNDO_TIMEOUT_SECS,
                        hovered: false,
                    });
                    self.hovered_inner_idx = None;
                    self.hovered_outer_idx = None;
                    self.resize_slot_anim_buffers();
                    self.clamp_ring_target();
                    self.rebuild_inner_layout();
                    self.rebuild_outer_layout();
                    effects.push(StateEffect::SaveConfig);
                    self.push_toast(format!("已移除「{label}」"));
                }
                return effects;
            }

            // 2. 拖到某主槽位中心 -> 归组
            if let Some(target_pid) = drag.hover_group_parent_id {
                if matches!(
                    group_slot_into_parent(&mut self.slots, &drag.source_id, &target_pid),
                    Ok(n) if n > 0
                ) {
                    self.expanded_parent_id = Some(target_pid.clone());
                    self.hovered_inner_idx = None;
                    self.hovered_outer_idx = None;
                    self.resize_slot_anim_buffers();
                    self.clamp_ring_target();
                    self.rebuild_inner_layout();
                    self.rebuild_outer_layout();
                    effects.push(StateEffect::SaveConfig);
                    self.push_toast(format!("已归组「{}」", drag.source_label));
                }
                return effects;
            }

            // 3. 子应用拖回内环 -> 移出分组为顶层主槽位
            if drag.is_child && drag.hover_ungroup_ring {
                if let Some(pid) = drag.source_parent_id {
                    if ungroup_child_slot(&mut self.slots, &pid, &drag.source_id, drag.hover_insert_idx)
                        .is_ok()
                    {
                        self.hovered_inner_idx = None;
                        self.hovered_outer_idx = None;
                        self.resize_slot_anim_buffers();
                        self.clamp_ring_target();
                        self.rebuild_inner_layout();
                        self.rebuild_outer_layout();
                        effects.push(StateEffect::SaveConfig);
                        self.push_toast(format!("已移出「{}」", drag.source_label));
                    }
                }
                return effects;
            }

            // 4. 内环主槽位重排
            if !drag.is_child {
                if let Some(insert_idx) = drag.hover_insert_idx {
                    if insert_idx != drag.source_index && insert_idx < self.slots.len() {
                        let mut ids: Vec<String> = self.slots.iter().map(|s| s.id.clone()).collect();
                        let moved = ids.remove(drag.source_index);
                        ids.insert(insert_idx, moved);
                        reorder_slots_by_ids(&mut self.slots, &ids);
                        self.rebuild_inner_layout();
                        self.rebuild_outer_layout();
                        effects.push(StateEffect::SaveConfig);
                        // 计算无让位偏移时的最终落位锚点，供 0.22s 飞回动画精准对齐
                        let zero_shifts = vec![0.0f32; self.slots.len()];
                        let resting_layout = compute_inner_layout(
                            &self.metrics,
                            self.slots.len(),
                            self.ring_to,
                            &zero_shifts,
                        );
                        if let Some(dst) = resting_layout.iter().find(|l| l.slot_index == insert_idx)
                        {
                            self.return_anim = Some((
                                drag.source_id,
                                mx,
                                my,
                                dst.cx,
                                dst.cy,
                                0.0,
                            ));
                        }
                        return effects;
                    }
                }
            }

            // 5. 子应用在当前外环弧段内重排
            if drag.is_child {
                if let Some(pid) = drag.source_parent_id {
                    if let Some(cap_idx) = hit_test_outer_capsules(mx, my, &self.outer_arc, 14.0) {
                        if let Some(OuterItemKind::ChildSlot {
                            child_id: target_cid,
                            parent_id: target_pid,
                            ..
                        }) = self.outer_items.get(cap_idx)
                        {
                            if target_pid == &pid && target_cid != &drag.source_id {
                                if let Some(parent) = self.slots.iter().find(|s| s.id == pid) {
                                    let mut ids: Vec<String> =
                                        parent.children.iter().map(|c| c.id.clone()).collect();
                                    if let (Some(from), Some(to)) = (
                                        ids.iter().position(|id| id == &drag.source_id),
                                        ids.iter().position(|id| id == target_cid),
                                    ) {
                                        let moved = ids.remove(from);
                                        ids.insert(to, moved);
                                        if reorder_child_slots_by_ids(&mut self.slots, &pid, &ids) {
                                            self.rebuild_outer_layout();
                                            effects.push(StateEffect::SaveConfig);
                                            return effects;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            return effects;
        }

        // 未达拖动阈值：视为点击（或双击外环子应用原地改名）
        let click_key = drag.source_id.clone();
        let now = Instant::now();
        let pending_same_child = drag.is_child
            && self
                .pending_child_click
                .as_ref()
                .is_some_and(|(id, _)| id == &click_key);
        let is_double = pending_same_child
            || self.last_click.as_ref().is_some_and(|lc| {
                lc.key == click_key
                    && now.duration_since(lc.at) <= Duration::from_millis(DOUBLE_CLICK_MS)
            });

        if drag.is_child && is_double && !self.slots_read_only {
            self.last_click = None;
            self.pending_child_click = None;
            effects.extend(self.begin_inline_edit(&drag.source_id));
            return effects;
        }

        self.last_click = Some(LastClick {
            key: click_key.clone(),
            at: now,
        });

        // 外环子应用：只读模式或「此刻建议」推荐项 0ms 瞬发启动；独立模式留出 280ms 双击改名窗口
        if drag.is_child {
            if self.slots_read_only || drag.source_id.starts_with("hub-rec:") {
                self.pending_child_click = None;
                self.launch_or_activate_slot(&drag.source_id, false, &mut effects);
            } else {
                self.pending_child_click = Some((click_key, DOUBLE_CLICK_SECS));
            }
            return effects;
        }

        // 内环主槽位单击：
        // - 退场弧形模式（DrilldownArc）：有运行窗口或分组子项时钻入二级弧形气泡菜单；
        // - 侧翼浮岛模式（SatelliteIsland）：一律直接启动/切回该主应用！
        self.pending_child_click = None;
        if self.submenu_style == SubmenuStyle::DrilldownArc
            && self.slot_has_outer_menu(drag.source_index)
        {
            self.expanded_parent_id = Some(drag.source_id);
            self.outer_page = 0;
            self.hovered_inner_idx = None;
            self.hovered_outer_idx = None;
            self.outer_open_progress = 0.0;
            self.rebuild_outer_layout();
            self.clear_preview(&mut effects);
            return effects;
        }
        self.launch_or_activate_slot(&drag.source_id, false, &mut effects);
        effects
    }

    pub fn on_right_down(&mut self, mx: f32, my: f32, screen_pos: (i32, i32)) -> Vec<StateEffect> {
        let mut effects = Vec::new();
        if !self.visible || self.closing {
            return effects;
        }
        self.pending_child_click = None;
        if self.edit.is_some() {
            effects.extend(self.cancel_inline_edit());
            return effects;
        }
        if self.outer_arc.drilldown.is_some() {
            if let Some(cap_idx) = hit_test_outer_capsules(mx, my, &self.outer_arc, 4.0) {
                if let Some(OuterItemKind::ChildSlot {
                    parent_id,
                    child_id,
                    ..
                }) = self.outer_items.get(cap_idx).cloned()
                {
                    self.clear_preview(&mut effects);
                    self.context_menu_open = true;
                    effects.push(StateEffect::OpenContextMenu {
                        slot_id: child_id,
                        parent_id: Some(parent_id),
                        screen_pos,
                    });
                    return effects;
                }
            }
            // 二级退场弧形菜单下，右键点空白或锚点一键退回主圆环
            self.exit_drilldown(&mut effects);
            return effects;
        }
        if self.expanded_parent_id.is_some() && !self.outer_arc.capsules.is_empty() {
            if let Some(cap_idx) = hit_test_outer_capsules(mx, my, &self.outer_arc, 4.0) {
                if let Some(OuterItemKind::ChildSlot {
                    parent_id,
                    child_id,
                    ..
                }) = self.outer_items.get(cap_idx).cloned()
                {
                    self.clear_preview(&mut effects);
                    self.context_menu_open = true;
                    effects.push(StateEffect::OpenContextMenu {
                        slot_id: child_id,
                        parent_id: Some(parent_id),
                        screen_pos,
                    });
                    return effects;
                }
            }
        }
        if let Some(idx) = self.hit_test_inner_tile(mx, my) {
            if let Some(slot_id) = self.slots.get(idx).map(|s| s.id.clone()) {
                self.clear_preview(&mut effects);
                self.context_menu_open = true;
                effects.push(StateEffect::OpenContextMenu {
                    slot_id,
                    parent_id: None,
                    screen_pos,
                });
            }
            return effects;
        }
        // 右键点击中心圆盘直达 OneRing 设置窗
        if (mx - self.metrics.center_x).hypot(my - self.metrics.center_y)
            <= self.metrics.hub_radius() + 2.0
        {
            self.clear_preview(&mut effects);
            effects.push(StateEffect::OpenSettings);
            return effects;
        }
        effects
    }

    pub fn begin_inline_edit(&mut self, child_id: &str) -> Vec<StateEffect> {
        let mut effects = Vec::new();
        if self.slots_read_only {
            return effects;
        }
        let Some(slot) = find_slot(&self.slots, child_id) else {
            return effects;
        };
        let anchor = self
            .outer_arc
            .capsules
            .iter()
            .find(|c| {
                matches!(self.outer_items.get(c.index), Some(OuterItemKind::ChildSlot { child_id: id, .. }) if id == child_id)
            })
            .map(|c| (c.cx, c.cy + c.h * 0.65))
            .unwrap_or((self.metrics.center_x, self.metrics.center_y));

        let text = slot.label.clone();
        self.clear_preview(&mut effects);
        self.edit = Some(InlineEditState {
            slot_id: child_id.to_string(),
            cursor_chars: text.chars().count(),
            original_text: text.clone(),
            text,
            select_all: true,
            ime_comp: String::new(),
            blink_phase: 0.0,
        });
        effects.push(StateEffect::BeginImeEdit {
            anchor_logical: anchor,
        });
        effects
    }

    pub fn edit_insert_text(&mut self, incoming: &str) {
        let Some(edit) = &mut self.edit else {
            return;
        };
        if incoming.is_empty() {
            return;
        }
        if edit.select_all {
            edit.text.clear();
            edit.cursor_chars = 0;
            edit.select_all = false;
        }
        let byte_idx = char_to_byte_idx(&edit.text, edit.cursor_chars);
        edit.text.insert_str(byte_idx, incoming);
        edit.cursor_chars += incoming.chars().count();
        edit.blink_phase = 0.0;
    }

    pub fn edit_backspace(&mut self) {
        let Some(edit) = &mut self.edit else {
            return;
        };
        if edit.select_all {
            edit.text.clear();
            edit.cursor_chars = 0;
            edit.select_all = false;
            return;
        }
        if edit.cursor_chars == 0 {
            return;
        }
        let start = char_to_byte_idx(&edit.text, edit.cursor_chars - 1);
        let end = char_to_byte_idx(&edit.text, edit.cursor_chars);
        edit.text.replace_range(start..end, "");
        edit.cursor_chars -= 1;
        edit.blink_phase = 0.0;
    }

    pub fn edit_delete(&mut self) {
        let Some(edit) = &mut self.edit else {
            return;
        };
        if edit.select_all {
            edit.text.clear();
            edit.cursor_chars = 0;
            edit.select_all = false;
            return;
        }
        let total = edit.text.chars().count();
        if edit.cursor_chars >= total {
            return;
        }
        let start = char_to_byte_idx(&edit.text, edit.cursor_chars);
        let end = char_to_byte_idx(&edit.text, edit.cursor_chars + 1);
        edit.text.replace_range(start..end, "");
        edit.blink_phase = 0.0;
    }

    pub fn edit_move_cursor(&mut self, delta: isize) {
        let Some(edit) = &mut self.edit else {
            return;
        };
        let total = edit.text.chars().count() as isize;
        edit.cursor_chars = (edit.cursor_chars as isize + delta).clamp(0, total) as usize;
        edit.select_all = false;
        edit.blink_phase = 0.0;
    }

    pub fn edit_set_cursor_edge(&mut self, to_end: bool) {
        let Some(edit) = &mut self.edit else {
            return;
        };
        edit.cursor_chars = if to_end {
            edit.text.chars().count()
        } else {
            0
        };
        edit.select_all = false;
        edit.blink_phase = 0.0;
    }

    pub fn edit_select_all(&mut self) {
        if let Some(edit) = &mut self.edit {
            edit.select_all = true;
            edit.cursor_chars = edit.text.chars().count();
        }
    }

    pub fn edit_set_ime_comp(&mut self, comp: String) -> Option<StateEffect> {
        let edit = self.edit.as_mut()?;
        if !comp.is_empty() && edit.select_all {
            edit.text.clear();
            edit.cursor_chars = 0;
            edit.select_all = false;
        }
        edit.ime_comp = comp;
        let slot_id = edit.slot_id.clone();
        let anchor = self
            .outer_arc
            .capsules
            .iter()
            .find(|c| {
                matches!(self.outer_items.get(c.index), Some(OuterItemKind::ChildSlot { child_id: id, .. }) if id == &slot_id)
            })
            .map(|c| (c.cx, c.cy + c.h * 0.65))
            .unwrap_or((self.metrics.center_x, self.metrics.center_y));
        Some(StateEffect::UpdateImeAnchor {
            anchor_logical: anchor,
        })
    }

    pub fn commit_inline_edit(&mut self) -> Vec<StateEffect> {
        let mut effects = Vec::new();
        let Some(edit) = self.edit.take() else {
            return effects;
        };
        effects.push(StateEffect::EndImeEdit);
        let trimmed = edit.text.trim();
        // 空提交保留原名不误删
        if !trimmed.is_empty() && trimmed != edit.original_text {
            if rename_slot_recursive(&mut self.slots, &edit.slot_id, trimmed) {
                self.rebuild_outer_layout();
                effects.push(StateEffect::SaveConfig);
                self.push_toast(format!("已重命名为「{trimmed}」"));
            }
        }
        effects
    }

    pub fn cancel_inline_edit(&mut self) -> Vec<StateEffect> {
        let mut effects = Vec::new();
        if self.edit.take().is_some() {
            effects.push(StateEffect::EndImeEdit);
        }
        effects
    }

    pub fn remove_slot_with_undo(&mut self, slot_id: &str) -> Vec<StateEffect> {
        let mut effects = Vec::new();
        if self.slots_read_only {
            return effects;
        }
        if let Some(snap) = remove_slot_with_snapshot(&mut self.slots, slot_id) {
            let label = snap.slot.label.clone();
            self.undo = Some(UndoBanner {
                snapshot: snap,
                label: label.clone(),
                remaining_secs: UNDO_TIMEOUT_SECS,
                hovered: false,
            });
            self.hovered_inner_idx = None;
            self.hovered_outer_idx = None;
            self.resize_slot_anim_buffers();
            self.clamp_ring_target();
            self.rebuild_inner_layout();
            self.rebuild_outer_layout();
            effects.push(StateEffect::SaveConfig);
            self.push_toast(format!("已移除「{label}」"));
        }
        effects
    }

    pub fn ungroup_slot_action(&mut self, parent_id: &str, child_id: &str) -> Vec<StateEffect> {
        let mut effects = Vec::new();
        if self.slots_read_only {
            return effects;
        }
        if ungroup_child_slot(&mut self.slots, parent_id, child_id, None).is_ok() {
            self.resize_slot_anim_buffers();
            self.clamp_ring_target();
            self.rebuild_inner_layout();
            self.rebuild_outer_layout();
            effects.push(StateEffect::SaveConfig);
            self.push_toast("已移出至内环".to_string());
        }
        effects
    }

    pub fn on_ole_drag_over(&mut self, mx: f32, my: f32) {
        if !self.visible || self.closing || self.slots_read_only {
            return;
        }
        self.ole_drag_active = true;
        self.ole_hover_parent_id = None;
        self.ole_hover_ring = false;
        if let Some(idx) = self.hit_test_inner_tile(mx, my) {
            self.ole_hover_parent_id = self.slots.get(idx).map(|s| s.id.clone());
        } else {
            let dist = (mx - self.metrics.center_x).hypot(my - self.metrics.center_y);
            if dist <= self.metrics.inner_radius + self.metrics.outer_gap + 40.0 {
                self.ole_hover_ring = true;
            }
        }
    }

    pub fn on_ole_drag_leave(&mut self) {
        self.ole_drag_active = false;
        self.ole_hover_parent_id = None;
        self.ole_hover_ring = false;
    }

    pub fn on_ole_drop(&mut self, mx: f32, my: f32, paths: &[String]) -> Vec<StateEffect> {
        let mut effects = Vec::new();
        self.on_ole_drag_leave();
        if !self.visible || self.closing || self.slots_read_only || paths.is_empty() {
            return effects;
        }
        let target_parent = self
            .hit_test_inner_tile(mx, my)
            .and_then(|idx| self.slots.get(idx))
            .map(|s| s.id.clone());
        let refs: Vec<&str> = paths.iter().map(|s| s.as_str()).collect();
        if let Ok(added) = add_slots_from_paths_into(&mut self.slots, &refs, target_parent.as_deref()) {
            if let Some(pid) = target_parent {
                self.expanded_parent_id = Some(pid);
                self.push_toast(format!("已归组 {added} 个项目"));
            } else {
                self.push_toast(format!("已新增 {added} 个槽位"));
            }
            self.resize_slot_anim_buffers();
            self.clamp_ring_target();
            self.rebuild_inner_layout();
            self.rebuild_outer_layout();
            effects.push(StateEffect::SaveConfig);
            effects.push(StateEffect::PrewarmIcons(self.all_icon_paths()));
        }
        effects
    }

    pub fn push_toast(&mut self, msg: String) {
        self.toast = Some(ToastState {
            message: msg,
            remaining_secs: TOAST_TIMEOUT_SECS,
        });
    }
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::build_slot_from_path;

    fn make_state_with_sample_slots() -> WheelState {
        let mut cfg = AppConfig::default();
        let mut p1 = build_slot_from_path(r"C:\Apps\Alpha.exe");
        let c1 = build_slot_from_path(r"C:\Apps\SubOne.lnk");
        let c2 = build_slot_from_path(r"C:\Apps\SubTwo.lnk");
        p1.children.push(c1);
        p1.children.push(c2);
        let p2 = build_slot_from_path(r"C:\Apps\Beta.exe");
        let p3 = build_slot_from_path(r"C:\Apps\Gamma.exe");
        cfg.slots = vec![p1, p2, p3];
        let mut st = WheelState::new(&cfg);
        st.open_at(
            WheelMetrics::new(420.0, 420.0, 840.0, 840.0, 132, 72, 12),
            (100, 100),
            1.0,
            true,
            HashMap::new(),
        );
        st.open_progress = 1.0;
        st
    }

    #[test]
    fn drag_inner_to_group_and_undo_restores_atomically() {
        let mut st = make_state_with_sample_slots();
        let p1_pos = st.inner_layout_cache[0];
        let p2_pos = st.inner_layout_cache[1];
        let p2_id = st.slots[1].id.clone();

        let _ = st.on_left_down(p2_pos.cx, p2_pos.cy);
        let _ = st.on_pointer_move(p1_pos.cx, p1_pos.cy);
        assert!(st.drag.as_ref().is_some_and(|d| d.active));
        assert_eq!(
            st.drag.as_ref().and_then(|d| d.hover_group_parent_id.as_deref()),
            Some(st.slots[0].id.as_str())
        );
        let effects = st.on_left_up(p1_pos.cx, p1_pos.cy);
        assert!(effects.iter().any(|e| matches!(e, StateEffect::SaveConfig)));
        assert_eq!(st.slots.len(), 2);
        assert!(st.slots[0].children.iter().any(|c| c.id == p2_id));

        // 拖出移除环移除第 2 项并通过撤销胶囊原位恢复
        let removed_target = st.inner_layout_cache[1];
        let removed_id = st.slots[1].id.clone();
        let _ = st.on_left_down(removed_target.cx, removed_target.cy);
        let _ = st.on_pointer_move(st.metrics.center_x + st.metrics.remove_ring_radius + 30.0, st.metrics.center_y);
        assert!(st.drag.as_ref().is_some_and(|d| d.hover_remove_zone));
        let _ = st.on_left_up(st.metrics.center_x + st.metrics.remove_ring_radius + 30.0, st.metrics.center_y);
        assert_eq!(st.slots.len(), 1);
        assert!(st.undo.is_some());

        let (l, t, r, b) = st.undo_button_rect().unwrap();
        let undo_effects = st.on_left_down((l + r) * 0.5, (t + b) * 0.5);
        assert!(undo_effects.iter().any(|e| matches!(e, StateEffect::SaveConfig)));
        assert_eq!(st.slots.len(), 2);
        assert_eq!(st.slots[1].id, removed_id);
        assert!(st.undo.is_none());
    }

    #[test]
    fn inline_rename_supports_ime_commit_cancel_and_empty_guard() {
        let mut st = make_state_with_sample_slots();
        let parent_id = st.slots[0].id.clone();
        let child_id = st.slots[0].children[0].id.clone();
        let orig = st.slots[0].children[0].label.clone();

        st.expanded_parent_id = Some(parent_id.clone());
        st.rebuild_outer_layout();

        let eff = st.begin_inline_edit(&child_id);
        assert!(eff.iter().any(|e| matches!(e, StateEffect::BeginImeEdit { .. })));
        st.edit_insert_text("新名字");
        let _ = st.edit_set_ime_comp("拼".to_string());
        st.edit_insert_text("App");
        let commit_eff = st.commit_inline_edit();
        assert!(commit_eff.iter().any(|e| matches!(e, StateEffect::SaveConfig)));
        assert_eq!(find_slot(&st.slots, &child_id).unwrap().label, "新名字App");

        // 空提交不覆盖原名
        let _ = st.begin_inline_edit(&child_id);
        st.edit_select_all();
        st.edit_backspace();
        let commit_empty = st.commit_inline_edit();
        assert!(!commit_empty.iter().any(|e| matches!(e, StateEffect::SaveConfig)));
        assert_eq!(find_slot(&st.slots, &child_id).unwrap().label, "新名字App");

        // Esc 取消保留原值
        let _ = st.begin_inline_edit(&child_id);
        st.edit_insert_text("不要保存");
        let cancel_eff = st.cancel_inline_edit();
        assert!(cancel_eff.iter().any(|e| matches!(e, StateEffect::EndImeEdit)));
        assert_eq!(find_slot(&st.slots, &child_id).unwrap().label, "新名字App");
        assert_ne!(orig, "新名字App");
    }

    #[test]
    fn wheel_scroll_and_settle_stops_timer_cleanly() {
        let mut cfg = AppConfig::default();
        cfg.appearance.slots_per_page = 6;
        cfg.slots = (0..10)
            .map(|i| build_slot_from_path(&format!(r"C:\Apps\App{i}.exe")))
            .collect();
        let mut st = WheelState::new(&cfg);
        st.open_at(
            WheelMetrics::new(420.0, 420.0, 840.0, 840.0, 132, 72, 6),
            (0, 0),
            1.0,
            true,
            HashMap::new(),
        );
        let (scrolled, eff) = st.on_wheel(-120);
        assert!(scrolled);
        assert!(eff.is_empty());
        assert!((st.ring_to - 1.0).abs() < 1e-4);

        // 连续步进动画直至收敛，静止时应返回 dirty=false
        let mut settled = false;
        for _ in 0..180 {
            let (dirty, _) = st.tick(1.0 / 60.0);
            if !dirty {
                settled = true;
                break;
            }
        }
        assert!(settled, "animation should converge and stop WM_TIMER");
        assert!((st.ring_off - 1.0).abs() < 0.01);
    }

    #[test]
    fn ole_drop_adds_to_parent_group_or_inner_ring() {
        let mut st = make_state_with_sample_slots();
        let p0 = st.inner_layout_cache[0];
        let before_children = st.slots[0].children.len();
        let eff = st.on_ole_drop(p0.cx, p0.cy, &[r"C:\Tools\NewTool.exe".to_string()]);
        assert!(eff.iter().any(|e| matches!(e, StateEffect::SaveConfig)));
        assert_eq!(st.slots[0].children.len(), before_children + 1);

        let before_main = st.slots.len();
        let eff2 = st.on_ole_drop(st.metrics.center_x, st.metrics.center_y, &[r"C:\Tools\MainTool.exe".to_string()]);
        assert!(eff2.iter().any(|e| matches!(e, StateEffect::SaveConfig)));
        assert_eq!(st.slots.len(), before_main + 1);
    }

    #[test]
    fn dragging_parent_collapses_outer_arc_while_child_drag_keeps_it() {
        let mut st = make_state_with_sample_slots();
        let parent_id = st.slots[0].id.clone();
        st.expanded_parent_id = Some(parent_id);
        st.outer_open_progress = 1.0;
        st.rebuild_outer_layout();
        assert!(!st.outer_arc.capsules.is_empty());

        // 拖动子应用时应保留外环展开
        let cap = st.outer_arc.capsules[0].clone();
        let _ = st.on_left_down(cap.cx, cap.cy);
        let _ = st.on_pointer_move(cap.cx + 12.0, cap.cy);
        assert!(st.expanded_parent_id.is_some());
        let _ = st.on_left_up(cap.cx + 12.0, cap.cy);

        // 拖动主槽位超过阈值时应自动收起外环以免遮挡归组与让位
        let p0 = st.inner_layout_cache[0];
        let _ = st.on_left_down(p0.cx, p0.cy);
        let _ = st.on_pointer_move(p0.cx + 25.0, p0.cy + 10.0);
        assert!(st.drag.as_ref().is_some_and(|d| d.active && !d.is_child));
        assert!(st.expanded_parent_id.is_none());
    }

    #[test]
    fn double_click_child_enters_inline_rename_without_launching() {
        let mut st = make_state_with_sample_slots();
        let parent_id = st.slots[0].id.clone();
        st.expanded_parent_id = Some(parent_id);
        st.outer_open_progress = 1.0;
        st.rebuild_outer_layout();
        let cap = st.outer_arc.capsules[0].clone();

        // 第一次点击不应立即启动或关闭轮盘
        let _ = st.on_left_down(cap.cx, cap.cy);
        let first_up = st.on_left_up(cap.cx, cap.cy);
        assert!(!first_up.iter().any(|e| matches!(e, StateEffect::LaunchAction(_))));
        assert!(!st.closing);

        // 在双击窗口内再次点击同一子胶囊 -> 直接进入原地改名
        let _ = st.on_left_down(cap.cx, cap.cy);
        let second_up = st.on_left_up(cap.cx, cap.cy);
        assert!(second_up.iter().any(|e| matches!(e, StateEffect::BeginImeEdit { .. })));
        assert!(st.edit.is_some());
        assert!(!st.closing);
    }

    #[test]
    fn single_click_child_launches_after_delay() {
        let mut st = make_state_with_sample_slots();
        let parent_id = st.slots[0].id.clone();
        st.expanded_parent_id = Some(parent_id);
        st.outer_open_progress = 1.0;
        st.rebuild_outer_layout();
        let cap = st.outer_arc.capsules[0].clone();

        let _ = st.on_left_down(cap.cx, cap.cy);
        let _ = st.on_left_up(cap.cx, cap.cy);
        let mut launched = false;
        for _ in 0..30 {
            let (_, eff) = st.tick(0.02);
            if eff.iter().any(|e| matches!(e, StateEffect::LaunchAction(_))) {
                launched = true;
                break;
            }
        }
        assert!(launched, "single child click should launch after double-click window");
        assert!(st.closing);
    }

    #[test]
    fn dragging_child_onto_own_parent_does_not_save_or_toast() {
        let mut st = make_state_with_sample_slots();
        let parent_id = st.slots[0].id.clone();
        let parent_pos = st.inner_layout_cache[0];
        st.expanded_parent_id = Some(parent_id);
        st.outer_open_progress = 1.0;
        st.rebuild_outer_layout();
        let cap = st.outer_arc.capsules[0].clone();

        let _ = st.on_left_down(cap.cx, cap.cy);
        let _ = st.on_pointer_move(parent_pos.cx, parent_pos.cy);
        assert!(
            st.drag.as_ref().and_then(|d| d.hover_group_parent_id.as_ref()).is_none(),
            "child should never target its own parent for grouping"
        );
        let eff = st.on_left_up(parent_pos.cx, parent_pos.cy);
        assert!(!eff.iter().any(|e| matches!(e, StateEffect::SaveConfig)));
        assert!(st.toast.is_none());
    }

    #[test]
    fn pointer_leave_collapses_outer_arc_and_hides_preview() {
        let mut st = make_state_with_sample_slots();
        st.expanded_parent_id = Some(st.slots[0].id.clone());
        st.hovered_inner_idx = Some(0);
        st.last_preview_hwnd = Some(999);
        st.rebuild_outer_layout();

        let eff = st.on_pointer_leave();
        assert!(eff.iter().any(|e| matches!(e, StateEffect::HidePreview)));
        assert!(st.hovered_inner_idx.is_none());
        // 离开瞬间应处于宽限保活期（防止透明缝隙偶发 WM_MOUSELEAVE 秒杀二级菜单）
        assert!(st.expanded_parent_id.is_some());
        // 超过宽限期后干净收起并停止动画
        for _ in 0..20 {
            let _ = st.tick(0.02);
        }
        assert!(st.expanded_parent_id.is_none());
    }

    #[test]
    fn return_anim_targets_unshifted_resting_position() {
        let mut st = make_state_with_sample_slots();
        let p0 = st.inner_layout_cache[0];
        let p2 = st.inner_layout_cache[2];
        // 拖至槽位 2 附近的圆弧间隙（避开槽位 2 中心归组核心区），并推进数帧让 slot_shifts 实际偏离 0
        let drop_angle = p2.angle_rad - 0.35;
        let drop_x = st.metrics.center_x + drop_angle.cos() * st.metrics.inner_radius;
        let drop_y = st.metrics.center_y + drop_angle.sin() * st.metrics.inner_radius;

        let _ = st.on_left_down(p0.cx, p0.cy);
        let _ = st.on_pointer_move(drop_x, drop_y);
        assert!(st.drag.as_ref().and_then(|d| d.hover_group_parent_id.as_ref()).is_none());
        let insert_idx = st
            .drag
            .as_ref()
            .and_then(|d| d.hover_insert_idx)
            .expect("expected reorder insert index");
        assert_ne!(insert_idx, 0);
        let _ = st.tick(0.04);
        assert!(st.slot_shifts.iter().any(|&s| s.abs() > 0.05));

        let eff = st.on_left_up(drop_x, drop_y);
        assert!(eff.iter().any(|e| matches!(e, StateEffect::SaveConfig)));
        let (_, _, _, tx, ty, _) = st.return_anim.expect("expected return_anim");
        let zero = vec![0.0f32; st.slots.len()];
        let resting = compute_inner_layout(&st.metrics, st.slots.len(), st.ring_to, &zero);
        assert!((tx - resting[insert_idx].cx).abs() < 0.01);
        assert!((ty - resting[insert_idx].cy).abs() < 0.01);
    }

    #[test]
    fn clicking_outer_background_closes_wheel() {
        let mut st = make_state_with_sample_slots();
        let _ = st.on_left_down(st.metrics.center_x + 260.0, st.metrics.center_y + 260.0);
        assert!(st.closing);
    }

    #[test]
    fn panel_anchors_in_place_per_slot_without_flying_and_morphs_only_on_same_slot_resize() {
        let mut cfg = make_eight_slot_user_like_config();
        // 给 3:00 FlClash 塞 9 个子项以触发多页翻页（验证同槽位原地高度变化平滑 Morph），
        // 给 1:30 Edge 保留 1 个子项（验证不同主槽位切换一律钉死新位置不滑动乱跑）
        for i in 0..9 {
            cfg.slots[2]
                .children
                .push(build_slot_from_path(&format!(r"C:\Apps\ClashTool{i}.lnk")));
        }

        let mut st = WheelState::new(&cfg);
        st.open_at(
            WheelMetrics::new(390.0, 390.0, 780.0, 780.0, 96, 40, 12),
            (0, 0),
            1.0,
            true,
            HashMap::new(),
        );
        st.open_progress = 1.0;

        // 1. 悬停 1:30 Edge（右侧翼）并推进至收敛
        let edge_slot = st.inner_layout_cache[1];
        let _ = st.on_pointer_move(edge_slot.cx, edge_slot.cy);
        for _ in 0..90 {
            let _ = st.tick(1.0 / 60.0);
        }
        let edge_panel = st.outer_arc.panel.unwrap();
        assert_eq!(edge_panel.dock_side, 0);

        // 2. 切到同侧的 3:00 FlClash：即使同在右侧，也不再拖动旧面板上下滑动，立即原地钉死目标坐标！
        let clash_slot = st.inner_layout_cache[2];
        let _ = st.on_pointer_move(clash_slot.cx, clash_slot.cy);
        let clash_panel = st.outer_arc.panel.unwrap();
        assert_eq!(clash_panel.dock_side, 0);
        assert_eq!(st.outer_open_progress, 0.0);
        let snap_rect = st.panel_morph_rect.unwrap();
        assert!((snap_rect.0 - clash_panel.left).abs() < 0.01);
        assert!((snap_rect.1 - clash_panel.top).abs() < 0.01);

        // 推进至收敛（静止 0% CPU）
        let mut settled = false;
        for _ in 0..180 {
            let (dirty, _) = st.tick(1.0 / 60.0);
            if !dirty {
                settled = true;
                break;
            }
        }
        assert!(settled, "panel fade-in must converge cleanly");

        // 3. 光标进入面板后应激活走廊锁定（视觉上柔化无关主图标）
        let cap0 = st.outer_arc.capsules[0].clone();
        let _ = st.on_pointer_move(cap0.cx, cap0.cy);
        assert!(st.in_corridor_lock);
    }

    fn make_eight_slot_user_like_config() -> AppConfig {
        let mut cfg = AppConfig::default();
        let mut s0 = build_slot_from_path(r"C:\Apps\WorkBuddy.exe");
        s0.label = "WorkBuddy".to_string();
        s0.children.push(build_slot_from_path(r"C:\Apps\ChatGPT.lnk"));

        let mut s1 = build_slot_from_path(r"C:\Apps\msedge.exe");
        s1.label = "Edge 浏览器".to_string();
        let mut chrome = build_slot_from_path(r"C:\Apps\chrome.exe");
        chrome.label = "Google Chrome".to_string();
        s1.children.push(chrome);

        let mut s2 = build_slot_from_path(r"C:\Apps\FlClash.exe");
        s2.label = "FlClash".to_string();

        let mut s3 = build_slot_from_path(r"C:\Apps\MCHOSE.exe");
        s3.label = "MCHOSE HUB".to_string();

        let mut s4 = build_slot_from_path(r"C:\Apps\QQMusic.exe");
        s4.label = "QQ音乐 2".to_string();
        let mut kazumi = build_slot_from_path(r"C:\Apps\Kazumi.exe");
        kazumi.label = "Kazumi".to_string();
        let mut sunshine = build_slot_from_path(r"C:\Apps\Sunshine.exe");
        sunshine.label = "Sunshine".to_string();
        s4.children.push(kazumi);
        s4.children.push(sunshine);

        let mut s5 = build_slot_from_path(r"C:\Apps\steam.exe");
        s5.label = "Steam".to_string();
        s5.children.push(build_slot_from_path(r"C:\Apps\Game1.lnk"));

        let mut s6 = build_slot_from_path(r"C:\Apps\QQ.exe");
        s6.label = "QQ".to_string();

        let mut s7 = build_slot_from_path(r"C:\Apps\Search.exe");
        s7.label = "检索".to_string();

        cfg.slots = vec![s0, s1, s2, s3, s4, s5, s6, s7];
        cfg
    }

    #[test]
    fn safe_corridor_test_a_edge_130_slow_20_step_move_to_chrome_never_drops() {
        let cfg = make_eight_slot_user_like_config();
        let edge_id = cfg.slots[1].id.clone();
        let mut st = WheelState::new(&cfg);
        st.open_at(
            WheelMetrics::new(380.0, 380.0, 760.0, 760.0, 96, 40, 12),
            (0, 0),
            1.0,
            true,
            HashMap::new(),
        );
        st.open_progress = 1.0;

        let edge_slot = st.inner_layout_cache[1];
        let _ = st.on_pointer_move(edge_slot.cx, edge_slot.cy);
        assert_eq!(st.expanded_parent_id.as_deref(), Some(edge_id.as_str()));
        for _ in 0..30 {
            let _ = st.tick(1.0 / 60.0);
        }
        let chrome_cap = st.outer_arc.capsules[0].clone();
        // 锚点修正：1:30 的 Edge 弹出的 Chrome 浮岛应垂直对齐 Edge（不再大幅下垂到 3 点）
        assert!(
            (chrome_cap.cy - edge_slot.cy).abs() <= 12.0,
            "Edge Chrome capsule should align with Edge slot_y ({}), got {}",
            edge_slot.cy,
            chrome_cap.cy
        );

        // 从 Edge 沿略偏下弧线分 20 步慢速（每步 dt=0.025s，总计 0.5s）移向 Chrome 中心
        let steps = 20usize;
        for step in 1..=steps {
            let u = step as f32 / steps as f32;
            let arc_dip = (u * std::f32::consts::PI).sin() * 14.0;
            let x = edge_slot.cx + (chrome_cap.cx - edge_slot.cx) * u;
            let y = edge_slot.cy + (chrome_cap.cy - edge_slot.cy) * u + arc_dip;
            let _ = st.on_pointer_move(x, y);
            let _ = st.tick(0.025);
            assert_eq!(
                st.expanded_parent_id.as_deref(),
                Some(edge_id.as_str()),
                "Edge island dropped at step {step} ({x:.1}, {y:.1})"
            );
        }
        assert_eq!(st.hovered_outer_idx, Some(0));
    }

    #[test]
    fn safe_corridor_test_b_qqmusic_bottom_clamped_crossing_mchose_hub_hits_kazumi_and_sunshine() {
        let cfg = make_eight_slot_user_like_config();
        let qq_id = cfg.slots[4].id.clone();
        let mut win_map = HashMap::new();
        // 复现用户实拍图 2：QQ音乐 2 带 1 个最小化窗口 + 2 个子应用（Kazumi + Sunshine）
        win_map.insert(
            qq_id.clone(),
            vec![WindowInfo {
                hwnd: 505,
                title: "PRX压迫小曲 (DJ燃曲)".to_string(),
                pid: 55,
                exe_path: String::new(),
                exe_name: "qqmusic.exe".to_string(),
                is_minimized: true,
                is_foreground: false,
            }],
        );

        let mut st = WheelState::new(&cfg);
        // 构造 wheel_center_y 贴近视口底部（588 / 760），下方仅剩 44px，迫使 6 点 QQ音乐 2 浮岛停靠右侧！
        st.open_at(
            WheelMetrics::new(380.0, 588.0, 760.0, 760.0, 96, 40, 12),
            (0, 0),
            1.0,
            true,
            win_map,
        );
        st.open_progress = 1.0;

        let qq_slot = st.inner_layout_cache[4];
        let mchose_slot = st.inner_layout_cache[3];
        let _ = st.on_pointer_move(qq_slot.cx, qq_slot.cy);
        assert_eq!(st.expanded_parent_id.as_deref(), Some(qq_id.as_str()));
        for _ in 0..30 {
            let _ = st.tick(1.0 / 60.0);
        }
        let panel = st.outer_arc.panel.expect("QQ音乐 2 panel must exist");
        assert!(
            panel.left > st.metrics.center_x,
            "bottom-clamped QQ音乐 2 panel should dock to the right side"
        );
        assert_eq!(st.outer_arc.capsules.len(), 3); // 1 窗 + Kazumi + Sunshine
        let kazumi_cap = st.outer_arc.capsules[1].clone();
        let sunshine_cap = st.outer_arc.capsules[2].clone();

        // 25 步慢速（每步 dt=0.025s，总计 0.625s）故意斜线穿过 4:30 MCHOSE HUB 图标上方移至 Kazumi！
        let steps = 25usize;
        let mut crossed_mchose = false;
        for step in 1..=steps {
            let u = step as f32 / steps as f32;
            // 二次贝塞尔曲线经由 MCHOSE HUB 中心上方滑入 Kazumi
            let inv = 1.0 - u;
            let x = inv * inv * qq_slot.cx
                + 2.0 * inv * u * mchose_slot.cx
                + u * u * kazumi_cap.cx;
            let y = inv * inv * qq_slot.cy
                + 2.0 * inv * u * mchose_slot.cy
                + u * u * kazumi_cap.cy;
            if (x - mchose_slot.cx).hypot(y - mchose_slot.cy) <= 22.0 {
                crossed_mchose = true;
            }
            let _ = st.on_pointer_move(x, y);
            let _ = st.tick(0.025);
            assert_eq!(
                st.expanded_parent_id.as_deref(),
                Some(qq_id.as_str()),
                "QQ音乐 2 island was stolen by MCHOSE HUB at step {step} ({x:.1}, {y:.1})"
            );
        }
        assert!(
            crossed_mchose,
            "trajectory must actually pass over MCHOSE HUB tile to verify safe corridor"
        );
        assert_eq!(st.hovered_outer_idx, Some(1), "must hit Kazumi row");

        // 再滑到 Sunshine 行（经由行间隙）也必须稳稳命中
        let _ = st.on_pointer_move(sunshine_cap.cx, (kazumi_cap.cy + sunshine_cap.cy) * 0.5);
        let _ = st.on_pointer_move(sunshine_cap.cx, sunshine_cap.cy);
        assert_eq!(st.expanded_parent_id.as_deref(), Some(qq_id.as_str()));
        assert_eq!(st.hovered_outer_idx, Some(2), "must hit Sunshine row");
    }

    #[test]
    fn safe_corridor_test_c_turning_away_from_island_switches_to_steam_immediately() {
        let cfg = make_eight_slot_user_like_config();
        let qq_id = cfg.slots[4].id.clone();
        let steam_id = cfg.slots[5].id.clone();
        let mut st = WheelState::new(&cfg);
        st.open_at(
            WheelMetrics::new(380.0, 588.0, 760.0, 760.0, 96, 40, 12),
            (0, 0),
            1.0,
            true,
            HashMap::new(),
        );
        st.open_progress = 1.0;

        let qq_slot = st.inner_layout_cache[4];
        let steam_slot = st.inner_layout_cache[5];
        let _ = st.on_pointer_move(qq_slot.cx, qq_slot.cy);
        for _ in 0..30 {
            let _ = st.tick(1.0 / 60.0);
        }
        assert_eq!(st.expanded_parent_id.as_deref(), Some(qq_id.as_str()));

        // 逆时针转向 7:30 的 Steam（明确背离右侧浮岛）-> 零延迟立刻切到 Steam！
        let _ = st.on_pointer_move(steam_slot.cx, steam_slot.cy);
        assert_eq!(
            st.expanded_parent_id.as_deref(),
            Some(steam_id.as_str()),
            "moving away from right-docked island to Steam should switch immediately without lag"
        );
        assert_eq!(st.hovered_inner_idx, Some(5));
    }

    #[test]
    fn clicking_closed_inner_slot_emits_launch_action_immediately() {
        let cfg = make_eight_slot_user_like_config();
        let mut st = WheelState::new(&cfg);
        st.open_at(
            WheelMetrics::new(380.0, 380.0, 760.0, 760.0, 96, 40, 12),
            (0, 0),
            1.0,
            true,
            HashMap::new(),
        );
        st.open_progress = 1.0;

        let steam_slot = st.inner_layout_cache[5];
        let down_eff = st.on_left_down(steam_slot.cx, steam_slot.cy);
        assert!(down_eff.is_empty());
        assert!(st.drag.is_some(), "left down on inner tile must arm drag/click state");

        let up_eff = st.on_left_up(steam_slot.cx, steam_slot.cy);
        assert!(
            up_eff
                .iter()
                .any(|e| matches!(e, StateEffect::LaunchAction(_))),
            "left up on closed inner tile must emit LaunchAction"
        );
        assert!(st.closing, "wheel should begin closing after launching app");
    }

    #[test]
    fn clicking_multi_window_inner_slot_activates_existing_window_instead_of_relaunching() {
        let cfg = make_eight_slot_user_like_config();
        let qq_id = cfg.slots[6].id.clone();
        let mut st = WheelState::new(&cfg);
        let mut win_map = HashMap::new();
        win_map.insert(
            qq_id,
            vec![
                WindowInfo {
                    hwnd: 1001,
                    pid: 88,
                    title: "设置".to_string(),
                    exe_path: r"C:\Program Files\Tencent\QQNT\QQ.exe".to_string(),
                    exe_name: "qq.exe".to_string(),
                    is_minimized: false,
                    is_foreground: false,
                },
                WindowInfo {
                    hwnd: 1002,
                    pid: 88,
                    title: "QQ".to_string(),
                    exe_path: r"C:\Program Files\Tencent\QQNT\QQ.exe".to_string(),
                    exe_name: "qq.exe".to_string(),
                    is_minimized: true,
                    is_foreground: false,
                },
            ],
        );
        st.open_at(
            WheelMetrics::new(380.0, 380.0, 760.0, 760.0, 96, 40, 12),
            (0, 0),
            1.0,
            true,
            win_map,
        );
        st.open_progress = 1.0;

        let qq_slot = st.inner_layout_cache[6];
        let _ = st.on_left_down(qq_slot.cx, qq_slot.cy);
        let up_eff = st.on_left_up(qq_slot.cx, qq_slot.cy);
        assert!(
            up_eff
                .iter()
                .any(|e| matches!(e, StateEffect::ActivateWindow(1001))),
            "clicking inner slot with multiple windows must activate existing window"
        );
        assert!(
            !up_eff
                .iter()
                .any(|e| matches!(e, StateEffect::LaunchAction(_))),
            "clicking inner slot with multiple windows must NOT spawn a duplicate process"
        );
    }

    #[test]
    fn hold_release_activates_hovered_slot_and_wheel_pagination_hides_stale_preview() {
        let mut cfg = make_eight_slot_user_like_config();
        for i in 0..8 {
            cfg.slots[0]
                .children
                .push(build_slot_from_path(&format!(r"C:\Apps\Extra{i}.lnk")));
        }
        let mut st = WheelState::new(&cfg);
        st.open_at(
            WheelMetrics::new(390.0, 390.0, 780.0, 780.0, 96, 40, 12),
            (0, 0),
            1.0,
            true,
            HashMap::new(),
        );
        st.open_progress = 1.0;

        // 展开多页浮岛后模拟存在预览窗，滚轮翻页必须清理残留预览与旧悬停项
        let s0 = st.inner_layout_cache[0];
        let _ = st.on_pointer_move(s0.cx, s0.cy);
        st.outer_open_progress = 1.0;
        let cap0 = st.outer_arc.capsules[0].clone();
        st.pointer_x = cap0.cx;
        st.pointer_y = cap0.cy;
        st.hovered_outer_idx = Some(0);
        st.last_preview_hwnd = Some(7777);
        let (changed, wheel_eff) = st.on_wheel(-120);
        assert!(changed);
        assert_eq!(st.outer_page, 1);
        assert!(st.hovered_outer_idx.is_none());
        assert!(st.last_preview_hwnd.is_none());
        assert!(wheel_eff.iter().any(|e| matches!(e, StateEffect::HidePreview)));

        // Hold 模式悬停在 Steam 主槽位松手 -> 自动触发启动并收起轮盘
        let steam_slot = st.inner_layout_cache[5];
        let _ = st.on_pointer_move(steam_slot.cx, steam_slot.cy);
        let rel_eff = st.on_hold_release();
        assert!(
            rel_eff
                .iter()
                .any(|e| matches!(e, StateEffect::LaunchAction(_))),
            "hold release on hovered slot must launch or activate it"
        );
        assert!(st.closing);
    }

    #[test]
    fn workbuddy_top_right_screen_edge_left_docked_1000hz_jitter_across_search_hits_antigravity() {
        // 精确复现用户新截图场景：圆环在屏幕右上方呼出，12 点 WorkBuddy（6 项）被迫停靠左侧翼，
        // 模拟 1000Hz 高回报率游戏鼠标（含单帧 ±2px 楼梯抖动 + 途经 10:30 检索图标停顿 240ms）滑向最底行 Antigravity！
        let mut cfg = make_eight_slot_user_like_config();
        let wb_id = cfg.slots[0].id.clone();
        cfg.slots[0].children = vec![
            build_slot_from_path(r"C:\Apps\DeepSeek.lnk"),
            build_slot_from_path(r"C:\Apps\ChatGPT.lnk"),
            build_slot_from_path(r"C:\Apps\Toolbox.lnk"),
            build_slot_from_path(r"C:\Apps\ZCode.lnk"),
            build_slot_from_path(r"C:\Apps\Doubao.lnk"),
            build_slot_from_path(r"C:\Apps\Antigravity.lnk"),
        ];

        let mut st = WheelState::new(&cfg);
        // 轮盘靠右上：center_x = 560, center_y = 220（顶部仅剩 92px，右侧仅剩 92px -> 12 点菜单落在左翼）
        st.open_at(
            WheelMetrics::new(560.0, 220.0, 780.0, 780.0, 96, 40, 12),
            (0, 0),
            1.0,
            true,
            HashMap::new(),
        );
        st.open_progress = 1.0;

        let wb_slot = st.inner_layout_cache[0];
        let search_slot = st.inner_layout_cache[7];
        let _ = st.on_pointer_move(wb_slot.cx, wb_slot.cy);
        assert_eq!(st.expanded_parent_id.as_deref(), Some(wb_id.as_str()));
        let panel = st.outer_arc.panel.expect("WorkBuddy panel must exist");
        assert_eq!(panel.dock_side, 1, "top-right clamped WorkBuddy should dock on left wing");
        let agy_cap = st.outer_arc.capsules[5].clone();

        // 刚展开第 0 帧（outer_open_progress == 0.0）立即快手出发，故意经由 10:30「检索」中心并掺入 1000Hz 抖动！
        let steps = 80usize;
        let mut crossed_search = false;
        for step in 1..=steps {
            let u = step as f32 / steps as f32;
            let inv = 1.0 - u;
            let base_x = inv * inv * wb_slot.cx
                + 2.0 * inv * u * search_slot.cx
                + u * u * agy_cap.cx;
            let base_y = inv * inv * wb_slot.cy
                + 2.0 * inv * u * search_slot.cy
                + u * u * agy_cap.cy;
            // 模拟 1000Hz 鼠标楼梯状单帧抖动（奇数帧反向微抖 +2px）
            let jitter_x = if step % 3 == 0 { 1.8 } else { 0.0 };
            let jitter_y = if step % 2 == 0 { -1.6 } else { 1.4 };
            let x = if step == steps { agy_cap.cx } else { base_x + jitter_x };
            let y = if step == steps { agy_cap.cy } else { base_y + jitter_y };
            if (x - search_slot.cx).hypot(y - search_slot.cy) <= 18.0 {
                crossed_search = true;
            }
            let _ = st.on_pointer_move(x, y);
            let _ = st.tick(0.008);
            // 模拟途经「检索」时手停顿 240ms 扫视菜单找哪一行
            if step == steps / 2 {
                for _ in 0..12 {
                    let _ = st.tick(0.02);
                }
            }
            assert_eq!(
                st.expanded_parent_id.as_deref(),
                Some(wb_id.as_str()),
                "WorkBuddy menu dropped or jumped at step {step} ({x:.1}, {y:.1})"
            );
        }
        assert!(crossed_search, "trajectory must pass over Search slot");
        assert_eq!(st.hovered_outer_idx, Some(5), "must reliably hit Antigravity row");

        // 模拟中途偶发微偏出走廊进入空白区 100ms 后再拉回面板 -> 不应闪灭
        let _ = st.on_pointer_move(panel.left - 35.0, panel.top - 35.0);
        for _ in 0..5 {
            let _ = st.tick(0.02);
        }
        assert_eq!(st.expanded_parent_id.as_deref(), Some(wb_id.as_str()));
        let _ = st.on_pointer_move(agy_cap.cx, agy_cap.cy);
        assert_eq!(st.hovered_outer_idx, Some(5));
        assert!(st.pending_collapse.is_none());
    }

    #[test]
    fn drilldown_arc_mode_clicks_into_submenu_launches_anchor_and_returns_cleanly() {
        let mut cfg = make_eight_slot_user_like_config();
        cfg.appearance.submenu_style = SubmenuStyle::DrilldownArc;
        let wb_id = cfg.slots[0].id.clone();

        let mut st = WheelState::new(&cfg);
        st.open_at(
            WheelMetrics::new(390.0, 390.0, 780.0, 780.0, 96, 40, 12),
            (0, 0),
            1.0,
            true,
            HashMap::new(),
        );
        st.open_progress = 1.0;

        // 1. 悬停 WorkBuddy 不弹二级菜单（主环安静零乱蹦）
        let wb_slot = st.inner_layout_cache[0];
        let _ = st.on_pointer_move(wb_slot.cx, wb_slot.cy);
        assert!(st.expanded_parent_id.is_none());
        assert!(st.outer_arc.drilldown.is_none());

        // 2. 单击 WorkBuddy 钻入退场弧形二级菜单
        let _ = st.on_left_down(wb_slot.cx, wb_slot.cy);
        let _ = st.on_left_up(wb_slot.cx, wb_slot.cy);
        assert_eq!(st.expanded_parent_id.as_deref(), Some(wb_id.as_str()));
        let dd = st.outer_arc.drilldown.clone().expect("drilldown layout must exist");
        assert_eq!(dd.bubbles.len(), 1);

        // 3. 点击「← 返回」胶囊退回主圆环
        let (bl, bt, br, bb) = dd.back_rect;
        let _ = st.on_left_down((bl + br) * 0.5, (bt + bb) * 0.5);
        assert!(st.expanded_parent_id.is_none());
        assert!(st.outer_arc.drilldown.is_none());

        // 4. 再次钻入后，点击主锚点圆泡直接启动 WorkBuddy 并收起轮盘
        let _ = st.on_left_down(wb_slot.cx, wb_slot.cy);
        let _ = st.on_left_up(wb_slot.cx, wb_slot.cy);
        let dd2 = st.outer_arc.drilldown.clone().unwrap();
        let eff = st.on_left_down(dd2.anchor_cx, dd2.anchor_cy);
        assert!(eff.iter().any(|e| matches!(e, StateEffect::LaunchAction(_))));
        assert!(st.closing);
    }

    #[test]
    fn orbital_arc_hover_expand_safe_corridor_preview_and_click_activate_or_launch() {
        let mut cfg = make_eight_slot_user_like_config();
        cfg.appearance.submenu_style = SubmenuStyle::OrbitalArc;
        let wb_id = cfg.slots[0].id.clone();
        cfg.slots[0].children = vec![
            build_slot_from_path(r"C:\Apps\DeepSeek.lnk"),
            build_slot_from_path(r"C:\Apps\ChatGPT.lnk"),
            build_slot_from_path(r"C:\Apps\ZCode.lnk"),
        ];

        let mut win_map = HashMap::new();
        win_map.insert(
            wb_id.clone(),
            vec![WindowInfo {
                hwnd: 2048,
                title: "WorkBuddy 主窗口".to_string(),
                pid: 42,
                exe_path: r"C:\Apps\WorkBuddy.exe".to_string(),
                exe_name: "workbuddy.exe".to_string(),
                is_minimized: false,
                is_foreground: false,
            }],
        );

        let mut st = WheelState::new(&cfg);
        st.open_at(
            WheelMetrics::new(380.0, 380.0, 760.0, 760.0, 96, 40, 12),
            (0, 0),
            1.0,
            true,
            win_map,
        );
        st.open_progress = 1.0;

        // 1. 悬停 12 点 WorkBuddy 应直出同心外环胶囊（1 窗 + 3 子应用）
        let wb_slot = st.inner_layout_cache[0];
        let edge_slot = st.inner_layout_cache[1];
        let _ = st.on_pointer_move(wb_slot.cx, wb_slot.cy);
        assert_eq!(st.expanded_parent_id.as_deref(), Some(wb_id.as_str()));
        assert!(st.outer_arc.orbital.is_some());
        assert!(st.outer_arc.panel.is_none());
        assert!(st.outer_arc.drilldown.is_none());
        assert_eq!(st.outer_arc.capsules.len(), 4);

        let win_cap = st.outer_arc.capsules[0].clone();
        let child_cap = st.outer_arc.capsules[3].clone();

        // 2. 沿弧线经过邻居槽位（1:30 Edge）滑向最右侧外环胶囊 -> 安全走廊保护不误切
        let steps = 16usize;
        for step in 1..=steps {
            let u = step as f32 / steps as f32;
            let inv = 1.0 - u;
            let x = inv * inv * wb_slot.cx
                + 2.0 * inv * u * edge_slot.cx
                + u * u * child_cap.cx;
            let y = inv * inv * wb_slot.cy
                + 2.0 * inv * u * edge_slot.cy
                + u * u * child_cap.cy;
            let _ = st.on_pointer_move(x, y);
            let _ = st.tick(0.016);
            assert_eq!(
                st.expanded_parent_id.as_deref(),
                Some(wb_id.as_str()),
                "OrbitalArc dropped during safe-corridor sweep at step {step}"
            );
        }
        assert_eq!(st.hovered_outer_idx, Some(3));
        assert!(st.in_corridor_lock);

        // 3. 悬停到运行窗口胶囊 -> 触发 DWM 实时预览
        let preview_eff = st.on_pointer_move(win_cap.cx, win_cap.cy);
        assert!(
            preview_eff
                .iter()
                .any(|e| matches!(e, StateEffect::ShowPreview { target_hwnd: 2048, .. })),
            "hovering orbital window capsule must emit ShowPreview"
        );

        // 4. 点击运行窗口胶囊 -> 立即激活窗口并收起
        let act_eff = st.on_left_down(win_cap.cx, win_cap.cy);
        assert!(act_eff
            .iter()
            .any(|e| matches!(e, StateEffect::ActivateWindow(2048))));
        assert!(st.closing);

        // 5. 重新打开后点击子应用胶囊 -> 经过双击窗口后启动子应用
        st.open_at(
            WheelMetrics::new(380.0, 380.0, 760.0, 760.0, 96, 40, 12),
            (0, 0),
            1.0,
            true,
            HashMap::new(),
        );
        st.open_progress = 1.0;
        let _ = st.on_pointer_move(wb_slot.cx, wb_slot.cy);
        let c0 = st.outer_arc.capsules[0].clone();
        let _ = st.on_left_down(c0.cx, c0.cy);
        let _ = st.on_left_up(c0.cx, c0.cy);
        let mut launched = false;
        for _ in 0..30 {
            let (_, eff) = st.tick(0.02);
            if eff.iter().any(|e| matches!(e, StateEffect::LaunchAction(_))) {
                launched = true;
                break;
            }
        }
        assert!(launched, "clicking orbital child capsule must launch child app");
        assert!(st.closing);
    }

    #[test]
    fn orbital_arc_wide_top_arc_does_not_trap_inner_ring_or_block_neighbor_switch() {
        let mut cfg = make_eight_slot_user_like_config();
        cfg.appearance.submenu_style = SubmenuStyle::OrbitalArc;
        let wb_id = cfg.slots[0].id.clone();
        let clash_id = cfg.slots[2].id.clone();
        cfg.slots[0].children = (0..7)
            .map(|i| build_slot_from_path(&format!(r"C:\Apps\OrbApp{i}.lnk")))
            .collect();

        let mut st = WheelState::new(&cfg);
        st.open_at(
            WheelMetrics::new(390.0, 390.0, 780.0, 780.0, 96, 40, 12),
            (0, 0),
            1.0,
            true,
            HashMap::new(),
        );
        st.open_progress = 1.0;

        let wb_slot = st.inner_layout_cache[0];
        let clash_slot = st.inner_layout_cache[2]; // 3 点槽位（明确远离顶部外环胶囊）
        let _ = st.on_pointer_move(wb_slot.cx, wb_slot.cy);
        assert_eq!(st.expanded_parent_id.as_deref(), Some(wb_id.as_str()));
        assert_eq!(st.outer_arc.capsules.len(), 7);

        // 1. 从 12 点向圆心方向移入镂空内环内侧空白区（明显远离外环胶囊），绝不能被松散 bounds 永久保活
        let inner_void_x = st.metrics.center_x + 28.0;
        let inner_void_y = st.metrics.center_y - 38.0;
        let _ = st.on_pointer_move(inner_void_x, inner_void_y);
        assert!(
            st.pending_collapse.is_some(),
            "moving into inner ring void must schedule pending_collapse instead of being trapped by loose orbital bounds"
        );

        // 2. 重新悬停 12 点后，明确朝下方远离外环胶囊转向 3 点槽位 -> 应立即切换，不被松散 bounds 死锁
        let _ = st.on_pointer_move(wb_slot.cx, wb_slot.cy);
        assert_eq!(st.expanded_parent_id.as_deref(), Some(wb_id.as_str()));
        let _ = st.on_pointer_move(st.metrics.center_x + 30.0, st.metrics.center_y - 20.0);
        let _ = st.on_pointer_move(st.metrics.center_x + 60.0, st.metrics.center_y - 5.0);
        let _ = st.on_pointer_move(clash_slot.cx, clash_slot.cy);
        assert_eq!(
            st.expanded_parent_id.as_deref(),
            Some(clash_id.as_str()),
            "deliberately turning inward away from orbital capsules toward another slot must switch immediately"
        );
    }

    #[test]
    fn orbital_arc_child_drag_reorder_ungroup_and_page_indicator_click() {
        let mut cfg = make_eight_slot_user_like_config();
        cfg.appearance.submenu_style = SubmenuStyle::OrbitalArc;
        let wb_id = cfg.slots[0].id.clone();
        cfg.slots[0].children = (0..9)
            .map(|i| build_slot_from_path(&format!(r"C:\Apps\OrbSub{i}.lnk")))
            .collect();
        let child0_id = cfg.slots[0].children[0].id.clone();
        let child2_id = cfg.slots[0].children[2].id.clone();

        let mut st = WheelState::new(&cfg);
        st.open_at(
            WheelMetrics::new(390.0, 390.0, 780.0, 780.0, 96, 40, 12),
            (0, 0),
            1.0,
            true,
            HashMap::new(),
        );
        st.open_progress = 1.0;

        let wb_slot = st.inner_layout_cache[0];
        let _ = st.on_pointer_move(wb_slot.cx, wb_slot.cy);
        assert_eq!(st.outer_arc.total_outer_pages, 2);
        assert_eq!(st.outer_arc.outer_page, 0);

        // 1. 点击多页指示器不误关闭轮盘，而是切到下一页
        let (px, py) = st.outer_arc.orbital.as_ref().unwrap().page_indicator_pos;
        let _ = st.on_left_down(px, py);
        assert!(!st.closing, "clicking orbital page indicator must not close wheel");
        assert_eq!(st.outer_arc.outer_page, 1);

        // 切回第 0 页做拖拽重排
        let (px2, py2) = st.outer_arc.orbital.as_ref().unwrap().page_indicator_pos;
        let _ = st.on_left_down(px2, py2);
        assert_eq!(st.outer_arc.outer_page, 0);

        // 2. 拖拽第 0 颗子应用胶囊到第 2 颗位置 -> 重排成功且触发 SaveConfig
        let cap0 = st.outer_arc.capsules[0].clone();
        let cap2 = st.outer_arc.capsules[2].clone();
        let _ = st.on_left_down(cap0.cx, cap0.cy);
        let _ = st.on_pointer_move(cap2.cx, cap2.cy);
        let reorder_eff = st.on_left_up(cap2.cx, cap2.cy);
        assert!(reorder_eff.iter().any(|e| matches!(e, StateEffect::SaveConfig)));
        let new_order: Vec<&str> = st.slots[0].children.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(new_order[2], child0_id.as_str());
        assert_eq!(new_order[1], child2_id.as_str());

        // 3. 拖拽子应用回到内环两个主槽位之间的空白环带（约 6:45 方位）-> 移出分组成为顶层主槽位
        let prev_slots_len = st.slots.len();
        let cap_drag = st.outer_arc.capsules[0].clone();
        let _ = st.on_left_down(cap_drag.cx, cap_drag.cy);
        let gap_angle = 112.5f32.to_radians();
        let ungroup_x = st.metrics.center_x + gap_angle.cos() * st.metrics.inner_radius;
        let ungroup_y = st.metrics.center_y + gap_angle.sin() * st.metrics.inner_radius;
        let _ = st.on_pointer_move(ungroup_x, ungroup_y);
        let ungroup_eff = st.on_left_up(ungroup_x, ungroup_y);
        assert!(ungroup_eff.iter().any(|e| matches!(e, StateEffect::SaveConfig)));
        assert_eq!(st.slots.len(), prev_slots_len + 1);
        assert_eq!(st.slots.iter().find(|s| s.id == wb_id).unwrap().children.len(), 8);
    }

    #[test]
    fn orbital_arc_radial_slide_across_gap_and_double_click_inline_edit_at_sector_midpoint() {
        let mut cfg = make_eight_slot_user_like_config();
        cfg.appearance.submenu_style = SubmenuStyle::OrbitalArc;
        let wb_id = cfg.slots[0].id.clone();
        cfg.slots[0].children = vec![
            build_slot_from_path(r"C:\Apps\DeepSeek.lnk"),
            build_slot_from_path(r"C:\Apps\ChatGPT.lnk"),
            build_slot_from_path(r"C:\Apps\ZCode.lnk"),
        ];

        let mut st = WheelState::new(&cfg);
        st.open_at(
            WheelMetrics::new(390.0, 390.0, 780.0, 780.0, 96, 40, 12),
            (0, 0),
            1.0,
            true,
            HashMap::new(),
        );
        st.open_progress = 1.0;

        let wb_slot = st.inner_layout_cache[0];
        let _ = st.on_pointer_move(wb_slot.cx, wb_slot.cy);
        let orb = st.outer_arc.orbital.as_ref().expect("orbital layout must exist");
        let r_start = st.metrics.inner_radius;
        let r_end = orb.orbit_radius;
        let angle = wb_slot.angle_rad;

        // 1. 从 12 点主槽位纯径向向外滑出，逐像素跨过主环外沿 4.5px 缝隙进入正上方扇环切片
        for step in 1..=12 {
            let r = r_start + (r_end - r_start) * (step as f32 / 12.0);
            let mx = st.metrics.center_x + angle.cos() * r;
            let my = st.metrics.center_y + angle.sin() * r;
            let _ = st.on_pointer_move(mx, my);
            assert_eq!(
                st.expanded_parent_id.as_deref(),
                Some(wb_id.as_str()),
                "radial slide across 4.5px gap dropped orbital arc at step {step}"
            );
            assert!(
                st.pending_collapse.is_none(),
                "radial slide across 4.5px gap must not schedule collapse at step {step}"
            );
        }
        assert!(
            st.hovered_outer_idx.is_some(),
            "radial slide into orbital ring must hit a curved sector"
        );

        // 2. 双击命中的扇环弧中点 -> 进入原地重命名且 IME 锚点精准位于该扇环弧中点下方
        let hit_idx = st.hovered_outer_idx.unwrap();
        let target_cap = st
            .outer_arc
            .capsules
            .iter()
            .find(|c| c.index == hit_idx)
            .cloned()
            .unwrap();
        let _ = st.on_left_down(target_cap.cx, target_cap.cy);
        let _ = st.on_left_up(target_cap.cx, target_cap.cy);
        let _ = st.on_left_down(target_cap.cx, target_cap.cy);
        let up2 = st.on_left_up(target_cap.cx, target_cap.cy);
        let ime_anchor = up2.iter().find_map(|e| match e {
            StateEffect::BeginImeEdit { anchor_logical } => Some(*anchor_logical),
            _ => None,
        });
        assert!(st.edit.is_some(), "double-clicking orbital sector must begin inline edit");
        let (ax, ay) = ime_anchor.expect("BeginImeEdit must be emitted");
        assert!((ax - target_cap.cx).abs() < 1.0);
        assert!((ay - (target_cap.cy + target_cap.h * 0.65)).abs() < 1.0);

        // 3. 在水平编辑浮条偏右区域（超出短标签原弧宽、但仍在 142px 浮条内）点击不应意外关闭编辑
        let (ecx, ecy, ew, _eh) = orbital_edit_overlay_rect(
            target_cap.cx,
            target_cap.cy,
            st.metrics.logical_w,
            st.metrics.logical_h,
        );
        let _ = st.on_left_down(ecx + ew * 0.42, ecy);
        assert!(
            st.edit.is_some(),
            "clicking inside horizontal orbital edit overlay must keep inline edit active"
        );
        // 点击浮条外则提交并退出编辑
        let _ = st.on_left_down(ecx + ew * 0.85, ecy + 45.0);
        assert!(
            st.edit.is_none(),
            "clicking outside horizontal orbital edit overlay must commit and exit edit"
        );
    }

    #[test]
    fn orbital_arc_wheel_scrolls_inner_ring_when_pointer_is_on_inner_slot() {
        let mut cfg = AppConfig::default();
        cfg.appearance.submenu_style = SubmenuStyle::OrbitalArc;
        cfg.appearance.slots_per_page = 8;
        let mut wb = build_slot_from_path(r"C:\Apps\WorkBuddy.exe");
        for i in 0..10 {
            wb.children
                .push(build_slot_from_path(&format!(r"C:\Apps\Child{i}.lnk")));
        }
        let mut slots = vec![wb];
        for i in 0..11 {
            slots.push(build_slot_from_path(&format!(r"C:\Apps\Main{i}.exe")));
        }
        cfg.slots = slots;

        let mut st = WheelState::new(&cfg);
        let m = WheelMetrics::new(390.0, 390.0, 780.0, 780.0, 96, 40, 8);
        st.open_at(m, (0, 0), 1.0, true, HashMap::new());
        st.open_progress = 1.0;

        // 悬停主槽位 0 展开宽同心外环（2 页），光标停在主槽位 0 上滚轮应滚动主圆环而非误翻外环页
        let parent = st.inner_layout_cache[0];
        let _ = st.on_pointer_move(parent.cx, parent.cy);
        assert!(st.outer_arc.total_outer_pages > 1);
        assert_eq!(st.outer_arc.outer_page, 0);
        let (changed, _) = st.on_wheel(-120);
        assert!(changed);
        assert_eq!(
            st.outer_arc.outer_page, 0,
            "scrolling wheel while pointer is on inner slot must not hijack to orbital page"
        );
        assert!(
            st.ring_to > 0.0,
            "scrolling wheel while pointer is on inner slot should scroll inner ring"
        );

        // 光标移到外环页码指示器上滚轮 -> 翻外环页
        let (ix, iy) = st.outer_arc.orbital.as_ref().unwrap().page_indicator_pos;
        st.pointer_x = ix;
        st.pointer_y = iy;
        let (changed2, _) = st.on_wheel(-120);
        assert!(changed2);
        assert_eq!(
            st.outer_arc.outer_page, 1,
            "scrolling wheel on orbital page indicator must flip outer page"
        );
    }

    #[test]
    fn outside_click_closes_on_void_and_protects_interactive_targets_and_modal_states() {
        let mut cfg = make_eight_slot_user_like_config();
        cfg.trigger.click_outside_to_close = true;
        cfg.appearance.submenu_style = SubmenuStyle::SatelliteIsland;

        let mut st = WheelState::new(&cfg);
        let metrics = WheelMetrics::new(390.0, 390.0, 780.0, 780.0, 96, 40, 12);
        st.open_at(metrics, (0, 0), 1.0, true, HashMap::new());
        st.open_progress = 1.0;

        // 1. 悬停 12 点展开侧翼浮岛后，点击内环槽位、外环胶囊及浮岛空白区均不误关
        let wb_slot = st.inner_layout_cache[0];
        let _ = st.on_pointer_move(wb_slot.cx, wb_slot.cy);
        let cap0 = st.outer_arc.capsules[0].clone();
        let panel = st.outer_arc.panel.expect("panel should be visible");

        assert!(st.is_point_on_interactive_target(wb_slot.cx, wb_slot.cy));
        assert!(st.is_point_on_interactive_target(cap0.cx, cap0.cy));
        assert!(st.is_point_on_interactive_target(panel.left + 8.0, panel.top + 6.0));
        let _ = st.on_outside_click(wb_slot.cx, wb_slot.cy);
        assert!(!st.closing, "clicking inner slot must not close wheel");
        let _ = st.on_outside_click(cap0.cx, cap0.cy);
        assert!(!st.closing, "clicking outer capsule must not close wheel");
        let _ = st.on_outside_click(panel.left + 8.0, panel.top + 6.0);
        assert!(!st.closing, "clicking side island panel area must not close wheel");

        // 2. 编辑态、拖拽态、右键菜单态、OLE 拖放态下点击外部空白绝不误关
        let child_id = cfg.slots[0].children[0].id.clone();
        let _ = st.begin_inline_edit(&child_id);
        let _ = st.on_outside_click(-120.0, -80.0);
        assert!(!st.closing, "inline edit state must not close on outside click");
        let _ = st.cancel_inline_edit();

        st.context_menu_open = true;
        let _ = st.on_outside_click(-120.0, -80.0);
        assert!(!st.closing, "context menu open state must not close on outside click");
        st.context_menu_open = false;

        st.ole_drag_active = true;
        let _ = st.on_outside_click(-120.0, -80.0);
        assert!(!st.closing, "ole drag state must not close on outside click");
        st.ole_drag_active = false;

        let _ = st.on_left_down(wb_slot.cx, wb_slot.cy);
        assert!(st.drag.is_some());
        let _ = st.on_outside_click(-120.0, -80.0);
        assert!(!st.closing, "drag state must not close on outside click");
        st.cancel_drag();

        // 3. 点击窗口外部空白坐标 -> 触发关闭
        let _ = st.on_outside_click(-120.0, -80.0);
        assert!(st.closing, "clicking outside window bounds must close wheel");

        // 4. 重新打开后，点击镂空内孔圆心空白 -> 触发关闭
        st.open_at(metrics, (0, 0), 1.0, true, HashMap::new());
        st.open_progress = 1.0;
        let _ = st.on_outside_click(metrics.center_x, metrics.center_y);
        assert!(st.closing, "clicking hollow center void must close wheel");

        // 5. 关闭开关后，无论外部空白还是内部空白均不关闭
        cfg.trigger.click_outside_to_close = false;
        st.sync_from_config(&cfg, true);
        st.open_at(metrics, (0, 0), 1.0, true, HashMap::new());
        st.open_progress = 1.0;

        let _ = st.on_outside_click(-150.0, -150.0);
        assert!(!st.closing, "disabled toggle must ignore hook outside click");
        let _ = st.on_outside_click(metrics.center_x, metrics.center_y);
        assert!(!st.closing, "disabled toggle must ignore hollow center outside click");
        let _ = st.on_left_down(metrics.center_x, metrics.center_y);
        assert!(!st.closing, "disabled toggle must ignore on_left_down hollow center click");
        let _ = st.on_left_down(12.0, 12.0);
        assert!(!st.closing, "disabled toggle must ignore on_left_down outer void click");
    }

    #[test]
    fn outside_click_protects_drilldown_orbital_and_undo_targets() {
        let mut cfg = make_eight_slot_user_like_config();
        cfg.trigger.click_outside_to_close = true;
        cfg.appearance.submenu_style = SubmenuStyle::DrilldownArc;

        let mut st = WheelState::new(&cfg);
        let metrics = WheelMetrics::new(390.0, 390.0, 780.0, 780.0, 96, 40, 12);
        st.open_at(metrics, (0, 0), 1.0, true, HashMap::new());
        st.open_progress = 1.0;

        // 钻入退场弧形态：返回键、主锚点、子气泡均不可误关；空白处可关闭
        let wb_slot = st.inner_layout_cache[0];
        let _ = st.on_left_down(wb_slot.cx, wb_slot.cy);
        let _ = st.on_left_up(wb_slot.cx, wb_slot.cy);
        let dd = st.outer_arc.drilldown.clone().expect("drilldown must be active");
        let (bl, bt, br, bb) = dd.back_rect;
        assert!(st.is_point_on_interactive_target((bl + br) * 0.5, (bt + bb) * 0.5));
        assert!(st.is_point_on_interactive_target(dd.anchor_cx, dd.anchor_cy));
        let bubble = st.outer_arc.capsules[0].clone();
        assert!(st.is_point_on_interactive_target(bubble.cx, bubble.cy));
        let _ = st.on_outside_click((bl + br) * 0.5, (bt + bb) * 0.5);
        let _ = st.on_outside_click(dd.anchor_cx, dd.anchor_cy);
        let _ = st.on_outside_click(bubble.cx, bubble.cy);
        assert!(!st.closing, "drilldown controls must not close wheel on outside click");

        // 同心外环多页态 + 撤销胶囊：页码指示器、扇环胶囊、撤销胶囊均不误关
        cfg.appearance.submenu_style = SubmenuStyle::OrbitalArc;
        cfg.slots[0].children = (0..9)
            .map(|i| build_slot_from_path(&format!(r"C:\Apps\OrbProtect{i}.lnk")))
            .collect();
        st.sync_from_config(&cfg, true);
        st.open_at(metrics, (0, 0), 1.0, true, HashMap::new());
        st.open_progress = 1.0;
        let wb_slot2 = st.inner_layout_cache[0];
        let _ = st.on_pointer_move(wb_slot2.cx, wb_slot2.cy);
        let (px, py) = st.outer_arc.orbital.as_ref().unwrap().page_indicator_pos;
        let orb_cap = st.outer_arc.capsules[0].clone();
        assert!(st.is_point_on_interactive_target(px, py));
        assert!(st.is_point_on_interactive_target(orb_cap.cx, orb_cap.cy));
        let _ = st.on_outside_click(px, py);
        let _ = st.on_outside_click(orb_cap.cx, orb_cap.cy);
        assert!(!st.closing, "orbital page indicator and capsule must not close wheel");

        // 撤销胶囊不误关
        let remove_id = cfg.slots[1].id.clone();
        let _ = st.remove_slot_with_undo(&remove_id);
        let (ul, ut, ur, ub) = st.undo_button_rect().expect("undo banner must exist");
        let (ucx, ucy) = ((ul + ur) * 0.5, (ut + ub) * 0.5);
        assert!(st.is_point_on_interactive_target(ucx, ucy));
        let _ = st.on_outside_click(ucx, ucy);
        assert!(!st.closing, "undo capsule must not close wheel");

        // 模拟 WM_LBUTTONDOWN 先于 HookEvent::OutsideClick 到达：
        // 点击撤销胶囊后 undo 被消费，随后到达的同坐标 OutsideClick 绝不误关轮盘
        let _ = st.on_left_down(ucx, ucy);
        assert!(st.undo.is_none(), "undo should have been consumed by on_left_down");
        let _ = st.on_outside_click(ucx + 1.0, ucy - 1.0);
        assert!(
            !st.closing,
            "late hook OutsideClick for same undo click must not close wheel"
        );
        // 但紧接着点击外部不同坐标空白仍应立即关闭
        let _ = st.on_outside_click(-120.0, -80.0);
        assert!(
            st.closing,
            "subsequent click on exterior void must still close wheel"
        );
    }

    #[test]
    fn outside_click_protects_ring_band_gap_and_late_drilldown_back_click() {
        let mut cfg = make_eight_slot_user_like_config();
        cfg.trigger.click_outside_to_close = true;
        cfg.appearance.submenu_style = SubmenuStyle::DrilldownArc;

        let mut st = WheelState::new(&cfg);
        let metrics = WheelMetrics::new(390.0, 390.0, 780.0, 780.0, 96, 40, 12);
        st.open_at(metrics, (0, 0), 1.0, true, HashMap::new());
        st.open_progress = 1.0;

        // 1. 主圆环实体环带上两个图标之间的间隙像素（未命中图标 tile，但位于 ring_in..=ring_out）不误关
        let mid_r = (metrics.ring_inner_radius() + metrics.ring_outer_radius()) * 0.5;
        let gap_angle = (st.inner_layout_cache[0].angle_rad + st.inner_layout_cache[1].angle_rad) * 0.5;
        let gx = metrics.center_x + mid_r * gap_angle.cos();
        let gy = metrics.center_y + mid_r * gap_angle.sin();
        assert!(
            st.is_point_on_interactive_target(gx, gy),
            "ring glass band gap must match on_left_down non-closing region"
        );
        let _ = st.on_outside_click(gx, gy);
        assert!(!st.closing, "clicking ring band gap must not close wheel");

        // 2. 退场弧形下 WM_LBUTTONDOWN 先点返回键退出钻入，随后延迟到达的同坐标 OutsideClick 绝不误关
        let wb_slot = st.inner_layout_cache[0];
        let _ = st.on_left_down(wb_slot.cx, wb_slot.cy);
        let _ = st.on_left_up(wb_slot.cx, wb_slot.cy);
        let dd = st.outer_arc.drilldown.clone().expect("drilldown must be active");
        let (bl, bt, br, bb) = dd.back_rect;
        let (bx, by) = ((bl + br) * 0.5, (bt + bb) * 0.5);

        let _ = st.on_left_down(bx, by);
        assert!(st.outer_arc.drilldown.is_none(), "back button must exit drilldown");
        let _ = st.on_outside_click(bx, by);
        assert!(
            !st.closing,
            "late hook OutsideClick for same drilldown back click must not close wheel"
        );
    }

    #[test]
    fn read_only_stacky_mode_blocks_mutating_actions_and_launches_child_immediately() {
        let mut cfg = make_eight_slot_user_like_config();
        let original_slots = cfg.slots.clone();
        let mut st = WheelState::new(&cfg);
        let metrics = WheelMetrics::new(390.0, 390.0, 780.0, 780.0, 96, 40, 12);

        // 模拟 Stacky 只读映射槽位（含 1 个分类与 2 个子项）
        let stacky_slots = vec![RingSlot {
            id: "stacky-cat:系统工具".to_string(),
            label: "系统工具".to_string(),
            action: SlotAction::OpenPath {
                path: r"C:\Users\Demo\Stacky\系统工具".to_string(),
            },
            enabled: true,
            icon_path: None,
            children: vec![
                RingSlot {
                    id: "stacky-item:0:0:系统工具".to_string(),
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
                    id: "stacky-item:0:1:系统工具".to_string(),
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
            ],
        }];

        st.sync_from_config_with_slots(&cfg, true, Some((stacky_slots, true)));
        st.open_at(metrics, (0, 0), 1.0, true, HashMap::new());
        st.open_progress = 1.0;

        assert!(st.slots_read_only);
        assert!(st.begin_inline_edit("stacky-item:0:0:系统工具").is_empty());
        assert!(st.edit.is_none());
        assert!(st.remove_slot_with_undo("stacky-cat:系统工具").is_empty());
        assert_eq!(st.slots.len(), 1);
        assert!(st
            .ungroup_slot_action("stacky-cat:系统工具", "stacky-item:0:0:系统工具")
            .is_empty());
        assert!(st
            .on_ole_drop(390.0, 390.0, &[r"C:\Windows\notepad.exe".to_string()])
            .is_empty());

        // apply_to_config 绝不污染独立模式的 config.slots
        st.apply_to_config(&mut cfg);
        assert_eq!(cfg.slots, original_slots);

        // 拖拽移动不激活 drag.active
        let s0 = st.inner_layout_cache[0];
        let _ = st.on_left_down(s0.cx, s0.cy);
        let _ = st.on_pointer_move(s0.cx + 40.0, s0.cy + 40.0);
        assert!(st.drag.as_ref().is_some_and(|d| !d.active));
        let _ = st.on_left_up(s0.cx, s0.cy);
    }

    #[test]
    fn stacky_large_category_34_items_paginates_cleanly_across_all_submenu_styles() {
        let children: Vec<RingSlot> = (0..34)
            .map(|i| RingSlot {
                id: format!("stacky-item:0:{i}:系统工具"),
                label: format!("工具项 {i:02}"),
                action: SlotAction::LaunchApp {
                    target: format!(r"C:\Tools\tool_{i}.exe"),
                    args: None,
                    working_dir: None,
                    match_exe: None,
                    wake_hotkey: None,
                },
                enabled: true,
                icon_path: None,
                children: Vec::new(),
            })
            .collect();

        let stacky_slots = vec![RingSlot {
            id: "stacky-cat:系统工具".to_string(),
            label: "系统工具".to_string(),
            action: SlotAction::OpenPath {
                path: r"C:\Users\Demo\Stacky\系统工具".to_string(),
            },
            enabled: true,
            icon_path: None,
            children,
        }];

        for style in [
            SubmenuStyle::SatelliteIsland,
            SubmenuStyle::OrbitalArc,
            SubmenuStyle::DrilldownArc,
        ] {
            let mut cfg = AppConfig::default();
            cfg.appearance.submenu_style = style;
            let mut st = WheelState::new(&cfg);
            st.sync_from_config_with_slots(&cfg, true, Some((stacky_slots.clone(), true)));
            let metrics = WheelMetrics::new(390.0, 390.0, 780.0, 780.0, 96, 40, 12);
            st.open_at(metrics, (0, 0), 1.0, true, HashMap::new());
            st.open_progress = 1.0;

            st.expanded_parent_id = Some("stacky-cat:系统工具".to_string());
            st.outer_page = 0;
            st.rebuild_outer_layout();

            assert!(
                st.outer_arc.total_outer_pages > 1,
                "34 items must paginate in style {style:?}"
            );
            assert!(
                !st.outer_arc.capsules.is_empty(),
                "page 0 capsules must be non-empty in style {style:?}"
            );
            // 将指针定位至首个胶囊上执行滚轮向下翻页
            let c0 = &st.outer_arc.capsules[0];
            st.pointer_x = c0.cx;
            st.pointer_y = c0.cy;
            st.hovered_outer_idx = Some(0);
            let (dirty, _) = st.on_wheel(-120);
            assert!(dirty, "wheel down must advance outer page in style {style:?}");
            assert_eq!(st.outer_page, 1);
        }
    }

    #[test]
    fn center_hub_left_click_toggles_recommendations_and_right_click_opens_settings() {
        let cfg = AppConfig::default();
        let mut st = WheelState::new(&cfg);
        let metrics = WheelMetrics::new(390.0, 390.0, 780.0, 780.0, 96, 40, 12);
        st.open_at(metrics, (0, 0), 1.0, true, HashMap::new());
        st.open_progress = 1.0;

        st.recommendations = vec![RingSlot {
            id: "hub-rec:c1".to_string(),
            label: "Chrome".to_string(),
            action: SlotAction::LaunchApp {
                target: r"C:\Program Files\Chrome\chrome.exe".to_string(),
                args: None,
                working_dir: None,
                match_exe: None,
                wake_hotkey: None,
            },
            enabled: true,
            icon_path: None,
            children: Vec::new(),
        }];

        // 左键点中心圆盘展开此刻建议
        let eff = st.on_left_down(metrics.center_x, metrics.center_y);
        assert_eq!(
            st.expanded_parent_id.as_deref(),
            Some(HUB_RECOMMEND_PARENT_ID)
        );
        assert_eq!(st.outer_items.len(), 1);
        assert!(eff.iter().any(|e| matches!(e, StateEffect::PrewarmIcons(_))));

        // 鼠标从圆心直线向上滑过 12 点钟主槽位前往推荐浮岛：绝不被 12 点槽位抢占误切
        let top_slot = st.inner_layout_cache[0];
        let _ = st.on_pointer_move(top_slot.cx, top_slot.cy);
        assert_eq!(
            st.expanded_parent_id.as_deref(),
            Some(HUB_RECOMMEND_PARENT_ID),
            "passing over 12-o'clock slot toward recommendation island must not steal focus"
        );
        assert!(st.hovered_inner_idx.is_none());

        // 点击推荐胶囊立即发射 LaunchAction（0ms 瞬发）
        let cap = st.outer_arc.capsules[0].clone();
        let _ = st.on_left_down(cap.cx, cap.cy);
        let up_eff = st.on_left_up(cap.cx, cap.cy);
        assert!(up_eff
            .iter()
            .any(|e| matches!(e, StateEffect::LaunchAction(_))));

        // 重新打开后右键点中心圆盘直达设置窗
        st.open_at(metrics, (0, 0), 1.0, true, HashMap::new());
        st.open_progress = 1.0;
        let r_eff = st.on_right_down(metrics.center_x, metrics.center_y, (100, 100));
        assert!(r_eff
            .iter()
            .any(|e| matches!(e, StateEffect::OpenSettings)));
    }
}
