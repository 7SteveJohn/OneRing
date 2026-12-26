use std::f32::consts::{FRAC_PI_2, PI, TAU};

pub const INNER_TILE_BASE: f32 = 41.0;
pub const INNER_TILE_COMPACT: f32 = 36.0;
/// 单页悬浮侧翼光学浮岛最多展示的条目数（超过 7 行自动平滑分页，支持滚轮翻页）。
pub const MAX_CAPSULES_PER_OUTER_PAGE: usize = 7;

const PANEL_WIDTH_FULL: f32 = 222.0;
const PANEL_WIDTH_MIN_SQUEEZE: f32 = 174.0;
const PANEL_HEADER_H: f32 = 28.0;
const PANEL_ROW_H: f32 = 25.0;
const PANEL_ROW_GAP: f32 = 1.5;
const PANEL_PAD_X: f32 = 9.0;
const PANEL_PAD_TOP_COMPACT: f32 = 7.0;
const PANEL_PAD_BOTTOM: f32 = 6.0;
const PANEL_DIVIDER_H: f32 = 7.0;
const PANEL_FOOTER_H: f32 = 14.0;

pub const ORBITAL_RING_GAP: f32 = 4.5;
pub const ORBITAL_RING_THICKNESS: f32 = 30.0;
pub const ORBITAL_EDIT_OVERLAY_W: f32 = 142.0;
pub const ORBITAL_EDIT_OVERLAY_H: f32 = 30.0;
const ORBITAL_SECTOR_MIN_ARC_PX: f32 = 66.0;
const ORBITAL_SECTOR_MAX_ARC_PX: f32 = 148.0;
const ORBITAL_SECTOR_GAP_PX: f32 = 3.5;
const ORBITAL_MAX_TOTAL_SPAN_RAD: f32 = 295.0 * PI / 180.0;

/// 计算同心外环原地重命名水平编辑浮条的精确逻辑坐标矩形 `(cx, cy, w, h)`（渲染与点击命中共用）。
pub fn orbital_edit_overlay_rect(
    sector_cx: f32,
    sector_cy: f32,
    logical_w: f32,
    logical_h: f32,
) -> (f32, f32, f32, f32) {
    let edit_w = ORBITAL_EDIT_OVERLAY_W.min((logical_w - 20.0).max(96.0));
    let edit_h = ORBITAL_EDIT_OVERLAY_H;
    let min_cx = edit_w * 0.5 + 8.0;
    let max_cx = (logical_w - edit_w * 0.5 - 8.0).max(min_cx);
    let min_cy = edit_h * 0.5 + 7.0;
    let max_cy = (logical_h - edit_h * 0.5 - 7.0).max(min_cy);
    (
        sector_cx.clamp(min_cx, max_cx),
        sector_cy.clamp(min_cy, max_cy),
        edit_w,
        edit_h,
    )
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InnerSlotLayout {
    pub slot_index: usize,
    pub angle_rad: f32,
    pub cx: f32,
    pub cy: f32,
    pub size: f32,
    /// 连续滚动缝隙处的淡入淡出透明度 `[0.0, 1.0]`。
    pub edge_alpha: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OuterCapsuleSpec {
    pub key: String,
    pub label: String,
    pub is_window: bool,
    pub width_override: Option<f32>,
}

/// 悬浮光学浮岛内的单行条目几何（水平规整排版，保持与既有命中/预览接口兼容）。
#[derive(Debug, Clone, PartialEq)]
pub struct OuterCapsuleLayout {
    pub index: usize,
    pub ring_layer: usize,
    pub radius: f32,
    pub theta_rad: f32,
    /// 水平浮岛内所有条目旋转角恒为 `0.0`，保证文字和中文 IME 光标像素级精准。
    pub angle_rad: f32,
    pub cx: f32,
    pub cy: f32,
    pub w: f32,
    pub h: f32,
}

/// 悬浮光学浮岛整体几何（区分完整浮岛与 1~2 项无顶栏超轻盈紧凑浮岛）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OuterPanelRect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    /// `true` 表示 1~2 项无顶栏紧凑浮岛形态，`false` 表示完整侧翼光学浮岛形态。
    pub is_compact: bool,
    pub header_height: f32,
    /// 若本页同时包含运行窗口与分组子应用，记录分隔线的纵坐标。
    pub divider_y: Option<f32>,
    /// 主槽位所在极角（弧度），用于绘制环带外沿微弧光刻痕与微光导桥。
    pub anchor_angle_rad: f32,
    /// 环带外沿引出微光导桥的起点与终点（位于圆环外沿 -> 浮岛近边缝隙）。
    pub bridge_start: (f32, f32),
    pub bridge_end: (f32, f32),
    /// 浮岛相对主槽位的滑出单位方向向量（用于极角轻盈推展动效）。
    pub slide_dir: (f32, f32),
    /// 停靠方位编码：`0=右侧翼`, `1=左侧翼`, `2=正上方`, `3=正下方`（用于禁止跨方位满屏飞越）。
    pub dock_side: u8,
}

/// 退场钻入式二级弧形菜单中的单颗子气泡 + 水平文字标签几何。
#[derive(Debug, Clone, PartialEq)]
pub struct DrilldownBubbleLayout {
    pub index: usize,
    pub bubble_cx: f32,
    pub bubble_cy: f32,
    pub bubble_r: f32,
    pub label_left: f32,
    pub label_top: f32,
    pub label_right: f32,
    pub label_bottom: f32,
    /// 整行合并命中框（覆盖圆形图标气泡 + 水平文字标签，点击任意位置即命中）。
    pub hit_left: f32,
    pub hit_top: f32,
    pub hit_right: f32,
    pub hit_bottom: f32,
}

/// 退场钻入式（Drilldown Arc）二级菜单整体布局：
/// 其余 7 个无关主槽位退场隐藏，仅保留当前锚点气泡 + 内侧 `← 返回` 胶囊 + 外侧弧形子气泡队列。
#[derive(Debug, Clone, PartialEq)]
pub struct DrilldownArcLayout {
    pub anchor_cx: f32,
    pub anchor_cy: f32,
    pub anchor_r: f32,
    pub back_rect: (f32, f32, f32, f32),
    pub expand_right: bool,
    pub bubbles: Vec<DrilldownBubbleLayout>,
}

/// 同心外环（OrbitalArc）中的单段弯曲圆弧扇环切片几何。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrbitalSectorLayout {
    pub index: usize,
    pub start_angle: f32,
    pub end_angle: f32,
    pub mid_angle: f32,
    pub r_in: f32,
    pub r_out: f32,
    pub arc_span: f32,
}

/// 同心外环（OrbitalArc）二级菜单整体布局：
/// 内环保持不动，紧贴主圆环外沿展开同心弯曲圆弧扇环切片（Curved Annular Sectors）。
#[derive(Debug, Clone, PartialEq)]
pub struct OrbitalArcLayout {
    /// 展开主槽位所在极角（弧度），用于绘制环带外沿微光弧刻痕与安全走廊锚点。
    pub anchor_angle_rad: f32,
    /// 同心外环圆心坐标（供极坐标命中与安全走廊直接使用）。
    pub center_x: f32,
    pub center_y: f32,
    /// 紧贴主圆环外沿的外环内径与外径（`r_in = ring_outer_radius + 4.5`，`r_out = r_in + 30.0`）。
    pub r_in: f32,
    pub r_out: f32,
    /// 同心外环中线参考半径（`(r_in + r_out) * 0.5`）。
    pub orbit_radius: f32,
    /// 各段弯曲扇环切片几何（与 `OuterArcLayout.capsules` 一一对应）。
    pub sectors: Vec<OrbitalSectorLayout>,
    /// 扇环群精准外接包络矩形 `(left, top, right, bottom)`，供撤销胶囊避让等复用。
    pub bounds: (f32, f32, f32, f32),
    /// 多页时的轻盈页码提示锚点 `(cx, cy)`。
    pub page_indicator_pos: (f32, f32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct OuterArcLayout {
    pub capsules: Vec<OuterCapsuleLayout>,
    pub panel: Option<OuterPanelRect>,
    pub orbital: Option<OrbitalArcLayout>,
    pub drilldown: Option<DrilldownArcLayout>,
    pub center_angle_rad: f32,
    pub half_span_rad: f32,
    pub min_radius: f32,
    pub max_radius: f32,
    pub outer_page: usize,
    pub total_outer_pages: usize,
}

impl OuterArcLayout {
    /// 返回当前悬停直出二级菜单（侧翼浮岛或同心外环）的外接包络矩形 `(left, top, right, bottom)`。
    pub fn hover_bounds(&self) -> Option<(f32, f32, f32, f32)> {
        if let Some(p) = self.panel {
            Some((p.left, p.top, p.right, p.bottom))
        } else {
            self.orbital.as_ref().map(|o| o.bounds)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WheelMetrics {
    pub center_x: f32,
    pub center_y: f32,
    pub logical_w: f32,
    pub logical_h: f32,
    pub inner_radius: f32,
    pub outer_gap: f32,
    pub tile_size: f32,
    pub per_page: usize,
    pub dead_zone_radius: f32,
    pub remove_ring_radius: f32,
}

impl WheelMetrics {
    pub fn new(
        center_x: f32,
        center_y: f32,
        logical_w: f32,
        logical_h: f32,
        inner_radius: u32,
        outer_gap: u32,
        slots_per_page: u32,
    ) -> Self {
        let ir = inner_radius.clamp(76, 160) as f32;
        let og = outer_gap.clamp(26, 96) as f32;
        let per_page = slots_per_page.clamp(6, 16) as usize;
        let base_tile = if per_page > 13 {
            INNER_TILE_COMPACT
        } else {
            INNER_TILE_BASE
        };
        let scale_k = (ir / 96.0).clamp(0.86, 1.14);
        let tile_size = (base_tile * scale_k).round().clamp(34.0, 46.0);

        let ring_in = (ir - 30.0 * scale_k).clamp(44.0, ir - tile_size * 0.5 - 6.0);
        let ring_out = (ir + 32.0 * scale_k).max(ir + tile_size * 0.5 + 10.0);
        let dead_zone_radius = ring_in;
        let remove_ring_radius = (ring_out + 116.0).min(logical_w.min(logical_h) * 0.475);

        Self {
            center_x,
            center_y,
            logical_w,
            logical_h,
            inner_radius: ir,
            outer_gap: og,
            tile_size,
            per_page,
            dead_zone_radius,
            remove_ring_radius,
        }
    }

    /// 真正镂空圆环（Annulus）的内沿半径（默认 `96 -> 66px`，内孔完全透明透出桌面）。
    #[inline]
    pub fn ring_inner_radius(&self) -> f32 {
        let scale_k = (self.inner_radius / 96.0).clamp(0.86, 1.14);
        (self.inner_radius - 30.0 * scale_k)
            .clamp(44.0, self.inner_radius - self.tile_size * 0.5 - 6.0)
    }

    /// 真正镂空圆环（Annulus）的外沿半径（默认 `96 -> 128px`）。
    #[inline]
    pub fn ring_outer_radius(&self) -> f32 {
        let scale_k = (self.inner_radius / 96.0).clamp(0.86, 1.14);
        (self.inner_radius + 32.0 * scale_k).max(self.inner_radius + self.tile_size * 0.5 + 10.0)
    }

    /// 独立悬浮圆形中枢半径（与镂空内沿留出清晰透明呼吸缝，默认直径 `~54px`）。
    #[inline]
    pub fn hub_radius(&self) -> f32 {
        let gap = (self.ring_inner_radius() * 0.25).clamp(14.0, 20.0);
        let max_r = (self.ring_inner_radius() - gap).max(20.0);
        max_r.clamp(24.0, 31.0)
    }
}

#[inline]
fn wrap_angle_signed(angle: f32) -> f32 {
    let mut a = angle % TAU;
    if a > PI {
        a -= TAU;
    } else if a <= -PI {
        a += TAU;
    }
    a
}

/// 估算紧凑浮岛内一行文字所需的合理宽度（确保 1~2 项紧凑浮岛既轻盈小巧又不轻易截断名称）。
fn estimate_compact_row_width(label: &str) -> f32 {
    let mut text_w: f32 = 0.0;
    for ch in label.chars() {
        if ch.is_ascii() {
            let wide = ch.is_ascii_uppercase() || matches!(ch, 'w' | 'm' | 'W' | 'M' | '@');
            text_w += if wide { 8.4 } else { 7.0 };
        } else {
            text_w += 12.8;
        }
    }
    // 左侧边距 + 18px 图标 + 间距 + 右侧运行点留白 + 面板左右内边距
    (text_w + 64.0).clamp(144.0, 192.0)
}

/// 计算拖拽排序时各内环槽位的目标让位偏移（单位：槽位步进）。
pub fn compute_drag_shifts(total: usize, dragged_idx: usize, insert_idx: usize) -> Vec<f32> {
    let mut shifts = vec![0.0f32; total];
    if total <= 1 || dragged_idx >= total {
        return shifts;
    }
    let target = insert_idx.min(total - 1);
    if target == dragged_idx {
        return shifts;
    }
    if target > dragged_idx {
        for (i, s) in shifts.iter_mut().enumerate() {
            if i > dragged_idx && i <= target {
                *s = -1.0;
            }
        }
    } else {
        for (i, s) in shifts.iter_mut().enumerate() {
            if i >= target && i < dragged_idx {
                *s = 1.0;
            }
        }
    }
    shifts
}

/// 计算内环连续滚动布局：
/// - `total <= per_page` 时均匀铺满 360°；
/// - `total > per_page` 时按连续浮点偏移 `ring_off` 平滑滑动，缝隙处淡入淡出。
pub fn compute_inner_layout(
    metrics: &WheelMetrics,
    total: usize,
    ring_off: f32,
    slot_shifts: &[f32],
) -> Vec<InnerSlotLayout> {
    if total == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(total.min(metrics.per_page + 3));
    let scrollable = total > metrics.per_page;
    let ring_capacity = if scrollable {
        metrics.per_page as f32
    } else {
        total as f32
    };

    for i in 0..total {
        let shift = slot_shifts.get(i).copied().unwrap_or(0.0);
        let u = if scrollable {
            i as f32 - ring_off + shift
        } else {
            i as f32 + shift
        };

        let edge_alpha = if scrollable {
            if u < -0.85 || u > ring_capacity - 0.15 {
                continue;
            } else if u < 0.0 {
                ((u + 0.85) / 0.85).clamp(0.0, 1.0)
            } else if u > ring_capacity - 1.0 {
                ((ring_capacity - 0.15 - u) / 0.85).clamp(0.0, 1.0)
            } else {
                1.0
            }
        } else {
            1.0
        };

        let angle_rad = -FRAC_PI_2 + (u / ring_capacity) * TAU;
        let cx = metrics.center_x + angle_rad.cos() * metrics.inner_radius;
        let cy = metrics.center_y + angle_rad.sin() * metrics.inner_radius;

        out.push(InnerSlotLayout {
            slot_index: i,
            angle_rad,
            cx,
            cy,
            size: metrics.tile_size,
            edge_alpha,
        });
    }

    out
}

/// 由相对圆心的向量反推在当前连续滚动窗口下对应的插入槽位索引（用于拖放重排）。
pub fn angle_to_inner_insert_index(
    dx: f32,
    dy: f32,
    total: usize,
    per_page: usize,
    ring_off: f32,
) -> usize {
    if total <= 1 {
        return 0;
    }
    let scrollable = total > per_page;
    let cap = if scrollable { per_page } else { total };
    let mut norm = dy.atan2(dx) + FRAC_PI_2;
    if norm < 0.0 {
        norm += TAU;
    }
    let slot_pos = (norm / TAU) * cap as f32;
    let raw_idx = if scrollable {
        (slot_pos + ring_off).round() as isize
    } else {
        (slot_pos.round() as isize) % total as isize
    };
    raw_idx.clamp(0, total as isize - 1) as usize
}

/// 计算单行条目的外接轴对齐半宽与半高（供 DWM 预览窗定位与边界检查复用）。
pub fn capsule_aabb_extents(cap: &OuterCapsuleLayout) -> (f32, f32) {
    let c = cap.angle_rad.cos().abs();
    let s = cap.angle_rad.sin().abs();
    let hw = cap.w * 0.5;
    let hh = cap.h * 0.5;
    (hw * c + hh * s, hw * s + hh * c)
}

fn rect_overlaps_circle(
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    cx: f32,
    cy: f32,
    r: f32,
) -> bool {
    let nx = cx.clamp(left, right);
    let ny = cy.clamp(top, bottom);
    (nx - cx).hypot(ny - cy) < r
}

/// 计算悬浮侧翼光学浮岛（Adaptive Optical Island）及其内部水平行列表布局：
/// - 1~2 项且同类型（无混合窗口+子应用）自动切换为「无顶栏超轻盈紧凑浮岛」，宽 144~192px、高度精炼；
/// - >= 3 项或同时含窗口与子应用时舒展为完整侧翼光学浮岛（宽 222px、带极精简顶栏与 1px 分隔线）；
/// - 侧翼停靠直接对齐主槽位真实纵坐标 `slot_y`，上下停靠直接对齐主槽位真实横坐标 `slot_x`，
///   紧贴圆环外沿（`gap = 8~10px`），彻底消灭“下垂偏位惹邻居”与漫长滑行断触！
pub fn compute_outer_capsules(
    metrics: &WheelMetrics,
    base_angle_rad: f32,
    specs: &[OuterCapsuleSpec],
    outer_page: usize,
) -> OuterArcLayout {
    let ring_out = metrics.ring_outer_radius();
    let gap = (9.0 + (metrics.outer_gap - 40.0).max(0.0) * 0.10).clamp(8.5, 13.0);

    if specs.is_empty() {
        return OuterArcLayout {
            capsules: Vec::new(),
            panel: None,
            orbital: None,
            drilldown: None,
            center_angle_rad: base_angle_rad,
            half_span_rad: 0.0,
            min_radius: ring_out + gap,
            max_radius: ring_out + gap,
            outer_page: 0,
            total_outer_pages: 1,
        };
    }

    let total_pages = (specs.len() + MAX_CAPSULES_PER_OUTER_PAGE - 1) / MAX_CAPSULES_PER_OUTER_PAGE;
    let clamped_page = outer_page.min(total_pages.saturating_sub(1));
    let start = clamped_page * MAX_CAPSULES_PER_OUTER_PAGE;
    let end = (start + MAX_CAPSULES_PER_OUTER_PAGE).min(specs.len());
    let page_specs = &specs[start..end];

    let win_count = page_specs.iter().filter(|s| s.is_window).count();
    let child_count = page_specs.len() - win_count;
    let has_divider = win_count > 0 && child_count > 0;
    let has_footer = total_pages > 1;

    // 自适应紧凑浮岛条件：总项 <= 2 且同类型（无混合窗口+子应用）
    let is_compact = specs.len() <= 2 && !has_divider;

    let panel_w = if is_compact {
        let need_w = page_specs
            .iter()
            .map(|s| estimate_compact_row_width(&s.label))
            .fold(144.0f32, f32::max);
        need_w.min((metrics.logical_w - 28.0).max(144.0))
    } else {
        PANEL_WIDTH_FULL.min((metrics.logical_w - 28.0).max(180.0))
    };

    let header_h = if is_compact { 0.0 } else { PANEL_HEADER_H };
    let pad_top = if is_compact { PANEL_PAD_TOP_COMPACT } else { 0.0 };
    let rows_h = page_specs.len() as f32 * PANEL_ROW_H
        + page_specs.len().saturating_sub(1) as f32 * PANEL_ROW_GAP;
    let divider_extra = if has_divider { PANEL_DIVIDER_H } else { 0.0 };
    let footer_extra = if has_footer { PANEL_FOOTER_H } else { 0.0 };
    let panel_h =
        pad_top + header_h + rows_h + divider_extra + PANEL_PAD_BOTTOM + footer_extra;

    let ux = base_angle_rad.cos();
    let uy = base_angle_rad.sin();
    let slot_x = metrics.center_x + ux * metrics.inner_radius;
    let slot_y = metrics.center_y + uy * metrics.inner_radius;

    // 方位编码：0=右侧翼, 1=左侧翼, 2=正上方, 3=正下方
    let primary_side: u8 = if uy.abs() >= 0.80 {
        if uy < 0.0 { 2 } else { 3 }
    } else if ux >= 0.0 {
        0
    } else {
        1
    };

    let margin = 8.0;
    // 消除 `cos(±PI/2) ≈ -4.37e-8` 等浮点微噪声，避免正 12 点 / 正 6 点降级时受极微小负号影响随机翻边
    let clean_ux = if ux.abs() < 1e-3 { 0.0 } else { ux };
    let clean_uy = if uy.abs() < 1e-3 { 0.0 } else { uy };
    let ring_anchor_x = metrics.center_x + clean_ux * (ring_out + gap);
    let ring_anchor_y = metrics.center_y + clean_uy * (ring_out + gap);

    // 针对给定方位和宽度计算紧贴圆环外沿的候选矩形 `(left, top, width)`
    let place_for_side_with_w = |side: u8, width: f32| -> (f32, f32, f32) {
        match side {
            0 => {
                // 右侧翼：直接对齐主槽位真实纵坐标 slot_y（1:30 Edge 水平直达，不再下垂惹邻居）；
                // 同时利用圆环在 slot_y 处的真实横向弦长紧贴圆弧外沿，缩短斜滑距离。
                let ideal_top = (slot_y - panel_h * 0.5)
                    .clamp(margin, (metrics.logical_h - margin - panel_h).max(margin));
                let ideal_bottom = ideal_top + panel_h;
                let closest_dy = metrics.center_y.clamp(ideal_top, ideal_bottom) - metrics.center_y;
                let chord_half_x = ((ring_out + gap).powi(2) - closest_dy * closest_dy)
                    .max(0.0)
                    .sqrt();
                let left = metrics.center_x + chord_half_x.max(ring_out * 0.52 + gap);
                (left, ideal_top, width)
            }
            1 => {
                let ideal_top = (slot_y - panel_h * 0.5)
                    .clamp(margin, (metrics.logical_h - margin - panel_h).max(margin));
                let ideal_bottom = ideal_top + panel_h;
                let closest_dy = metrics.center_y.clamp(ideal_top, ideal_bottom) - metrics.center_y;
                let chord_half_x = ((ring_out + gap).powi(2) - closest_dy * closest_dy)
                    .max(0.0)
                    .sqrt();
                let left = metrics.center_x - chord_half_x.max(ring_out * 0.52 + gap) - width;
                (left, ideal_top, width)
            }
            2 => {
                let ideal_left = (slot_x - width * 0.5)
                    .clamp(margin, (metrics.logical_w - margin - width).max(margin));
                let ideal_right = ideal_left + width;
                let closest_dx = metrics.center_x.clamp(ideal_left, ideal_right) - metrics.center_x;
                let chord_half_y = ((ring_out + gap).powi(2) - closest_dx * closest_dx)
                    .max(0.0)
                    .sqrt();
                let top = metrics.center_y - chord_half_y.max(ring_out * 0.52 + gap) - panel_h;
                (ideal_left, top, width)
            }
            _ => {
                let ideal_left = (slot_x - width * 0.5)
                    .clamp(margin, (metrics.logical_w - margin - width).max(margin));
                let ideal_right = ideal_left + width;
                let closest_dx = metrics.center_x.clamp(ideal_left, ideal_right) - metrics.center_x;
                let chord_half_y = ((ring_out + gap).powi(2) - closest_dx * closest_dx)
                    .max(0.0)
                    .sqrt();
                let top = metrics.center_y + chord_half_y.max(ring_out * 0.52 + gap);
                (ideal_left, top, width)
            }
        }
    };

    let fits_cleanly = |l: f32, t: f32, w: f32| -> bool {
        let r = l + w;
        let b = t + panel_h;
        l >= margin
            && r <= metrics.logical_w - margin
            && t >= margin
            && b <= metrics.logical_h - margin
            && !rect_overlaps_circle(
                l,
                t,
                r,
                b,
                metrics.center_x,
                metrics.center_y,
                ring_out + 4.0,
            )
    };

    // 1. 优先尝试自然主侧（完整宽度）；
    // 2. 若主侧为左/右翼且紧邻屏幕边缘、放不下完整 222px 但至少有 174px 可用宽度，
    //    自适应温和收窄宽度稳稳留在主槽位正外侧，大幅避免“稍微靠边就乱跳去上下方”！
    let mut chosen: Option<(u8, f32, f32, f32)> = None;
    let first = place_for_side_with_w(primary_side, panel_w);
    if fits_cleanly(first.0, first.1, first.2) {
        chosen = Some((primary_side, first.0, first.1, first.2));
    } else if matches!(primary_side, 0 | 1) {
        let min_w = if is_compact {
            144.0f32.min(panel_w)
        } else {
            PANEL_WIDTH_MIN_SQUEEZE.min(panel_w)
        };
        let avail_w = if primary_side == 0 {
            (metrics.logical_w - margin) - first.0
        } else {
            let right_edge = first.0 + first.2;
            right_edge - margin
        };
        if avail_w >= min_w {
            let squeezed_w = avail_w.floor().clamp(min_w, panel_w);
            let sq = place_for_side_with_w(primary_side, squeezed_w);
            if fits_cleanly(sq.0, sq.1, sq.2) {
                chosen = Some((primary_side, sq.0, sq.1, sq.2));
            }
        }
    }

    // 3. 若主侧确实紧贴屏幕墙放不下，按「离圆环主槽位最近 + 优先相邻侧而非横跨对侧」择优降级，
    //    并保证结果确定、克制、不遮挡圆环。
    if chosen.is_none() {
        let opposite_side = match primary_side {
            0 => 1,
            1 => 0,
            2 => 3,
            _ => 2,
        };
        let right_room = metrics.logical_w - metrics.center_x;
        let left_room = metrics.center_x;
        let prefer_right = right_room + 24.0 >= left_room;
        let fallback_order: [u8; 3] = match primary_side {
            2 => {
                if clean_ux > 0.0 || (clean_ux == 0.0 && prefer_right) {
                    [0, 1, 3]
                } else {
                    [1, 0, 3]
                }
            }
            3 => {
                if clean_ux > 0.0 || (clean_ux == 0.0 && prefer_right) {
                    [0, 1, 2]
                } else {
                    [1, 0, 2]
                }
            }
            0 => if clean_uy <= 0.0 { [2, 3, 1] } else { [3, 2, 1] },
            _ => if clean_uy <= 0.0 { [2, 3, 0] } else { [3, 2, 0] },
        };

        let mut best_score = f32::MAX;
        for &side in &fallback_order {
            let cand = place_for_side_with_w(side, panel_w);
            let valid = if fits_cleanly(cand.0, cand.1, cand.2) {
                Some(cand)
            } else if matches!(side, 0 | 1) {
                let min_w = if is_compact {
                    144.0f32.min(panel_w)
                } else {
                    PANEL_WIDTH_MIN_SQUEEZE.min(panel_w)
                };
                let avail_w = if side == 0 {
                    (metrics.logical_w - margin) - cand.0
                } else {
                    (cand.0 + cand.2) - margin
                };
                if avail_w >= min_w {
                    let sq = place_for_side_with_w(side, avail_w.floor().clamp(min_w, panel_w));
                    fits_cleanly(sq.0, sq.1, sq.2).then_some(sq)
                } else {
                    None
                }
            } else {
                None
            };

            if let Some((cl, ct, cw)) = valid {
                let cr = cl + cw;
                let cb = ct + panel_h;
                let nx = ring_anchor_x.clamp(cl, cr);
                let ny = ring_anchor_y.clamp(ct, cb);
                let dist = (ring_anchor_x - nx).hypot(ring_anchor_y - ny);
                let cross_penalty = if side == opposite_side { 80.0 } else { 0.0 };
                let score = dist + cross_penalty;
                // 相等得分（差值 < 0.5px）时严格保持 fallback_order 先序，保证对称位置确定不抖动
                if score < best_score - 0.5 {
                    best_score = score;
                    chosen = Some((side, cl, ct, cw));
                }
            }
        }
    }

    let (dock_side, raw_left, raw_top, final_panel_w) =
        chosen.unwrap_or((primary_side, first.0, first.1, first.2));

    let left = raw_left.clamp(margin, (metrics.logical_w - margin - final_panel_w).max(margin));
    let top = raw_top.clamp(margin, (metrics.logical_h - margin - panel_h).max(margin));
    let right = left + final_panel_w;
    let bottom = top + panel_h;

    // 沿停靠方位法向的轻盈推展单位向量（原地轻微浮出，绝不斜向歪斜飘动）
    let slide_dir = match dock_side {
        0 => (1.0, 0.0),
        1 => (-1.0, 0.0),
        2 => (0.0, -1.0),
        _ => (0.0, 1.0),
    };

    // 微光导桥起止点：从环带外沿正对主槽位处 -> 浮岛最靠近环带的边线中段
    let bridge_start = (
        metrics.center_x + ux * (ring_out + 1.5),
        metrics.center_y + uy * (ring_out + 1.5),
    );
    let bridge_end = (
        bridge_start.0.clamp(left + 16.0, (right - 16.0).max(left + 16.0)),
        bridge_start.1.clamp(top + 16.0, (bottom - 16.0).max(top + 16.0)),
    );

    // 构建浮岛内每一行的水平条目几何
    let row_w = (final_panel_w - PANEL_PAD_X * 2.0).max(40.0);
    let row_cx = left + final_panel_w * 0.5;
    let mut y_cursor = top + pad_top + header_h;
    let mut divider_y = None;
    let mut capsules = Vec::with_capacity(page_specs.len());

    let mut min_r = f32::MAX;
    let mut max_r = 0.0f32;
    let mut prev_was_win = false;

    for (local_i, spec) in page_specs.iter().enumerate() {
        if has_divider && prev_was_win && !spec.is_window {
            divider_y = Some(y_cursor + PANEL_DIVIDER_H * 0.5 - 0.5);
            y_cursor += PANEL_DIVIDER_H;
        }
        let cy = y_cursor + PANEL_ROW_H * 0.5;
        y_cursor += PANEL_ROW_H + PANEL_ROW_GAP;
        prev_was_win = spec.is_window;

        let dx = row_cx - metrics.center_x;
        let dy = cy - metrics.center_y;
        let radius = dx.hypot(dy);
        let theta = dy.atan2(dx);
        min_r = min_r.min(radius);
        max_r = max_r.max(radius);

        capsules.push(OuterCapsuleLayout {
            index: start + local_i,
            ring_layer: 0,
            radius,
            theta_rad: theta,
            angle_rad: 0.0,
            cx: row_cx,
            cy,
            w: row_w,
            h: PANEL_ROW_H,
        });
    }

    let panel_cx = (left + right) * 0.5;
    let panel_cy = (top + bottom) * 0.5;
    let center_angle = (panel_cy - metrics.center_y).atan2(panel_cx - metrics.center_x);
    let panel_corners = [(left, top), (right, top), (left, bottom), (right, bottom)];
    let mut half_span = 0.25f32;
    for (px, py) in panel_corners {
        let a = (py - metrics.center_y).atan2(px - metrics.center_x);
        half_span = half_span.max(wrap_angle_signed(a - center_angle).abs());
    }

    OuterArcLayout {
        capsules,
        panel: Some(OuterPanelRect {
            left,
            top,
            right,
            bottom,
            is_compact,
            header_height: header_h,
            divider_y,
            anchor_angle_rad: base_angle_rad,
            bridge_start,
            bridge_end,
            slide_dir,
            dock_side,
        }),
        orbital: None,
        drilldown: None,
        center_angle_rad: center_angle,
        half_span_rad: half_span.min(PI * 0.75),
        min_radius: if min_r < f32::MAX { min_r } else { ring_out + gap },
        max_radius: if max_r > 0.0 {
            max_r
        } else {
            ring_out + gap + final_panel_w
        },
        outer_page: clamped_page,
        total_outer_pages: total_pages,
    }
}

/// 计算退场钻入式（Drilldown Arc）二级弧形气泡布局：
/// - 依据画布左右剩余空间自动决定向右或向左优雅扇形展开（保证 100% 不出屏幕边界）；
/// - 内侧紧邻主图标锚点放置 `← 返回` 玻璃胶囊；
/// - 外侧以主图标锚点为圆心，沿柔和大圆弧排开圆形图标气泡 + 水平文字标签胶囊。
pub fn compute_drilldown_arc(
    metrics: &WheelMetrics,
    base_angle_rad: f32,
    specs: &[OuterCapsuleSpec],
    outer_page: usize,
) -> OuterArcLayout {
    if specs.is_empty() {
        return OuterArcLayout {
            capsules: Vec::new(),
            panel: None,
            orbital: None,
            drilldown: None,
            center_angle_rad: base_angle_rad,
            half_span_rad: 0.0,
            min_radius: 60.0,
            max_radius: 160.0,
            outer_page: 0,
            total_outer_pages: 1,
        };
    }

    let total_pages = (specs.len() + MAX_CAPSULES_PER_OUTER_PAGE - 1) / MAX_CAPSULES_PER_OUTER_PAGE;
    let clamped_page = outer_page.min(total_pages.saturating_sub(1));
    let start = clamped_page * MAX_CAPSULES_PER_OUTER_PAGE;
    let end = (start + MAX_CAPSULES_PER_OUTER_PAGE).min(specs.len());
    let page_specs = &specs[start..end];
    let n = page_specs.len();

    let margin = 14.0f32;
    let anchor_r = 25.0f32;
    let back_w = 64.0f32;
    let back_h = 30.0f32;
    let back_gap = 10.0f32;
    let bubble_r = 18.0f32;
    let label_gap = 9.0f32;
    let label_w = 158.0f32;
    let label_h = 34.0f32;
    let row_step = if n >= 6 { 42.0f32 } else { 44.0f32 };
    let arc_r = if n >= 6 { 118.0f32 } else { 108.0f32 };

    // 优先向画布更宽的一侧展开；空间接近时默认向右展开（符合中文左->右阅读习惯）
    let right_room = metrics.logical_w - metrics.center_x;
    let left_room = metrics.center_x;
    let expand_right = right_room + 30.0 >= left_room;

    let need_outer = arc_r + bubble_r + label_gap + label_w + margin;
    let need_inner = anchor_r + back_gap + back_w + margin;

    let anchor_cx = if expand_right {
        (metrics.center_x - 36.0).clamp(
            need_inner.min(metrics.logical_w * 0.45),
            (metrics.logical_w - need_outer).max(need_inner.min(metrics.logical_w * 0.45)),
        )
    } else {
        (metrics.center_x + 36.0).clamp(
            need_outer.min(metrics.logical_w * 0.55),
            (metrics.logical_w - need_inner).max(need_outer.min(metrics.logical_w * 0.55)),
        )
    };

    let half_span_y = ((n.saturating_sub(1) as f32) * row_step * 0.5) + bubble_r + margin;
    let anchor_cy = metrics.center_y.clamp(
        half_span_y.min(metrics.logical_h * 0.5),
        (metrics.logical_h - half_span_y).max(half_span_y.min(metrics.logical_h * 0.5)),
    );

    let back_rect = if expand_right {
        let br = anchor_cx - anchor_r - back_gap;
        (br - back_w, anchor_cy - back_h * 0.5, br, anchor_cy + back_h * 0.5)
    } else {
        let bl = anchor_cx + anchor_r + back_gap;
        (bl, anchor_cy - back_h * 0.5, bl + back_w, anchor_cy + back_h * 0.5)
    };

    let mut bubbles = Vec::with_capacity(n);
    let mut capsules = Vec::with_capacity(n);

    for (local_i, _spec) in page_specs.iter().enumerate() {
        let offset_i = local_i as f32 - (n as f32 - 1.0) * 0.5;
        let cy = anchor_cy + offset_i * row_step;
        let dy = cy - anchor_cy;
        // 顺着主锚点外侧的柔和圆弧偏移，靠近上下两端的气泡自然微向内收弧
        let arc_dx = (arc_r * arc_r - dy * dy * 0.62).max(66.0 * 66.0).sqrt();

        let (bubble_cx, label_left, label_right, hit_left, hit_right) = if expand_right {
            let bcx = anchor_cx + arc_dx;
            let ll = bcx + bubble_r + label_gap;
            let lr = (ll + label_w).min(metrics.logical_w - margin);
            (bcx, ll, lr, bcx - bubble_r, lr)
        } else {
            let bcx = anchor_cx - arc_dx;
            let lr = bcx - bubble_r - label_gap;
            let ll = (lr - label_w).max(margin);
            (bcx, ll, lr, ll, bcx + bubble_r)
        };

        let label_top = cy - label_h * 0.5;
        let label_bottom = cy + label_h * 0.5;
        let hit_top = cy - bubble_r.max(label_h * 0.5);
        let hit_bottom = cy + bubble_r.max(label_h * 0.5);

        bubbles.push(DrilldownBubbleLayout {
            index: start + local_i,
            bubble_cx,
            bubble_cy: cy,
            bubble_r,
            label_left,
            label_top,
            label_right,
            label_bottom,
            hit_left,
            hit_top,
            hit_right,
            hit_bottom,
        });

        let w = (hit_right - hit_left).max(40.0);
        let h = (hit_bottom - hit_top).max(32.0);
        let cx = (hit_left + hit_right) * 0.5;
        capsules.push(OuterCapsuleLayout {
            index: start + local_i,
            ring_layer: 0,
            radius: (cx - anchor_cx).hypot(cy - anchor_cy),
            theta_rad: (cy - anchor_cy).atan2(cx - anchor_cx),
            angle_rad: 0.0,
            cx,
            cy,
            w,
            h,
        });
    }

    OuterArcLayout {
        capsules,
        panel: None,
        orbital: None,
        drilldown: Some(DrilldownArcLayout {
            anchor_cx,
            anchor_cy,
            anchor_r,
            back_rect,
            expand_right,
            bubbles,
        }),
        center_angle_rad: if expand_right { 0.0 } else { PI },
        half_span_rad: 1.0,
        min_radius: arc_r - bubble_r,
        max_radius: arc_r + bubble_r + label_gap + label_w,
        outer_page: clamped_page,
        total_outer_pages: total_pages,
    }
}

/// 估算同心外环单段弯曲扇环切片的目标弧长（`66..=148px`，含图标/状态点 + 间距 + 标签宽 + 两端圆角内边距）。
fn estimate_orbital_sector_arc_px(spec: &OuterCapsuleSpec) -> f32 {
    if let Some(ov) = spec.width_override {
        return ov.clamp(ORBITAL_SECTOR_MIN_ARC_PX, ORBITAL_SECTOR_MAX_ARC_PX);
    }
    let mut text_w: f32 = 0.0;
    for ch in spec.label.chars() {
        if ch.is_ascii() {
            let wide = ch.is_ascii_uppercase() || matches!(ch, 'w' | 'm' | 'W' | 'M' | '@');
            text_w += if wide { 8.0 } else { 6.6 };
        } else {
            text_w += 11.8;
        }
    }
    // 子应用：18px 图标 + 5px 间距 + 22px 左右内边距；窗口：6px 状态点 + 6px 间距 + 22px 内边距
    let chrome = if spec.is_window { 34.0 } else { 45.0 };
    (text_w + chrome).clamp(ORBITAL_SECTOR_MIN_ARC_PX, ORBITAL_SECTOR_MAX_ARC_PX)
}

/// 计算一段扇环切片 `(r_in..=r_out, start_angle..=end_angle)` 的精确轴对齐外接矩形。
fn sector_aabb(
    cx: f32,
    cy: f32,
    r_in: f32,
    r_out: f32,
    start_angle: f32,
    end_angle: f32,
) -> (f32, f32, f32, f32) {
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;

    let mut include_pt = |r: f32, a: f32| {
        let px = cx + a.cos() * r;
        let py = cy + a.sin() * r;
        min_x = min_x.min(px);
        max_x = max_x.max(px);
        min_y = min_y.min(py);
        max_y = max_y.max(py);
    };

    for &a in &[start_angle, end_angle, 0.5 * (start_angle + end_angle)] {
        include_pt(r_in, a);
        include_pt(r_out, a);
    }
    // 精确包含落在 [start_angle, end_angle] 内的全部四象限坐标轴极值点（不限角度圈数）
    let k_start = (start_angle / FRAC_PI_2).ceil() as i32;
    let k_end = (end_angle / FRAC_PI_2).floor() as i32;
    for k in k_start..=k_end {
        let axis_a = (k as f32) * FRAC_PI_2;
        if axis_a >= start_angle && axis_a <= end_angle {
            include_pt(r_in, axis_a);
            include_pt(r_out, axis_a);
        }
    }
    (min_x, min_y, max_x, max_y)
}

/// 计算同心外环（OrbitalArc）二级菜单布局（紧贴主圆环外沿的弯曲同心圆弧扇环切片）：
/// - 内径 `r_in = ring_outer_radius + 4.5`，外径 `r_out = r_in + 30.0`（环厚 `30px`）；
/// - 按标签视觉宽度自适应目标弧长（`66..=148px`），相邻切片留固定弧缝（`3.5px / r_mid`）；
/// - 单页最多 `MAX_CAPSULES_PER_OUTER_PAGE`（7）项，总跨度上限 `295°`，超限时等比微收；
/// - 围绕 `base_angle_rad` 对称展开；若贴近画布边缘则沿圆环滑入最近合法弧段，保证永不越界、互不重叠；
/// - 同步填充兼容用的 `OuterCapsuleLayout`（位于切片弧中点）与精准外接 `bounds`。
pub fn compute_orbital_arc(
    metrics: &WheelMetrics,
    base_angle_rad: f32,
    specs: &[OuterCapsuleSpec],
    outer_page: usize,
) -> OuterArcLayout {
    let ring_out = metrics.ring_outer_radius();
    let r_in = ring_out + ORBITAL_RING_GAP;
    let r_out = r_in + ORBITAL_RING_THICKNESS;
    let r_mid = (r_in + r_out) * 0.5;

    if specs.is_empty() {
        return OuterArcLayout {
            capsules: Vec::new(),
            panel: None,
            orbital: None,
            drilldown: None,
            center_angle_rad: base_angle_rad,
            half_span_rad: 0.0,
            min_radius: r_in,
            max_radius: r_out,
            outer_page: 0,
            total_outer_pages: 1,
        };
    }

    let total_pages = (specs.len() + MAX_CAPSULES_PER_OUTER_PAGE - 1) / MAX_CAPSULES_PER_OUTER_PAGE;
    let clamped_page = outer_page.min(total_pages.saturating_sub(1));
    let start = clamped_page * MAX_CAPSULES_PER_OUTER_PAGE;
    let end = (start + MAX_CAPSULES_PER_OUTER_PAGE).min(specs.len());
    let page_specs = &specs[start..end];
    let n = page_specs.len();

    let mut gap_rad = ORBITAL_SECTOR_GAP_PX / r_mid.max(40.0);
    let mut spans: Vec<f32> = page_specs
        .iter()
        .map(|s| estimate_orbital_sector_arc_px(s) / r_mid.max(40.0))
        .collect();

    let mut gaps_total = (n.saturating_sub(1) as f32) * gap_rad;
    let mut spans_sum: f32 = spans.iter().sum();
    if spans_sum + gaps_total > ORBITAL_MAX_TOTAL_SPAN_RAD {
        let avail = (ORBITAL_MAX_TOTAL_SPAN_RAD - gaps_total).max(0.24 * n as f32);
        let k = (avail / spans_sum.max(1e-4)).clamp(0.2, 1.0);
        for s in &mut spans {
            *s *= k;
        }
        spans_sum = spans.iter().sum();
    }

    let mut total_span = spans_sum + gaps_total;
    let margin = 6.0f32;

    // 计算角度区间 [a0, a1] 上外弧超出画布安全边界的最大像素量
    let arc_overflow = |a0: f32, a1: f32| -> f32 {
        let mut max_ov = 0.0f32;
        let check = |a: f32, ov: &mut f32| {
            let px = metrics.center_x + a.cos() * r_out;
            let py = metrics.center_y + a.sin() * r_out;
            *ov = ov
                .max(margin - px)
                .max(px - (metrics.logical_w - margin))
                .max(margin - py)
                .max(py - (metrics.logical_h - margin));
        };
        let samples = 24usize;
        for s in 0..=samples {
            let a = a0 + (a1 - a0) * (s as f32 / samples as f32);
            check(a, &mut max_ov);
        }
        let k_start = (a0 / FRAC_PI_2).ceil() as i32;
        let k_end = (a1 / FRAC_PI_2).floor() as i32;
        for k in k_start..=k_end {
            let axis_a = (k as f32) * FRAC_PI_2;
            if axis_a >= a0 && axis_a <= a1 {
                check(axis_a, &mut max_ov);
            }
        }
        max_ov
    };

    // 1. 优先严格围绕 base_angle_rad 对称展开；若贴边溢出则双向寻找最近零溢出中心角
    let half = total_span * 0.5;
    let mut effective_center = base_angle_rad;
    if arc_overflow(base_angle_rad - half, base_angle_rad + half) > 0.5 {
        let mut found_zero = None;
        for step in 1..=90 {
            let delta = (step as f32) * (2.0f32.to_radians());
            for sign in [-1.0f32, 1.0f32] {
                let cand = base_angle_rad + sign * delta;
                if arc_overflow(cand - half, cand + half) <= 0.5 {
                    found_zero = Some(cand);
                    break;
                }
            }
            if found_zero.is_some() {
                break;
            }
        }

        if let Some(c) = found_zero {
            effective_center = c;
        } else {
            // 极端角落呼出：找出圆周上所有零溢出点构成的最长连续合法弧段，按需等比微收弧长
            let mut valid = [false; 360];
            for (deg, slot) in valid.iter_mut().enumerate() {
                let a = (deg as f32).to_radians();
                let px = metrics.center_x + a.cos() * r_out;
                let py = metrics.center_y + a.sin() * r_out;
                *slot = px >= margin
                    && px <= metrics.logical_w - margin
                    && py >= margin
                    && py <= metrics.logical_h - margin;
            }
            let mut best_start = 0usize;
            let mut best_len = 0usize;
            let mut cur_start = 0usize;
            let mut cur_len = 0usize;
            for i in 0..720usize {
                if valid[i % 360] {
                    if cur_len == 0 {
                        cur_start = i;
                    }
                    cur_len += 1;
                    if cur_len > best_len && cur_len <= 360 {
                        best_len = cur_len;
                        best_start = cur_start;
                    }
                } else {
                    cur_len = 0;
                }
            }

            if best_len >= 12 {
                let seg_start = (best_start as f32).to_radians();
                let seg_span = ((best_len - 2) as f32).to_radians().max(0.18);
                let seg_mid = seg_start + seg_span * 0.5;
                // 若总跨度超出该合法开阔弧段，等比微收各段张角（必要时温和压缩弧缝）确保完整落入画布内
                if total_span > seg_span {
                    if n > 1 && gaps_total > seg_span * 0.25 {
                        gap_rad = (seg_span * 0.25 / (n - 1) as f32).max(0.012);
                        gaps_total = (n - 1) as f32 * gap_rad;
                    }
                    let avail = (seg_span - gaps_total).max(0.04 * n as f32);
                    let k = (avail / spans_sum.max(1e-4)).clamp(0.05, 1.0);
                    for s in &mut spans {
                        *s *= k;
                    }
                    spans_sum = spans.iter().sum();
                    total_span = spans_sum + gaps_total;
                }
                // 在合法区间内选取离 base_angle_rad 最近的中心角
                let max_shift = (seg_span - total_span).max(0.0) * 0.5;
                let diff = wrap_angle_signed(base_angle_rad - seg_mid);
                effective_center = seg_mid + diff.clamp(-max_shift, max_shift);
            }
        }
    }

    effective_center = wrap_angle_signed(effective_center);

    // 确定符合自然阅读方向的槽位分配顺序：
    // - 上半弧（含 10:30~12:00~1:30）与右侧翼 3:00：角度递增即从左到右 / 从上到下；
    // - 下半弧（sin > 0.15）与正左方 9:00 附近：角度递减即从左到右 / 从上到下（仍保持每段自身 start_angle < end_angle）。
    let reverse_order = effective_center.sin() > 0.15
        || (effective_center.cos() < -0.75 && effective_center.sin() > -0.35);
    let mut ordered_indices: Vec<usize> = (0..n).collect();
    if reverse_order {
        ordered_indices.reverse();
    }

    let mut sectors = vec![
        OrbitalSectorLayout {
            index: 0,
            start_angle: 0.0,
            end_angle: 0.0,
            mid_angle: 0.0,
            r_in,
            r_out,
            arc_span: 0.0,
        };
        n
    ];

    let mut angle_cursor = effective_center - total_span * 0.5;
    for (pos, &local_i) in ordered_indices.iter().enumerate() {
        let span = spans[local_i];
        let a0 = angle_cursor;
        let a1 = a0 + span;
        let mid = 0.5 * (a0 + a1);
        sectors[local_i] = OrbitalSectorLayout {
            index: start + local_i,
            start_angle: a0,
            end_angle: a1,
            mid_angle: mid,
            r_in,
            r_out,
            arc_span: span,
        };
        angle_cursor = a1 + if pos + 1 < n { gap_rad } else { 0.0 };
    }

    let mut capsules = Vec::with_capacity(n);
    let mut b_left = f32::MAX;
    let mut b_top = f32::MAX;
    let mut b_right = f32::MIN;
    let mut b_bottom = f32::MIN;

    for sec in &sectors {
        let (sl, st, sr, sb) = sector_aabb(
            metrics.center_x,
            metrics.center_y,
            sec.r_in,
            sec.r_out,
            sec.start_angle,
            sec.end_angle,
        );
        b_left = b_left.min(sl);
        b_top = b_top.min(st);
        b_right = b_right.max(sr);
        b_bottom = b_bottom.max(sb);

        let cx = metrics.center_x + sec.mid_angle.cos() * r_mid;
        let cy = metrics.center_y + sec.mid_angle.sin() * r_mid;
        let chord_w = (sec.arc_span * r_mid).clamp(40.0, ORBITAL_SECTOR_MAX_ARC_PX);

        capsules.push(OuterCapsuleLayout {
            index: sec.index,
            ring_layer: 0,
            radius: r_mid,
            theta_rad: sec.mid_angle,
            angle_rad: 0.0,
            cx,
            cy,
            w: chord_w,
            h: ORBITAL_RING_THICKNESS,
        });
    }

    let bounds = (b_left, b_top, b_right, b_bottom);

    // 多页指示锚点：优先放在外环中央极角外侧 (r_out + 15px)，贴边时自动安全钳位
    let ind_r = r_out + 15.0;
    let raw_ind_x = metrics.center_x + effective_center.cos() * ind_r;
    let raw_ind_y = metrics.center_y + effective_center.sin() * ind_r;
    let ind_x = raw_ind_x.clamp(margin + 24.0, (metrics.logical_w - margin - 24.0).max(margin + 24.0));
    let ind_y = raw_ind_y.clamp(margin + 12.0, (metrics.logical_h - margin - 12.0).max(margin + 12.0));

    OuterArcLayout {
        capsules,
        panel: None,
        orbital: Some(OrbitalArcLayout {
            anchor_angle_rad: base_angle_rad,
            center_x: metrics.center_x,
            center_y: metrics.center_y,
            r_in,
            r_out,
            orbit_radius: r_mid,
            sectors,
            bounds,
            page_indicator_pos: (ind_x, ind_y),
        }),
        drilldown: None,
        center_angle_rad: effective_center,
        half_span_rad: (total_span * 0.5).min(PI),
        min_radius: r_in,
        max_radius: r_out,
        outer_page: clamped_page,
        total_outer_pages: total_pages,
    }
}

/// 极坐标精确命中同心外环弯曲扇环切片：
/// - 优先执行零容差极坐标精确命中；
/// - 若落入切片间 `3.5px` 细缝或紧邻边缘且 `pad > 0`，按离 `mid_angle` 最近切片择优命中。
pub fn hit_test_orbital_sector(
    mx: f32,
    my: f32,
    center_x: f32,
    center_y: f32,
    orbital: &OrbitalArcLayout,
    pad: f32,
) -> Option<usize> {
    if orbital.sectors.is_empty() {
        return None;
    }
    let dx = mx - center_x;
    let dy = my - center_y;
    let r = dx.hypot(dy);
    if r < orbital.r_in - pad || r > orbital.r_out + pad || r < 1e-3 {
        return None;
    }
    let theta = dy.atan2(dx);
    for sec in &orbital.sectors {
        let d = wrap_angle_signed(theta - sec.mid_angle).abs();
        if d <= sec.arc_span * 0.5 {
            return Some(sec.index);
        }
    }
    if pad > 0.0 {
        let ang_pad = (pad / orbital.orbit_radius.max(40.0)).min(0.12);
        let mut best: Option<(f32, usize)> = None;
        for sec in &orbital.sectors {
            let d = wrap_angle_signed(theta - sec.mid_angle).abs();
            if d <= sec.arc_span * 0.5 + ang_pad && best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, sec.index));
            }
        }
        return best.map(|(_, idx)| idx);
    }
    None
}

/// 精确条目命中测试（兼容水平浮岛行与任意旋转胶囊）。
pub fn hit_test_capsule(mx: f32, my: f32, cap: &OuterCapsuleLayout, pad: f32) -> bool {
    let dx = mx - cap.cx;
    let dy = my - cap.cy;
    if cap.angle_rad.abs() < 1e-5 {
        return dx.abs() <= cap.w * 0.5 + pad && dy.abs() <= cap.h * 0.5 + pad;
    }
    let c = (-cap.angle_rad).cos();
    let s = (-cap.angle_rad).sin();
    let lx = dx * c - dy * s;
    let ly = dx * s + dy * c;
    lx.abs() <= cap.w * 0.5 + pad && ly.abs() <= cap.h * 0.5 + pad
}

/// 命中二级菜单条目列表（`OrbitalArc` 自动走极坐标扇环精准命中）。
pub fn hit_test_outer_capsules(
    mx: f32,
    my: f32,
    layout: &OuterArcLayout,
    pad: f32,
) -> Option<usize> {
    if let Some(ref orbital) = layout.orbital {
        return hit_test_orbital_sector(
            mx,
            my,
            orbital.center_x,
            orbital.center_y,
            orbital,
            pad,
        );
    }
    layout
        .capsules
        .iter()
        .rev()
        .find(|c| hit_test_capsule(mx, my, c, pad))
        .map(|c| c.index)
}

#[inline]
fn dist_point_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let abx = bx - ax;
    let aby = by - ay;
    let len_sq = abx * abx + aby * aby;
    if len_sq <= 1e-6 {
        return (px - ax).hypot(py - ay);
    }
    let t = (((px - ax) * abx + (py - ay) * aby) / len_sq).clamp(0.0, 1.0);
    let qx = ax + abx * t;
    let qy = ay + aby * t;
    (px - qx).hypot(py - qy)
}

#[inline]
fn point_in_triangle(
    px: f32,
    py: f32,
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    cx: f32,
    cy: f32,
) -> bool {
    let sign = |x1: f32, y1: f32, x2: f32, y2: f32, x3: f32, y3: f32| {
        (x1 - x3) * (y2 - y3) - (x2 - x3) * (y1 - y3)
    };
    let d1 = sign(px, py, ax, ay, bx, by);
    let d2 = sign(px, py, bx, by, cx, cy);
    let d3 = sign(px, py, cx, cy, ax, ay);
    let has_neg = (d1 < 0.0) || (d2 < 0.0) || (d3 < 0.0);
    let has_pos = (d1 > 0.0) || (d2 > 0.0) || (d3 > 0.0);
    !(has_neg && has_pos)
}

/// 判断光标是否位于展开主槽位（或安全走廊起点）与给定包络矩形四角（含 `corridor_pad` 容差）构成的安全三角/凸包内。
pub fn is_in_safe_corridor_rect(
    mx: f32,
    my: f32,
    anchor_x: f32,
    anchor_y: f32,
    bounds: (f32, f32, f32, f32),
    corridor_pad: f32,
) -> bool {
    let (bl, bt, br, bb) = bounds;
    let l = bl - corridor_pad;
    let t = bt - corridor_pad;
    let r = br + corridor_pad;
    let b = bb + corridor_pad;

    if mx >= l && mx <= r && my >= t && my <= b {
        return true;
    }

    let corners = [(l, t), (r, t), (r, b), (l, b)];
    for &(cx, cy) in &corners {
        if dist_point_to_segment(mx, my, anchor_x, anchor_y, cx, cy) <= corridor_pad {
            return true;
        }
    }
    for i in 0..4 {
        let (ax, ay) = corners[i];
        let (bx, by) = corners[(i + 1) % 4];
        if point_in_triangle(mx, my, anchor_x, anchor_y, ax, ay, bx, by) {
            return true;
        }
    }
    false
}

/// 计算点到包络矩形最近点的欧氏距离（点在矩形内返回 `0.0`）。
#[inline]
pub fn distance_to_bounds(mx: f32, my: f32, bounds: (f32, f32, f32, f32)) -> f32 {
    let (l, t, r, b) = bounds;
    let nx = mx.clamp(l, r);
    let ny = my.clamp(t, b);
    (mx - nx).hypot(my - ny)
}

/// 针对当前二级菜单（侧翼浮岛实心面板 / 紧贴同心扇环切片）的精准安全走廊判定：
/// - `SatelliteIsland`：使用面板实心矩形构成安全凸包；
/// - `OrbitalArc`：使用极角扇区 + 径向环带判定，紧贴主环过渡不误灭，同时向内环空白区移动立即解除锁定。
pub fn is_in_outer_safe_corridor(
    mx: f32,
    my: f32,
    anchor_x: f32,
    anchor_y: f32,
    outer_arc: &OuterArcLayout,
    corridor_pad: f32,
) -> bool {
    if let Some(p) = outer_arc.panel {
        return is_in_safe_corridor_rect(
            mx,
            my,
            anchor_x,
            anchor_y,
            (p.left, p.top, p.right, p.bottom),
            corridor_pad,
        );
    }
    if let Some(ref orbital) = outer_arc.orbital {
        if orbital.sectors.is_empty() {
            return false;
        }
        let cx = orbital.center_x;
        let cy = orbital.center_y;
        let dx = mx - cx;
        let dy = my - cy;
        let r = dx.hypot(dy);
        if r < 1e-3 {
            return false;
        }
        let theta = dy.atan2(dx);
        let anchor_r = (anchor_x - cx).hypot(anchor_y - cy);
        let anchor_theta = (anchor_y - cy).atan2(anchor_x - cx);
        let ang_pad = (corridor_pad / orbital.orbit_radius.max(40.0)).min(0.18);

        // 1. 紧贴外环环带（包含主环外沿 4.5px 缝隙、扇环切片与切片间 3.5px 细缝）
        if r >= orbital.r_in - 10.0
            && r <= orbital.r_out + corridor_pad.min(18.0)
            && wrap_angle_signed(theta - outer_arc.center_angle_rad).abs()
                <= outer_arc.half_span_rad + ang_pad
        {
            return true;
        }

        // 2. 从主槽位沿弧外半侧斜滑经过紧邻槽位进入外环扇环时的极角扇区走廊：
        // 限制在锚点 ±68° 邻域内且不吞并内环空白内孔，既保护斜滑过相邻槽位不误切，
        // 又保证向内环其他方位（如 90° 以外槽位）移动时即时响应切槽。
        let max_neighbor_arc = 68.0f32.to_radians();
        if r >= (anchor_r - 12.0).max(orbital.r_in - 56.0)
            && r <= orbital.r_out + corridor_pad.min(14.0)
            && wrap_angle_signed(theta - anchor_theta).abs() <= max_neighbor_arc
        {
            for sec in &orbital.sectors {
                let d_sec = wrap_angle_signed(sec.mid_angle - anchor_theta);
                let d_cur = wrap_angle_signed(theta - anchor_theta);
                let between = if d_sec >= 0.0 {
                    d_cur >= -ang_pad && d_cur <= d_sec + sec.arc_span * 0.5 + ang_pad
                } else {
                    d_cur <= ang_pad && d_cur >= d_sec - sec.arc_span * 0.5 - ang_pad
                };
                if between {
                    return true;
                }
            }
        }
    }
    false
}

/// 计算点到当前二级菜单实际目标（侧翼浮岛面板或同心外环最近一段弯曲扇环）的欧氏距离。
pub fn distance_to_outer_target(mx: f32, my: f32, outer_arc: &OuterArcLayout) -> f32 {
    if let Some(p) = outer_arc.panel {
        return distance_to_bounds(mx, my, (p.left, p.top, p.right, p.bottom));
    }
    if let Some(ref orbital) = outer_arc.orbital {
        if !orbital.sectors.is_empty() {
            let dx = mx - orbital.center_x;
            let dy = my - orbital.center_y;
            let r = dx.hypot(dy);
            let theta = dy.atan2(dx);
            let mut best = f32::MAX;
            for sec in &orbital.sectors {
                let dr = if r < sec.r_in {
                    sec.r_in - r
                } else if r > sec.r_out {
                    r - sec.r_out
                } else {
                    0.0
                };
                let da = (wrap_angle_signed(theta - sec.mid_angle).abs() - sec.arc_span * 0.5)
                    .max(0.0);
                let r_eff = r.clamp(sec.r_in, sec.r_out);
                let arc_dist = da * r_eff;
                best = best.min(dr.hypot(arc_dist));
            }
            return best;
        }
    }
    f32::MAX
}

/// 几何 Hover Bridge 悬停走廊判定：覆盖主槽位中心与悬浮光学浮岛或同心外环胶囊群之间的宽容凸包，斜滑进入零闪烁断触。
pub fn is_in_hover_bridge(
    mx: f32,
    my: f32,
    metrics: &WheelMetrics,
    parent_angle_rad: f32,
    outer_arc: &OuterArcLayout,
) -> bool {
    if outer_arc.hover_bounds().is_none() || outer_arc.capsules.is_empty() {
        return false;
    }

    let px = metrics.center_x + parent_angle_rad.cos() * metrics.inner_radius;
    let py = metrics.center_y + parent_angle_rad.sin() * metrics.inner_radius;
    if (mx - px).hypot(my - py) <= metrics.tile_size * 0.65 {
        return true;
    }

    is_in_outer_safe_corridor(mx, my, px, py, outer_arc, 24.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_metrics() -> WheelMetrics {
        WheelMetrics::new(380.0, 380.0, 760.0, 760.0, 96, 40, 12)
    }

    #[test]
    fn hollow_ring_has_clear_transparent_annulus_and_floating_hub_gap() {
        let m = sample_metrics();
        let r_in = m.ring_inner_radius();
        let r_out = m.ring_outer_radius();
        let hub_r = m.hub_radius();
        assert!((r_in - 66.0).abs() <= 2.0, "expected r_in ~66, got {r_in}");
        assert!((r_out - 128.0).abs() <= 2.0, "expected r_out ~128, got {r_out}");
        let breathing_gap = r_in - hub_r;
        assert!(
            (14.0..=42.0).contains(&breathing_gap),
            "expected transparent breathing gap >= 14px, got {breathing_gap}"
        );
    }

    #[test]
    fn adaptive_island_uses_compact_headerless_mode_for_1_or_2_uniform_items() {
        let m = sample_metrics();
        // 2 个纯子应用 -> 无顶栏紧凑浮岛
        let two_children = vec![
            OuterCapsuleSpec {
                key: "k1".to_string(),
                label: "Kazumi".to_string(),
                is_window: false,
                width_override: None,
            },
            OuterCapsuleSpec {
                key: "k2".to_string(),
                label: "Sunshine".to_string(),
                is_window: false,
                width_override: None,
            },
        ];
        let compact_arc = compute_outer_capsules(&m, FRAC_PI_2, &two_children, 0);
        let compact_panel = compact_arc.panel.expect("compact panel must exist");
        assert!(compact_panel.is_compact, "2 uniform items must enter compact mode");
        assert_eq!(compact_panel.header_height, 0.0);
        assert!(compact_panel.right - compact_panel.left < PANEL_WIDTH_FULL);

        // 混合 1 窗 + 1 子应用 -> 完整浮岛（带顶栏 + 分隔线）
        let mixed = vec![
            OuterCapsuleSpec {
                key: "w1".to_string(),
                label: "Edge Window".to_string(),
                is_window: true,
                width_override: None,
            },
            OuterCapsuleSpec {
                key: "c1".to_string(),
                label: "Google Chrome".to_string(),
                is_window: false,
                width_override: None,
            },
        ];
        let mixed_arc = compute_outer_capsules(&m, -0.7, &mixed, 0);
        let mixed_panel = mixed_arc.panel.expect("mixed panel must exist");
        assert!(!mixed_panel.is_compact, "mixed window+child should use full island");
        assert!(mixed_panel.header_height > 0.0);
        assert!(mixed_panel.divider_y.is_some());
    }

    #[test]
    fn satellite_panel_never_overlaps_hollow_ring_and_stays_in_bounds() {
        let m = sample_metrics();
        let specs: Vec<OuterCapsuleSpec> = vec![
            ("WorkBuddy - 主窗口", true),
            ("DeepSeek Harness", false),
            ("ChatGPT", false),
            ("JetBrains Toolbox", false),
            ("ZCode", false),
            ("豆包", false),
            ("Antigravity", false),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (label, is_win))| OuterCapsuleSpec {
            key: format!("k-{i}"),
            label: label.to_string(),
            is_window: is_win,
            width_override: None,
        })
        .collect();

        let ring_out = m.ring_outer_radius();
        for base_deg in [-90.0f32, -30.0, 0.0, 45.0, 90.0, 150.0, 180.0] {
            let arc = compute_outer_capsules(&m, base_deg.to_radians(), &specs, 0);
            assert_eq!(arc.capsules.len(), specs.len());
            let panel = arc.panel.expect("satellite panel must exist");
            assert!(!panel.is_compact);
            assert!(panel.divider_y.is_some());
            assert!(panel.left >= 7.5 && panel.right <= m.logical_w - 7.5);
            assert!(panel.top >= 7.5 && panel.bottom <= m.logical_h - 7.5);
            assert!(
                !rect_overlaps_circle(
                    panel.left,
                    panel.top,
                    panel.right,
                    panel.bottom,
                    m.center_x,
                    m.center_y,
                    ring_out + 4.0
                ),
                "panel overlapped ring at base={base_deg}°"
            );
            for pair in arc.capsules.windows(2) {
                assert!(pair[0].angle_rad.abs() < 1e-5);
                assert!(pair[1].cy - pair[0].cy >= PANEL_ROW_H);
            }
        }
    }

    #[test]
    fn panel_row_hit_test_and_hover_bridge_are_accurate() {
        let m = sample_metrics();
        let specs = vec![
            OuterCapsuleSpec {
                key: "a".to_string(),
                label: "Child A".to_string(),
                is_window: false,
                width_override: None,
            },
            OuterCapsuleSpec {
                key: "b".to_string(),
                label: "Child B".to_string(),
                is_window: false,
                width_override: None,
            },
        ];
        let arc = compute_outer_capsules(&m, -FRAC_PI_2, &specs, 0);
        let c0 = &arc.capsules[0];
        assert!(hit_test_capsule(c0.cx, c0.cy, c0, 0.0));
        assert_eq!(hit_test_outer_capsules(c0.cx, c0.cy, &arc, 0.0), Some(0));

        let panel = arc.panel.unwrap();
        let gap_y = (panel.bottom + (m.center_y - m.inner_radius)) * 0.5;
        assert!(is_in_hover_bridge(m.center_x, gap_y, &m, -FRAC_PI_2, &arc));
        assert!(!is_in_hover_bridge(
            m.center_x,
            m.center_y + m.inner_radius + 40.0,
            &m,
            -FRAC_PI_2,
            &arc
        ));
    }

    #[test]
    fn dense_panel_items_paginate_cleanly() {
        let m = sample_metrics();
        let specs: Vec<OuterCapsuleSpec> = (0..11)
            .map(|i| OuterCapsuleSpec {
                key: format!("c-{i}"),
                label: format!("Application Item {i}"),
                is_window: false,
                width_override: None,
            })
            .collect();
        let p0 = compute_outer_capsules(&m, 0.0, &specs, 0);
        assert_eq!(p0.total_outer_pages, 2);
        assert_eq!(p0.capsules.len(), MAX_CAPSULES_PER_OUTER_PAGE);
        let p1 = compute_outer_capsules(&m, 0.0, &specs, 1);
        assert_eq!(p1.outer_page, 1);
        assert_eq!(p1.capsules.len(), 11 - MAX_CAPSULES_PER_OUTER_PAGE);
    }

    #[test]
    fn inner_scroll_layout_fades_edges_and_drag_shifts_make_gap() {
        let m = sample_metrics();
        let no_shift = vec![0.0; 15];
        let layout = compute_inner_layout(&m, 15, 0.5, &no_shift);
        assert!(layout.iter().any(|s| s.edge_alpha > 0.0 && s.edge_alpha < 1.0));
        assert!(layout.iter().all(|s| s.edge_alpha >= 0.0 && s.edge_alpha <= 1.0));

        let shifts = compute_drag_shifts(6, 1, 4);
        assert_eq!(shifts, vec![0.0, 0.0, -1.0, -1.0, -1.0, 0.0]);
        let shifts_back = compute_drag_shifts(6, 4, 1);
        assert_eq!(shifts_back, vec![0.0, 1.0, 1.0, 1.0, 0.0, 0.0]);
    }

    #[test]
    fn near_left_edge_squeezes_panel_to_stay_on_left_instead_of_jumping_away() {
        // 模拟轮盘偏左呼出：center_x = 336，左边扣除 ring_out(128)+gap(9)+margin(8) 仅剩 191px（小于 222px 但 >= 174px）
        // 应自适应微缩宽度稳稳留在 9 点钟正左侧，绝不跳去 6 点下方！
        let m = WheelMetrics::new(336.0, 380.0, 780.0, 780.0, 96, 40, 12);
        let specs = vec![
            OuterCapsuleSpec {
                key: "w1".to_string(),
                label: "QQ".to_string(),
                is_window: true,
                width_override: None,
            },
            OuterCapsuleSpec {
                key: "w2".to_string(),
                label: "设置".to_string(),
                is_window: true,
                width_override: None,
            },
            OuterCapsuleSpec {
                key: "c1".to_string(),
                label: "Oopz".to_string(),
                is_window: false,
                width_override: None,
            },
            OuterCapsuleSpec {
                key: "c2".to_string(),
                label: "微信".to_string(),
                is_window: false,
                width_override: None,
            },
        ];
        let arc = compute_outer_capsules(&m, PI, &specs, 0);
        let panel = arc.panel.expect("panel must exist");
        assert_eq!(panel.dock_side, 1, "9 o'clock panel with 191px left room should stay docked on left");
        assert!(panel.right < m.center_x - m.ring_outer_radius());
        assert!(panel.left >= 7.5);
        let w = panel.right - panel.left;
        assert!(w >= PANEL_WIDTH_MIN_SQUEEZE && w < PANEL_WIDTH_FULL);
    }

    #[test]
    fn orbital_arc_eight_directions_1_to_7_items_have_no_overlap_and_polar_hit_is_exact() {
        let m = sample_metrics();
        let ring_out = m.ring_outer_radius();
        let labels = [
            "WorkBuddy 主窗口",
            "DeepSeek",
            "ChatGPT",
            "JetBrains Toolbox",
            "ZCode",
            "豆包",
            "Antigravity",
        ];

        for deg in [-90.0f32, -45.0, 0.0, 45.0, 90.0, 135.0, 180.0, -135.0] {
            let base = deg.to_radians();
            for count in 1..=MAX_CAPSULES_PER_OUTER_PAGE {
                let specs: Vec<OuterCapsuleSpec> = (0..count)
                    .map(|i| OuterCapsuleSpec {
                        key: format!("orb-{i}"),
                        label: labels[i].to_string(),
                        is_window: i == 0,
                        width_override: None,
                    })
                    .collect();
                let arc = compute_orbital_arc(&m, base, &specs, 0);
                let orb = arc.orbital.as_ref().expect("orbital layout must exist");
                assert!(arc.panel.is_none());
                assert!(arc.drilldown.is_none());
                assert_eq!(arc.capsules.len(), count);
                assert_eq!(orb.sectors.len(), count);
                assert_eq!(arc.total_outer_pages, 1);

                // 紧贴主圆环外沿：r_in = ring_out + 4.5，环厚 30px
                assert!((orb.r_in - (ring_out + ORBITAL_RING_GAP)).abs() < 1e-3);
                assert!((orb.r_out - (orb.r_in + ORBITAL_RING_THICKNESS)).abs() < 1e-3);

                // 按 start_angle 排序后校验相邻扇环角度严格无重叠且保留弧缝
                let mut sorted = orb.sectors.clone();
                sorted.sort_by(|a, b| a.start_angle.total_cmp(&b.start_angle));
                let mut total_span = 0.0f32;
                for (i, sec) in sorted.iter().enumerate() {
                    assert!(sec.end_angle > sec.start_angle);
                    assert!((sec.arc_span - (sec.end_angle - sec.start_angle)).abs() < 1e-4);
                    total_span += sec.arc_span;
                    if i + 1 < sorted.len() {
                        let gap = sorted[i + 1].start_angle - sec.end_angle;
                        assert!(
                            gap > 0.015,
                            "adjacent sectors overlapped or had no gap at deg={deg}, count={count}: gap={gap:.4}"
                        );
                        total_span += gap;
                    }
                }
                assert!(
                    total_span <= ORBITAL_MAX_TOTAL_SPAN_RAD + 1e-3,
                    "total span exceeded 295°: {:.1}°",
                    total_span.to_degrees()
                );

                // 极坐标精准命中：每段扇环弧中点精确命中自身，内环/外环外侧绝不误命中
                for (local_i, sec) in orb.sectors.iter().enumerate() {
                    let cap = &arc.capsules[local_i];
                    assert_eq!(cap.index, sec.index);
                    assert_eq!(
                        hit_test_orbital_sector(cap.cx, cap.cy, m.center_x, m.center_y, orb, 0.0),
                        Some(sec.index)
                    );
                    assert_eq!(hit_test_outer_capsules(cap.cx, cap.cy, &arc, 0.0), Some(sec.index));
                    // 径向落在主圆环内（r_in - 8px）不命中
                    let in_x = m.center_x + sec.mid_angle.cos() * (orb.r_in - 8.0);
                    let in_y = m.center_y + sec.mid_angle.sin() * (orb.r_in - 8.0);
                    assert_eq!(hit_test_outer_capsules(in_x, in_y, &arc, 0.0), None);
                    // 径向落在外环外侧（r_out + 8px）不命中
                    let out_x = m.center_x + sec.mid_angle.cos() * (orb.r_out + 8.0);
                    let out_y = m.center_y + sec.mid_angle.sin() * (orb.r_out + 8.0);
                    assert_eq!(hit_test_outer_capsules(out_x, out_y, &arc, 0.0), None);
                }

                // 精准外接包络在画布内且 Hover Bridge 有效
                let (bl, bt, br, bb) = orb.bounds;
                assert!(
                    bl >= 5.5 && br <= m.logical_w - 5.5 && bt >= 5.5 && bb <= m.logical_h - 5.5,
                    "orbital bounds out of canvas at deg={deg}, count={count}: ({bl:.1}, {bt:.1}, {br:.1}, {bb:.1})"
                );
                let px = m.center_x + base.cos() * m.inner_radius;
                let py = m.center_y + base.sin() * m.inner_radius;
                assert!(is_in_hover_bridge(px, py, &m, base, &arc));
            }
        }

        // 超过 7 项自动分页
        let many: Vec<OuterCapsuleSpec> = (0..11)
            .map(|i| OuterCapsuleSpec {
                key: format!("many-{i}"),
                label: format!("应用项目 {i}"),
                is_window: false,
                width_override: None,
            })
            .collect();
        let p0 = compute_orbital_arc(&m, 0.0, &many, 0);
        assert_eq!(p0.total_outer_pages, 2);
        assert_eq!(p0.capsules.len(), MAX_CAPSULES_PER_OUTER_PAGE);
        let p1 = compute_orbital_arc(&m, 0.0, &many, 1);
        assert_eq!(p1.outer_page, 1);
        assert_eq!(p1.capsules.len(), 4);
    }

    #[test]
    fn orbital_arc_screen_edges_and_corners_never_overflow_or_overlap() {
        let labels = [
            "WorkBuddy 主窗口",
            "DeepSeek",
            "ChatGPT",
            "JetBrains Toolbox",
            "ZCode",
            "豆包",
            "Antigravity",
        ];
        let centers = [
            (160.0f32, 390.0f32),
            (620.0, 390.0),
            (390.0, 160.0),
            (390.0, 620.0),
            (160.0, 160.0),
            (620.0, 160.0),
            (160.0, 620.0),
            (620.0, 620.0),
        ];

        for &(cx, cy) in &centers {
            let m = WheelMetrics::new(cx, cy, 780.0, 780.0, 96, 40, 12);
            for deg in [-90.0f32, -45.0, 0.0, 45.0, 90.0, 135.0, 180.0, -135.0] {
                let base = deg.to_radians();
                for count in [1usize, 4, MAX_CAPSULES_PER_OUTER_PAGE] {
                    let specs: Vec<OuterCapsuleSpec> = (0..count)
                        .map(|i| OuterCapsuleSpec {
                            key: format!("edge-{i}"),
                            label: labels[i].to_string(),
                            is_window: i == 0,
                            width_override: None,
                        })
                        .collect();
                    let arc = compute_orbital_arc(&m, base, &specs, 0);
                    let orb = arc.orbital.as_ref().expect("orbital layout must exist");
                    assert_eq!(orb.sectors.len(), count);
                    let (bl, bt, br, bb) = orb.bounds;
                    assert!(
                        bl >= 4.0 && br <= m.logical_w - 4.0 && bt >= 4.0 && bb <= m.logical_h - 4.0,
                        "edge orbital bounds out of canvas at center=({cx},{cy}), deg={deg}, count={count}: ({bl:.1},{bt:.1},{br:.1},{bb:.1})"
                    );
                    let mut sorted = orb.sectors.clone();
                    sorted.sort_by(|a, b| a.start_angle.total_cmp(&b.start_angle));
                    for pair in sorted.windows(2) {
                        assert!(
                            pair[1].start_angle - pair[0].end_angle > 0.01,
                            "edge sectors overlapped at center=({cx},{cy}), deg={deg}, count={count}"
                        );
                    }
                }
            }
        }

        // 验证 10:30 象限自然顺序：index 0 在左下方、index n-1 在右上方（与文字左->右一致）
        let m = sample_metrics();
        let top_left_specs: Vec<OuterCapsuleSpec> = (0..3)
            .map(|i| OuterCapsuleSpec {
                key: format!("tl-{i}"),
                label: format!("Item {i}"),
                is_window: false,
                width_override: None,
            })
            .collect();
        let tl_arc = compute_orbital_arc(&m, (-135.0f32).to_radians(), &top_left_specs, 0);
        let tl_orb = tl_arc.orbital.as_ref().unwrap();
        assert!(
            tl_orb.sectors[0].mid_angle < tl_orb.sectors[2].mid_angle,
            "10:30 orbital sectors should progress clockwise (left-to-right)"
        );

        // 验证极端紧凑画布角落 7 项仍不越界
        let tight = WheelMetrics::new(145.0, 145.0, 360.0, 360.0, 96, 40, 12);
        let seven: Vec<OuterCapsuleSpec> = (0..MAX_CAPSULES_PER_OUTER_PAGE)
            .map(|i| OuterCapsuleSpec {
                key: format!("tight-{i}"),
                label: format!("超长标题条目名称 {i}"),
                is_window: false,
                width_override: None,
            })
            .collect();
        let tight_arc = compute_orbital_arc(&tight, 45.0f32.to_radians(), &seven, 0);
        let tight_orb = tight_arc.orbital.as_ref().unwrap();
        let (bl, bt, br, bb) = tight_orb.bounds;
        assert!(
            bl >= 4.0 && bt >= 4.0 && br <= tight.logical_w - 4.0 && bb <= tight.logical_h - 4.0,
            "tight corner 7-item orbital arc must stay in canvas: ({bl:.1},{bt:.1},{br:.1},{bb:.1})"
        );

        // 验证大角度圈数下 sector_aabb 仍精确覆盖 5*PI/2 (450°) 坐标轴极值点
        let (_, _, _, big_b) = sector_aabb(
            100.0,
            100.0,
            50.0,
            80.0,
            400.0f32.to_radians(),
            500.0f32.to_radians(),
        );
        assert!(
            (big_b - 180.0).abs() < 0.05,
            "sector_aabb must include 450deg axis extremum (cy + r_out = 180), got {big_b}"
        );
    }
}
