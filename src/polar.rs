use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::f64::consts::{FRAC_PI_2, TAU};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScreenRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ScreenRect {
    pub fn width(&self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(&self) -> i32 {
        (self.bottom - self.top).max(0)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OverlayPlacement {
    pub window_x: i32,
    pub window_y: i32,
    pub window_width_px: i32,
    pub window_height_px: i32,
    pub window_size_logical: f64,
    pub scale_factor: f64,
    pub wheel_center_x: f64,
    pub wheel_center_y: f64,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SlotPolarPosition {
    pub index: usize,
    pub angle_rad: f64,
    pub x: f64,
    pub y: f64,
}

/// 根据轮盘半径与外环展开空间估算透明 overlay 窗口逻辑边长。
/// 为「真正镂空主圆环（外半径约 `inner_radius + 32`）+ 间距 + 约 222px 宽悬浮侧翼玻璃卡 + 外投影」
/// 留足四向展开安全余量（默认 `96 / 40` -> `780px`），既不裁切卡片与投影又大幅降低普通位置撞边换侧概率。
pub fn compute_overlay_size_logical(inner_radius: u32, outer_gap: u32) -> f64 {
    let base_reach = inner_radius as f64 + outer_gap as f64 + 254.0;
    (base_reach * 2.0).clamp(740.0, 960.0)
}

/// 将光标呼出位置映射到所在显示器工作区内，保证整个 overlay 窗口与内环不超出边界。
/// 同时返回轮盘圆心在窗口逻辑坐标系中的偏移（屏幕边缘时尽量贴近光标，同时保住内环安全边距）。
pub fn compute_overlay_placement(
    cursor_x: i32,
    cursor_y: i32,
    work_area: ScreenRect,
    scale_factor: f64,
    overlay_size_logical: f64,
    inner_safe_margin_logical: f64,
) -> OverlayPlacement {
    let scale = if scale_factor.is_finite() && scale_factor > 0.25 {
        scale_factor
    } else {
        1.0
    };

    let work_w = work_area.width().max(1);
    let work_h = work_area.height().max(1);

    let desired_px = (overlay_size_logical * scale).round() as i32;
    let win_w = desired_px.min(work_w).max(1);
    let win_h = desired_px.min(work_h).max(1);

    let ideal_x = cursor_x - win_w / 2;
    let ideal_y = cursor_y - win_h / 2;

    let max_x = work_area.right - win_w;
    let max_y = work_area.bottom - win_h;

    let window_x = if max_x >= work_area.left {
        ideal_x.clamp(work_area.left, max_x)
    } else {
        work_area.left
    };

    let window_y = if max_y >= work_area.top {
        ideal_y.clamp(work_area.top, max_y)
    } else {
        work_area.top
    };

    let logical_w = win_w as f64 / scale;
    let logical_h = win_h as f64 / scale;

    let raw_cx = (cursor_x - window_x) as f64 / scale;
    let raw_cy = (cursor_y - window_y) as f64 / scale;

    let safe_x = inner_safe_margin_logical.min(logical_w / 2.0).max(0.0);
    let safe_y = inner_safe_margin_logical.min(logical_h / 2.0).max(0.0);

    let wheel_center_x = raw_cx.clamp(safe_x, (logical_w - safe_x).max(safe_x));
    let wheel_center_y = raw_cy.clamp(safe_y, (logical_h - safe_y).max(safe_y));

    OverlayPlacement {
        window_x,
        window_y,
        window_width_px: win_w,
        window_height_px: win_h,
        window_size_logical: logical_w.min(logical_h),
        scale_factor: scale,
        wheel_center_x,
        wheel_center_y,
    }
}

/// 计算单页内环槽位的极坐标（从正上方 12 点钟方向顺时针排布）。
#[cfg(test)]
pub fn slot_polar_position(index: usize, count: usize, radius: f64) -> SlotPolarPosition {
    let total = count.max(1) as f64;
    let angle_rad = -FRAC_PI_2 + (index as f64 / total) * TAU;
    SlotPolarPosition {
        index,
        angle_rad,
        x: angle_rad.cos() * radius,
        y: angle_rad.sin() * radius,
    }
}

/// 根据相对圆心的偏移量反算命中的内环槽位索引（用于 hold 松开命中兜底）。
#[cfg(test)]
pub fn hit_test_inner_slot(
    dx: f64,
    dy: f64,
    count: usize,
    inner_radius: f64,
    dead_zone: f64,
    outer_limit: f64,
) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let dist = dx.hypot(dy);
    if dist < dead_zone || dist > outer_limit {
        return None;
    }

    // 角度归一化到 [0, TAU)，起点为正上方 -PI/2。
    let mut angle = dy.atan2(dx) + FRAC_PI_2;
    if angle < 0.0 {
        angle += TAU;
    }
    let step = TAU / count as f64;
    let idx = ((angle + step * 0.5) / step).floor() as usize % count;

    // 防止 radius 为 0 时误用，确保仅在有效区间返回
    if inner_radius <= 0.0 {
        return None;
    }
    Some(idx)
}

/// 计算原生 DWM 预览浮窗在目标显示器工作区内的推荐位置（避开锚点胶囊）。
pub fn compute_preview_rect(
    anchor: ScreenRect,
    work_area: ScreenRect,
    source_w: u32,
    source_h: u32,
    max_w_px: i32,
    max_h_px: i32,
    gap_px: i32,
    border_px: i32,
) -> ScreenRect {
    let src_w = source_w.max(1) as f64;
    let src_h = source_h.max(1) as f64;
    let inner_max_w = (max_w_px - border_px * 2).max(64) as f64;
    let inner_max_h = (max_h_px - border_px * 2).max(48) as f64;

    let ratio = (inner_max_w / src_w).min(inner_max_h / src_h).min(1.0).max(0.05);
    let mut draw_w = (src_w * ratio).round() as i32;
    let mut draw_h = (src_h * ratio).round() as i32;
    if draw_w < 120 && inner_max_w >= 120.0 {
        let upscale = (120.0 / draw_w.max(1) as f64).min(inner_max_h / draw_h.max(1) as f64);
        draw_w = (draw_w as f64 * upscale).round() as i32;
        draw_h = (draw_h as f64 * upscale).round() as i32;
    }

    let total_w = (draw_w + border_px * 2).min(work_area.width().max(1));
    let total_h = (draw_h + border_px * 2).min(work_area.height().max(1));

    let anchor_cx = (anchor.left + anchor.right) / 2;
    let anchor_cy = (anchor.top + anchor.bottom) / 2;
    let work_cx = (work_area.left + work_area.right) / 2;

    // 优先放在胶囊水平外侧（胶囊偏右放右侧，偏左放左侧）；放不下则翻转另一侧。
    let right_x = anchor.right + gap_px;
    let left_x = anchor.left - gap_px - total_w;

    let x = if anchor_cx >= work_cx {
        if right_x + total_w <= work_area.right {
            right_x
        } else if left_x >= work_area.left {
            left_x
        } else {
            (anchor_cx - total_w / 2).clamp(work_area.left, (work_area.right - total_w).max(work_area.left))
        }
    } else if left_x >= work_area.left {
        left_x
    } else if right_x + total_w <= work_area.right {
        right_x
    } else {
        (anchor_cx - total_w / 2).clamp(work_area.left, (work_area.right - total_w).max(work_area.left))
    };

    let y = (anchor_cy - total_h / 2)
        .clamp(work_area.top, (work_area.bottom - total_h).max(work_area.top));

    ScreenRect {
        left: x,
        top: y,
        right: x + total_w,
        bottom: y + total_h,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_centers_on_cursor_in_middle_of_screen() {
        let work = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let p = compute_overlay_placement(960, 520, work, 1.0, 680.0, 180.0);
        assert_eq!(p.window_x, 620);
        assert_eq!(p.window_y, 180);
        assert!((p.wheel_center_x - 340.0).abs() < 0.01);
        assert!((p.wheel_center_y - 340.0).abs() < 0.01);
    }

    #[test]
    fn placement_clamps_top_left_corner_with_dpi_scale() {
        let work = ScreenRect {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1380,
        };
        let p = compute_overlay_placement(20, 20, work, 1.5, 640.0, 170.0);
        assert_eq!(p.window_x, 0);
        assert_eq!(p.window_y, 0);
        assert_eq!(p.window_width_px, 960);
        assert_eq!(p.window_height_px, 960);
        // 轮盘圆心应被钳位至安全边距内，不裁切左侧/上侧槽位
        assert!((p.wheel_center_x - 170.0).abs() < 0.01);
        assert!((p.wheel_center_y - 170.0).abs() < 0.01);
    }

    #[test]
    fn placement_supports_negative_coords_secondary_monitor() {
        let work = ScreenRect {
            left: -1920,
            top: -120,
            right: 0,
            bottom: 960,
        };
        let p = compute_overlay_placement(-50, 900, work, 1.25, 600.0, 160.0);
        assert!(p.window_x >= work.left);
        assert!(p.window_x + p.window_width_px <= work.right);
        assert!(p.window_y >= work.top);
        assert!(p.window_y + p.window_height_px <= work.bottom);
    }

    #[test]
    fn slot_polar_starts_at_top_and_goes_clockwise() {
        let s0 = slot_polar_position(0, 12, 100.0);
        let s3 = slot_polar_position(3, 12, 100.0);
        let s6 = slot_polar_position(6, 12, 100.0);
        let s9 = slot_polar_position(9, 12, 100.0);

        assert!(s0.x.abs() < 1e-6 && (s0.y + 100.0).abs() < 1e-6);
        assert!((s3.x - 100.0).abs() < 1e-6 && s3.y.abs() < 1e-6);
        assert!(s6.x.abs() < 1e-6 && (s6.y - 100.0).abs() < 1e-6);
        assert!((s9.x + 100.0).abs() < 1e-6 && s9.y.abs() < 1e-6);
    }

    #[test]
    fn hit_test_inner_slot_respects_dead_zone_and_sectors() {
        assert_eq!(hit_test_inner_slot(10.0, 10.0, 12, 130.0, 36.0, 185.0), None);
        assert_eq!(hit_test_inner_slot(0.0, -130.0, 12, 130.0, 36.0, 185.0), Some(0));
        assert_eq!(hit_test_inner_slot(130.0, 0.0, 12, 130.0, 36.0, 185.0), Some(3));
        assert_eq!(hit_test_inner_slot(-130.0, 0.0, 12, 130.0, 36.0, 185.0), Some(9));
        assert_eq!(hit_test_inner_slot(0.0, -240.0, 12, 130.0, 36.0, 185.0), None);
    }

    #[test]
    fn compact_overlay_size_scales_cleanly_for_small_and_large_rings() {
        let compact = compute_overlay_size_logical(96, 40);
        assert!((compact - 780.0).abs() < 0.01);
        assert!(compact >= 740.0 && compact <= 820.0);

        let min_ring = compute_overlay_size_logical(76, 26);
        assert!((min_ring - 740.0).abs() < 0.01);

        let max_ring = compute_overlay_size_logical(148, 96);
        assert!((max_ring - 960.0).abs() < 0.01);
    }

    #[test]
    fn preview_rect_flips_when_right_edge_is_full() {
        let work = ScreenRect {
            left: 0,
            top: 0,
            right: 1200,
            bottom: 800,
        };
        let anchor = ScreenRect {
            left: 1000,
            top: 300,
            right: 1180,
            bottom: 340,
        };
        let rect = compute_preview_rect(anchor, work, 1920, 1080, 280, 180, 12, 6);
        assert!(rect.right <= anchor.left, "should flip to left of capsule");
        assert!(rect.left >= work.left && rect.top >= work.top && rect.bottom <= work.bottom);
    }
}
