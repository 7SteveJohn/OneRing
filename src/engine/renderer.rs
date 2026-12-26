use crate::engine::layout::{
    orbital_edit_overlay_rect, DrilldownArcLayout, OrbitalArcLayout, OuterCapsuleLayout,
    OuterPanelRect, WheelMetrics,
};
use crate::engine::physics::{ease_out_back, ease_out_cubic};
use crate::engine::state::{OuterItemKind, WheelState, HUB_RECOMMEND_PARENT_ID};
use crate::stacky::{local_time_hm, time_slot_label};
use crate::win32::backdrop::CapturedBackdrop;
use crate::win32::icons::{get_icon_bitmap, load_center_image_bitmap, tint_icon_monochrome_dark};
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{size_of, ManuallyDrop};
use windows::core::{w, Interface, HSTRING};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN,
    D2D1_FILL_MODE_ALTERNATE, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
    D2D_SIZE_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1DCRenderTarget, ID2D1Factory, ID2D1Geometry, ID2D1Layer,
    ID2D1LinearGradientBrush, ID2D1PathGeometry, ID2D1RadialGradientBrush, ID2D1SolidColorBrush,
    ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE,
    D2D1_ARC_SIZE_SMALL, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
    D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_CUSTOM, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_GAMMA_2_2, D2D1_LAYER_OPTIONS_NONE, D2D1_LAYER_PARAMETERS,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_QUADRATIC_BEZIER_SEGMENT,
    D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1_SWEEP_DIRECTION_CLOCKWISE,
    D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

const AC_SRC_OVER: u8 = 0x00;
const AC_SRC_ALPHA: u8 = 0x01;

#[inline]
fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

#[inline]
fn scale_alpha(c: D2D1_COLOR_F, factor: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r,
        g: c.g,
        b: c.b,
        a: (c.a * factor).clamp(0.0, 1.0),
    }
}

#[inline]
fn mat_identity() -> Matrix3x2 {
    Matrix3x2 {
        M11: 1.0,
        M12: 0.0,
        M21: 0.0,
        M22: 1.0,
        M31: 0.0,
        M32: 0.0,
    }
}

#[inline]
fn mat_mul(a: Matrix3x2, b: Matrix3x2) -> Matrix3x2 {
    Matrix3x2 {
        M11: a.M11 * b.M11 + a.M12 * b.M21,
        M12: a.M11 * b.M12 + a.M12 * b.M22,
        M21: a.M21 * b.M11 + a.M22 * b.M21,
        M22: a.M21 * b.M12 + a.M22 * b.M22,
        M31: a.M31 * b.M11 + a.M32 * b.M21 + b.M31,
        M32: a.M31 * b.M12 + a.M32 * b.M22 + b.M32,
    }
}

#[inline]
fn mat_translate(tx: f32, ty: f32) -> Matrix3x2 {
    Matrix3x2 {
        M11: 1.0,
        M12: 0.0,
        M21: 0.0,
        M22: 1.0,
        M31: tx,
        M32: ty,
    }
}

#[inline]
fn mat_scale_around(scale: f32, cx: f32, cy: f32) -> Matrix3x2 {
    Matrix3x2 {
        M11: scale,
        M12: 0.0,
        M21: 0.0,
        M22: scale,
        M31: cx - cx * scale,
        M32: cy - cy * scale,
    }
}

#[inline]
fn mat_rotate(angle_rad: f32) -> Matrix3x2 {
    let c = angle_rad.cos();
    let s = angle_rad.sin();
    Matrix3x2 {
        M11: c,
        M12: s,
        M21: -s,
        M22: c,
        M31: 0.0,
        M32: 0.0,
    }
}

/// OneRing 原创单色光学视觉体系（亮/暗 × 纸面/液态玻璃 四象限）
struct ThemePalette {
    is_dark: bool,
    glass_mode: bool,

    // 真正镂空圆环（Annulus）表面与双沿切边
    ring_fill: D2D1_COLOR_F,
    ring_sheen_top: D2D1_COLOR_F,
    ring_sheen_bottom: D2D1_COLOR_F,
    ring_outer_rim: D2D1_COLOR_F,
    ring_inner_rim: D2D1_COLOR_F,
    ring_bevel_top: D2D1_COLOR_F,
    ring_bevel_bottom: D2D1_COLOR_F,

    // 柔和弥散外投影
    shadow_rgb: (f32, f32, f32),
    ring_shadow_alpha: f32,

    // 独立悬浮中心圆盘
    hub_fill: D2D1_COLOR_F,
    hub_border: D2D1_COLOR_F,
    hub_ring_outer: D2D1_COLOR_F,
    hub_shadow_alpha: f32,

    // 内环磁贴悬浮圆形磁性玻璃托盘
    tile_bg_hover: D2D1_COLOR_F,
    tile_border_hover: D2D1_COLOR_F,
    tile_shadow_alpha: f32,

    // 悬浮侧翼玻璃卡（Satellite Glass Panel）
    panel_fill: D2D1_COLOR_F,
    panel_sheen_top: D2D1_COLOR_F,
    panel_outer_rim: D2D1_COLOR_F,
    panel_bevel_top: D2D1_COLOR_F,
    panel_bevel_bottom: D2D1_COLOR_F,
    panel_divider: D2D1_COLOR_F,
    panel_row_hover: D2D1_COLOR_F,
    panel_row_hover_border: D2D1_COLOR_F,
    panel_shadow_alpha: f32,

    // 克制单色文字与微指示器
    ink: D2D1_COLOR_F,
    ink_muted: D2D1_COLOR_F,
    running_dot: D2D1_COLOR_F,
    danger: D2D1_COLOR_F,
    danger_soft: D2D1_COLOR_F,
    toast_bg: D2D1_COLOR_F,
}

impl ThemePalette {
    fn build(is_dark: bool, glass_mode: bool) -> Self {
        match (is_dark, glass_mode) {
            // 亮色纯净纸面
            (false, false) => Self {
                is_dark: false,
                glass_mode: false,
                ring_fill: rgba(0.992, 0.992, 0.995, 0.985),
                ring_sheen_top: rgba(1.0, 1.0, 1.0, 0.0),
                ring_sheen_bottom: rgba(0.0, 0.0, 0.0, 0.0),
                ring_outer_rim: rgba(0.09, 0.09, 0.11, 0.12),
                ring_inner_rim: rgba(0.09, 0.09, 0.11, 0.10),
                ring_bevel_top: rgba(1.0, 1.0, 1.0, 0.96),
                ring_bevel_bottom: rgba(0.09, 0.09, 0.11, 0.04),
                shadow_rgb: (0.04, 0.05, 0.09),
                ring_shadow_alpha: 0.11,
                hub_fill: rgba(0.094, 0.094, 0.106, 0.98),
                hub_border: rgba(0.094, 0.094, 0.106, 0.24),
                hub_ring_outer: rgba(0.985, 0.985, 0.992, 0.94),
                hub_shadow_alpha: 0.18,
                tile_bg_hover: rgba(1.0, 1.0, 1.0, 1.0),
                tile_border_hover: rgba(0.094, 0.094, 0.106, 0.96),
                tile_shadow_alpha: 0.075,
                panel_fill: rgba(0.994, 0.994, 0.998, 0.985),
                panel_sheen_top: rgba(1.0, 1.0, 1.0, 0.0),
                panel_outer_rim: rgba(0.09, 0.09, 0.11, 0.14),
                panel_bevel_top: rgba(1.0, 1.0, 1.0, 0.96),
                panel_bevel_bottom: rgba(0.09, 0.09, 0.11, 0.04),
                panel_divider: rgba(0.09, 0.09, 0.11, 0.09),
                panel_row_hover: rgba(0.094, 0.094, 0.106, 0.068),
                panel_row_hover_border: rgba(0.094, 0.094, 0.106, 0.22),
                panel_shadow_alpha: 0.13,
                ink: rgba(0.094, 0.094, 0.106, 0.96),
                ink_muted: rgba(0.42, 0.44, 0.48, 0.86),
                running_dot: rgba(0.094, 0.094, 0.106, 0.90),
                danger: rgba(0.84, 0.22, 0.24, 0.95),
                danger_soft: rgba(0.84, 0.22, 0.24, 0.14),
                toast_bg: rgba(0.99, 0.99, 1.0, 0.96),
            },
            // 亮色清澈液态玻璃（Crystal Liquid Glass · Light）：
            // 纯净冰晶白透底 + 极细镜面玻璃切边，绝不发暗发灰
            (false, true) => Self {
                is_dark: false,
                glass_mode: true,
                ring_fill: rgba(0.992, 0.995, 1.0, 0.44),
                ring_sheen_top: rgba(1.0, 1.0, 1.0, 0.0),
                ring_sheen_bottom: rgba(0.86, 0.92, 1.0, 0.05),
                ring_outer_rim: rgba(0.08, 0.11, 0.17, 0.15),
                ring_inner_rim: rgba(0.08, 0.11, 0.17, 0.14),
                ring_bevel_top: rgba(1.0, 1.0, 1.0, 0.98),
                ring_bevel_bottom: rgba(1.0, 1.0, 1.0, 0.44),
                shadow_rgb: (0.04, 0.06, 0.12),
                ring_shadow_alpha: 0.12,
                hub_fill: rgba(0.075, 0.080, 0.096, 0.86),
                hub_border: rgba(1.0, 1.0, 1.0, 0.68),
                hub_ring_outer: rgba(0.988, 0.990, 0.998, 0.96),
                hub_shadow_alpha: 0.17,
                tile_bg_hover: rgba(1.0, 1.0, 1.0, 0.92),
                tile_border_hover: rgba(0.094, 0.094, 0.106, 0.94),
                tile_shadow_alpha: 0.075,
                panel_fill: rgba(0.990, 0.994, 1.0, 0.60),
                panel_sheen_top: rgba(1.0, 1.0, 1.0, 0.0),
                panel_outer_rim: rgba(0.08, 0.11, 0.17, 0.16),
                panel_bevel_top: rgba(1.0, 1.0, 1.0, 0.98),
                panel_bevel_bottom: rgba(1.0, 1.0, 1.0, 0.48),
                panel_divider: rgba(0.09, 0.11, 0.16, 0.12),
                panel_row_hover: rgba(0.08, 0.10, 0.14, 0.095),
                panel_row_hover_border: rgba(0.08, 0.10, 0.14, 0.24),
                panel_shadow_alpha: 0.14,
                ink: rgba(0.070, 0.075, 0.092, 0.98),
                ink_muted: rgba(0.28, 0.31, 0.38, 0.88),
                running_dot: rgba(0.080, 0.085, 0.102, 0.92),
                danger: rgba(0.84, 0.22, 0.24, 0.95),
                danger_soft: rgba(0.84, 0.22, 0.24, 0.14),
                toast_bg: rgba(0.98, 0.985, 0.995, 0.94),
            },
            // 暗色纯净纸面
            (true, false) => Self {
                is_dark: true,
                glass_mode: false,
                ring_fill: rgba(0.118, 0.122, 0.135, 0.985),
                ring_sheen_top: rgba(1.0, 1.0, 1.0, 0.0),
                ring_sheen_bottom: rgba(0.0, 0.0, 0.0, 0.0),
                ring_outer_rim: rgba(0.0, 0.0, 0.0, 0.44),
                ring_inner_rim: rgba(1.0, 1.0, 1.0, 0.14),
                ring_bevel_top: rgba(1.0, 1.0, 1.0, 0.18),
                ring_bevel_bottom: rgba(1.0, 1.0, 1.0, 0.04),
                shadow_rgb: (0.0, 0.0, 0.01),
                ring_shadow_alpha: 0.34,
                hub_fill: rgba(0.072, 0.075, 0.086, 0.98),
                hub_border: rgba(1.0, 1.0, 1.0, 0.18),
                hub_ring_outer: rgba(0.957, 0.957, 0.965, 0.92),
                hub_shadow_alpha: 0.30,
                tile_bg_hover: rgba(0.230, 0.238, 0.260, 1.0),
                tile_border_hover: rgba(0.957, 0.957, 0.965, 0.96),
                tile_shadow_alpha: 0.22,
                panel_fill: rgba(0.118, 0.122, 0.136, 0.98),
                panel_sheen_top: rgba(1.0, 1.0, 1.0, 0.0),
                panel_outer_rim: rgba(0.0, 0.0, 0.0, 0.48),
                panel_bevel_top: rgba(1.0, 1.0, 1.0, 0.20),
                panel_bevel_bottom: rgba(1.0, 1.0, 1.0, 0.05),
                panel_divider: rgba(1.0, 1.0, 1.0, 0.10),
                panel_row_hover: rgba(1.0, 1.0, 1.0, 0.10),
                panel_row_hover_border: rgba(1.0, 1.0, 1.0, 0.24),
                panel_shadow_alpha: 0.36,
                ink: rgba(0.957, 0.957, 0.965, 0.96),
                ink_muted: rgba(0.68, 0.70, 0.75, 0.82),
                running_dot: rgba(0.957, 0.957, 0.965, 0.92),
                danger: rgba(0.96, 0.36, 0.38, 0.95),
                danger_soft: rgba(0.96, 0.30, 0.32, 0.18),
                toast_bg: rgba(0.10, 0.105, 0.12, 0.94),
            },
            // 暗色清澈液态玻璃（Crystal Liquid Glass · Dark）：
            // 深曜石清澈透底（rgb 极纯墨黑，低雾零发灰）+ 顶部锐利镜面丝光 + 底部微冷折射边
            (true, true) => Self {
                is_dark: true,
                glass_mode: true,
                ring_fill: rgba(0.018, 0.022, 0.036, 0.34),
                ring_sheen_top: rgba(1.0, 1.0, 1.0, 0.0),
                ring_sheen_bottom: rgba(0.62, 0.80, 1.0, 0.035),
                ring_outer_rim: rgba(0.0, 0.0, 0.0, 0.52),
                ring_inner_rim: rgba(1.0, 1.0, 1.0, 0.28),
                ring_bevel_top: rgba(1.0, 1.0, 1.0, 0.78),
                ring_bevel_bottom: rgba(0.74, 0.86, 1.0, 0.26),
                shadow_rgb: (0.0, 0.004, 0.014),
                ring_shadow_alpha: 0.38,
                hub_fill: rgba(0.024, 0.028, 0.042, 0.82),
                hub_border: rgba(1.0, 1.0, 1.0, 0.42),
                hub_ring_outer: rgba(0.985, 0.988, 0.998, 0.98),
                hub_shadow_alpha: 0.30,
                tile_bg_hover: rgba(1.0, 1.0, 1.0, 0.20),
                tile_border_hover: rgba(0.985, 0.988, 0.998, 0.96),
                tile_shadow_alpha: 0.22,
                panel_fill: rgba(0.020, 0.024, 0.038, 0.46),
                panel_sheen_top: rgba(1.0, 1.0, 1.0, 0.0),
                panel_outer_rim: rgba(0.0, 0.0, 0.0, 0.54),
                panel_bevel_top: rgba(1.0, 1.0, 1.0, 0.76),
                panel_bevel_bottom: rgba(0.74, 0.86, 1.0, 0.26),
                panel_divider: rgba(1.0, 1.0, 1.0, 0.16),
                panel_row_hover: rgba(1.0, 1.0, 1.0, 0.15),
                panel_row_hover_border: rgba(1.0, 1.0, 1.0, 0.38),
                panel_shadow_alpha: 0.40,
                ink: rgba(0.990, 0.992, 1.0, 0.99),
                ink_muted: rgba(0.82, 0.85, 0.91, 0.90),
                running_dot: rgba(0.990, 0.992, 1.0, 0.96),
                danger: rgba(0.96, 0.36, 0.38, 0.95),
                danger_soft: rgba(0.96, 0.30, 0.32, 0.18),
                toast_bg: rgba(0.04, 0.045, 0.062, 0.88),
            },
        }
    }
}

pub struct WheelRenderer {
    d2d_factory: ID2D1Factory,
    dwrite_factory: IDWriteFactory,
    rt: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    layer: ID2D1Layer,

    fmt_panel_title: IDWriteTextFormat,
    fmt_panel_meta: IDWriteTextFormat,
    fmt_row: IDWriteTextFormat,
    fmt_row_tag: IDWriteTextFormat,
    fmt_fallback: IDWriteTextFormat,
    fmt_toast: IDWriteTextFormat,
    fmt_arc_char: IDWriteTextFormat,
    fmt_hub_clock: IDWriteTextFormat,
    fmt_hub_label: IDWriteTextFormat,
    fmt_hub_sub: IDWriteTextFormat,

    mem_dc: HDC,
    hbmp: HBITMAP,
    old_obj: HGDIOBJ,
    bits_ptr: *mut u8,
    dib_w: i32,
    dib_h: i32,
    scale_factor: f64,

    backdrop_bmp: Option<ID2D1Bitmap>,
    backdrop_size: (u32, u32),
    /// `(默认/暗色底适用位图, 可选浅色底适用炭黑反色位图)`：
    /// 普通彩色图标仅存第一项；纯白单色 UWP 图标（如 ChatGPT）自动附带炭黑反色版，浅色模式清晰锐利绝不隐身。
    icon_bitmaps: HashMap<String, Option<(ID2D1Bitmap, Option<ID2D1Bitmap>)>>,
    /// 同心外环逐字排版的 DirectWrite 精确单字宽度缓存（首次测量后 O(1) 复用，零帧率损耗）。
    arc_char_widths: std::cell::RefCell<HashMap<char, f32>>,
    center_img_path: Option<String>,
    center_img_bmp: Option<ID2D1Bitmap>,
}

impl WheelRenderer {
    pub fn new() -> Result<Self, String> {
        unsafe {
            let d2d_factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    .map_err(|e| format!("创建 Direct2D 工厂失败: {e}"))?;
            let dwrite_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("创建 DirectWrite 工厂失败: {e}"))?;

            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };

            let rt = d2d_factory
                .CreateDCRenderTarget(&props)
                .map_err(|e| format!("创建 D2D DC 渲染目标失败: {e}"))?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

            let brush = rt
                .CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None)
                .map_err(|e| format!("创建 D2D 画刷失败: {e}"))?;
            let layer = rt
                .CreateLayer(None)
                .map_err(|e| format!("创建 D2D 图层失败: {e}"))?;

            let mk_fmt = |size: f32,
                          weight,
                          halign,
                          valign,
                          ellipsis: bool|
             -> Result<IDWriteTextFormat, String> {
                let fmt = dwrite_factory
                    .CreateTextFormat(
                        w!("Microsoft YaHei UI"),
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        w!("zh-CN"),
                    )
                    .map_err(|e| format!("创建 DirectWrite 字体失败: {e}"))?;
                let _ = fmt.SetTextAlignment(halign);
                let _ = fmt.SetParagraphAlignment(valign);
                let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                if ellipsis {
                    if let Ok(sign) = dwrite_factory.CreateEllipsisTrimmingSign(&fmt) {
                        let trimming = DWRITE_TRIMMING {
                            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                            delimiter: 0,
                            delimiterCount: 0,
                        };
                        let _ = fmt.SetTrimming(&trimming, Some(&sign));
                    }
                }
                Ok(fmt)
            };

            let fmt_panel_title = mk_fmt(
                11.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            )?;
            let fmt_panel_meta = mk_fmt(
                10.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?;
            let fmt_row = mk_fmt(
                12.0,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            )?;
            let fmt_row_tag = mk_fmt(
                9.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?;
            let fmt_fallback = mk_fmt(
                15.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?;
            let fmt_toast = mk_fmt(
                12.0,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            )?;
            let fmt_arc_char = mk_fmt(
                11.5,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?;
            let fmt_hub_clock = mk_fmt(
                15.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?;
            let fmt_hub_label = mk_fmt(
                11.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            )?;
            let fmt_hub_sub = mk_fmt(
                9.2,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            )?;

            Ok(Self {
                d2d_factory,
                dwrite_factory,
                rt,
                brush,
                layer,
                fmt_panel_title,
                fmt_panel_meta,
                fmt_row,
                fmt_row_tag,
                fmt_fallback,
                fmt_toast,
                fmt_arc_char,
                fmt_hub_clock,
                fmt_hub_label,
                fmt_hub_sub,
                mem_dc: HDC::default(),
                hbmp: HBITMAP::default(),
                old_obj: HGDIOBJ::default(),
                bits_ptr: std::ptr::null_mut(),
                dib_w: 0,
                dib_h: 0,
                scale_factor: 1.0,
                backdrop_bmp: None,
                backdrop_size: (0, 0),
                icon_bitmaps: HashMap::new(),
                arc_char_widths: std::cell::RefCell::new(HashMap::new()),
                center_img_path: None,
                center_img_bmp: None,
            })
        }
    }

    pub fn ensure_surface(
        &mut self,
        width_px: i32,
        height_px: i32,
        scale: f64,
    ) -> Result<(), String> {
        let w = width_px.max(1);
        let h = height_px.max(1);
        self.scale_factor = scale.clamp(0.5, 4.0);
        if w == self.dib_w && h == self.dib_h && !self.mem_dc.0.is_null() {
            return Ok(());
        }

        self.release_surface();

        unsafe {
            let screen_dc = GetDC(None);
            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.0.is_null() {
                let _ = ReleaseDC(None, screen_dc);
                return Err("创建兼容内存 DC 失败".to_string());
            }

            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            let mut bits: *mut c_void = std::ptr::null_mut();
            let hbmp = match CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            {
                Ok(b) if !b.0.is_null() && !bits.is_null() => b,
                _ => {
                    let _ = DeleteDC(mem_dc);
                    let _ = ReleaseDC(None, screen_dc);
                    return Err("创建 32-bit DIBSection 失败".to_string());
                }
            };
            let _ = ReleaseDC(None, screen_dc);

            let old_obj = SelectObject(mem_dc, hbmp);
            let sub_rect = RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            };
            self.rt
                .BindDC(mem_dc, &sub_rect)
                .map_err(|e| format!("D2D BindDC 失败: {e}"))?;

            self.mem_dc = mem_dc;
            self.hbmp = hbmp;
            self.old_obj = old_obj;
            self.bits_ptr = bits as *mut u8;
            self.dib_w = w;
            self.dib_h = h;
        }
        Ok(())
    }

    pub fn release_surface(&mut self) {
        unsafe {
            if !self.mem_dc.0.is_null() {
                if !self.old_obj.0.is_null() {
                    SelectObject(self.mem_dc, self.old_obj);
                    self.old_obj = HGDIOBJ::default();
                }
                if !self.hbmp.0.is_null() {
                    let _ = DeleteObject(self.hbmp);
                    self.hbmp = HBITMAP::default();
                }
                let _ = DeleteDC(self.mem_dc);
                self.mem_dc = HDC::default();
            }
        }
        self.bits_ptr = std::ptr::null_mut();
        self.dib_w = 0;
        self.dib_h = 0;
    }

    pub fn set_backdrop(&mut self, captured: Option<&CapturedBackdrop>) {
        self.backdrop_bmp = None;
        self.backdrop_size = (0, 0);
        let Some(cap) = captured else {
            return;
        };
        if cap.width == 0 || cap.height == 0 {
            return;
        }
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        unsafe {
            if let Ok(bmp) = self.rt.CreateBitmap(
                D2D_SIZE_U {
                    width: cap.width,
                    height: cap.height,
                },
                Some(cap.premul_bgra.as_ptr() as *const c_void),
                cap.width * 4,
                &props,
            ) {
                self.backdrop_bmp = Some(bmp);
                self.backdrop_size = (cap.width, cap.height);
            }
        }
    }

    /// 使用 DirectWrite 精确测量同心外环单字排版宽度并缓存，确保中英混排与窄字符（`i`/`l`/`1`）沿弧字距均匀。
    unsafe fn measure_arc_char_width(&self, ch: char) -> f32 {
        if let Some(&w) = self.arc_char_widths.borrow().get(&ch) {
            return w;
        }
        let mut buf = [0u8; 4];
        let s: &str = ch.encode_utf8(&mut buf);
        let wide = HSTRING::from(s);
        let measured = self
            .dwrite_factory
            .CreateTextLayout(wide.as_wide(), &self.fmt_arc_char, 64.0, 24.0)
            .ok()
            .and_then(|layout| {
                let mut metrics = DWRITE_TEXT_METRICS::default();
                layout.GetMetrics(&mut metrics).ok().map(|_| {
                    let raw = metrics.widthIncludingTrailingWhitespace;
                    // 极轻微字距呼吸补偿（+0.4px），并钳位防止异常控制字符
                    (raw + 0.4).clamp(3.0, 16.0)
                })
            })
            .unwrap_or_else(|| if ch.is_ascii() { 6.4 } else { 11.5 });
        self.arc_char_widths.borrow_mut().insert(ch, measured);
        measured
    }

    pub fn clear_icon_cache(&mut self) {
        self.icon_bitmaps.clear();
        self.center_img_path = None;
        self.center_img_bmp = None;
    }

    fn ensure_center_image(&mut self, path: Option<&str>) {
        let normalized = path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if self.center_img_path == normalized {
            return;
        }
        self.center_img_path = normalized.clone();
        self.center_img_bmp = None;
        let Some(p) = normalized else {
            return;
        };
        let Some(raw) = load_center_image_bitmap(&p, 192) else {
            return;
        };
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        self.center_img_bmp = unsafe {
            self.rt
                .CreateBitmap(
                    D2D_SIZE_U {
                        width: raw.width,
                        height: raw.height,
                    },
                    Some(raw.premul_bgra.as_ptr() as *const c_void),
                    raw.width * 4,
                    &props,
                )
                .ok()
        };
    }

    fn get_or_upload_icon(&mut self, path: &str) {
        if self.icon_bitmaps.contains_key(path) {
            return;
        }
        let Some(raw) = get_icon_bitmap(path) else {
            self.icon_bitmaps.insert(path.to_string(), None);
            return;
        };
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let primary = unsafe {
            self.rt
                .CreateBitmap(
                    D2D_SIZE_U {
                        width: raw.width,
                        height: raw.height,
                    },
                    Some(raw.premul_bgra.as_ptr() as *const c_void),
                    raw.width * 4,
                    &props,
                )
                .ok()
        };
        let entry = primary.map(|bmp| {
            let light_alt = if raw.is_monochrome_white {
                let dark_tinted = tint_icon_monochrome_dark(&raw);
                unsafe {
                    self.rt
                        .CreateBitmap(
                            D2D_SIZE_U {
                                width: dark_tinted.width,
                                height: dark_tinted.height,
                            },
                            Some(dark_tinted.premul_bgra.as_ptr() as *const c_void),
                            dark_tinted.width * 4,
                            &props,
                        )
                        .ok()
                }
            } else {
                None
            };
            (bmp, light_alt)
        });
        self.icon_bitmaps.insert(path.to_string(), entry);
    }

    fn pick_icon_bitmap(&self, path: &str, is_dark: bool) -> Option<&ID2D1Bitmap> {
        let (primary, light_alt) = self.icon_bitmaps.get(path)?.as_ref()?;
        if !is_dark {
            if let Some(alt) = light_alt {
                return Some(alt);
            }
        }
        Some(primary)
    }

    unsafe fn make_linear_brush(
        &self,
        p0: D2D_POINT_2F,
        p1: D2D_POINT_2F,
        stops: &[D2D1_GRADIENT_STOP],
    ) -> Option<ID2D1LinearGradientBrush> {
        let col = self
            .rt
            .CreateGradientStopCollection(stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            .ok()?;
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: p0,
            endPoint: p1,
        };
        self.rt.CreateLinearGradientBrush(&props, None, &col).ok()
    }

    unsafe fn make_radial_brush(
        &self,
        center: D2D_POINT_2F,
        rx: f32,
        ry: f32,
        stops: &[D2D1_GRADIENT_STOP],
    ) -> Option<ID2D1RadialGradientBrush> {
        let col = self
            .rt
            .CreateGradientStopCollection(stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            .ok()?;
        let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
            center,
            gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
            radiusX: rx,
            radiusY: ry,
        };
        self.rt.CreateRadialGradientBrush(&props, None, &col).ok()
    }

    /// 核心渲染管线（实机分层窗与离屏审图测试 100% 共用）。
    fn render_frame(&mut self, state: &WheelState) -> Result<(), String> {
        if self.mem_dc.0.is_null() {
            return Ok(());
        }
        let effective_glass = state.glass_mode && self.backdrop_bmp.is_some();
        let pal = ThemePalette::build(state.is_dark, effective_glass);
        let scale = self.scale_factor as f32;
        let m = state.metrics;

        self.ensure_center_image(state.center_image_path.as_deref());
        let mut icon_paths: Vec<String> = Vec::new();
        for item in &state.inner_layout_cache {
            if let Some(slot) = state.slots.get(item.slot_index) {
                if let Some(p) = WheelState::slot_icon_target(slot) {
                    icon_paths.push(p);
                }
            }
        }
        for o in &state.outer_items {
            if let OuterItemKind::ChildSlot {
                target_path: Some(p),
                ..
            } = o
            {
                icon_paths.push(p.clone());
            }
        }
        if let Some(d) = &state.drag {
            if let Some(p) = &d.source_icon_path {
                icon_paths.push(p.clone());
            }
        }
        for p in icon_paths {
            self.get_or_upload_icon(&p);
        }

        let open_eased = if state.closing {
            ease_out_cubic(state.open_progress)
        } else {
            ease_out_back(state.open_progress)
        };
        let global_alpha = state.open_progress.clamp(0.0, 1.0);
        let ring_scale = 0.88 + 0.12 * open_eased;

        let ui_xf = Matrix3x2 {
            M11: scale,
            M12: 0.0,
            M21: 0.0,
            M22: scale,
            M31: 0.0,
            M32: 0.0,
        };
        let base_xf = mat_mul(mat_scale_around(ring_scale, m.center_x, m.center_y), ui_xf);

        unsafe {
            self.rt.BeginDraw();
            self.rt.SetTransform(&mat_identity());
            self.rt.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));
            self.rt.SetTransform(&base_xf);

            let r_in = m.ring_inner_radius();
            let r_out = m.ring_outer_radius();

            // 退场钻入式动效：进入二级弧形气泡态时，主圆环与另外 7 个无关主图标整体平滑退场淡出
            let dd_p = state.drilldown_progress.clamp(0.0, 1.0);
            let ring_alpha = global_alpha * (1.0 - dd_p);
            let ring_fade_scale = 1.0 - 0.06 * dd_p;
            let ring_xf = mat_mul(
                mat_scale_around(ring_fade_scale, m.center_x, m.center_y),
                base_xf,
            );

            if ring_alpha > 0.01 {
                self.rt.SetTransform(&ring_xf);
                // 1. 真正镂空圆环（Annulus）的环形弥散柔影（内孔保持通透干净不发脏！）
                self.draw_hollow_ring_shadow(&m, r_in, r_out, &pal, ring_alpha);

                // 2. 真正中空圆环（Annulus）本体：内孔 100% 透明直透桌面壁纸！
                let ungroup_ring_hot = state
                    .drag
                    .as_ref()
                    .is_some_and(|d| d.active && d.is_child && d.hover_ungroup_ring);
                self.draw_hollow_ring(
                    &m,
                    r_in,
                    r_out,
                    &pal,
                    ring_alpha,
                    state.ole_hover_ring || ungroup_ring_hot,
                    &ring_xf,
                    &ui_xf,
                );

                // 3. 拖出移除态时的克制虚线移除环
                if state.remove_ring_alpha > 0.01 {
                    self.draw_remove_ring(
                        m.center_x,
                        m.center_y,
                        m.remove_ring_radius,
                        state.remove_ring_phase,
                        state.drag.as_ref().is_some_and(|d| d.hover_remove_zone),
                        &pal,
                        state.remove_ring_alpha * ring_alpha,
                    );
                }

                // 4. 镂空环带上的内环磁贴
                self.draw_inner_tiles(state, &pal, ring_alpha, &ring_xf);

                // 5. 独立悬浮圆形中枢
                self.draw_floating_center_hub(state, &pal, ring_alpha, &ring_xf);
            }

            // 6. 二级菜单（退场弧形 / 同心外环 / 侧翼浮岛）
            if state.expanded_parent_id.is_some() && !state.outer_arc.capsules.is_empty() {
                if let Some(dd) = &state.outer_arc.drilldown {
                    if state.outer_open_progress > 0.01 {
                        self.draw_drilldown_arc(state, dd, &pal, global_alpha, &base_xf, &ui_xf);
                    }
                } else if let Some(ref orbital) = state.outer_arc.orbital {
                    self.draw_orbital_hit_catch(&m, orbital, &base_xf);
                    if state.outer_open_progress > 0.01 {
                        let gravity_alpha = ease_out_cubic(state.outer_open_progress) * global_alpha;
                        self.draw_ring_anchor_notch(
                            &m,
                            r_out,
                            orbital.anchor_angle_rad,
                            &pal,
                            gravity_alpha,
                        );
                        self.draw_orbital_arc(
                            state,
                            orbital,
                            &pal,
                            global_alpha,
                            &base_xf,
                            &ui_xf,
                        );
                    }
                } else if let Some(panel) = state.outer_arc.panel {
                    self.draw_corridor_hit_catch(&m, &panel, &base_xf);
                    if state.outer_open_progress > 0.01 {
                        let gravity_alpha = ease_out_cubic(state.outer_open_progress) * global_alpha;
                        self.draw_ring_gravity_notch(&m, r_out, &panel, &pal, gravity_alpha);
                        self.draw_satellite_panel(state, &panel, &pal, global_alpha, &base_xf, &ui_xf);
                    }
                }
            }

            // 7. 拖拽幽灵图标
            self.rt.SetTransform(&ui_xf);
            if let Some(drag) = &state.drag {
                if drag.active {
                    self.draw_drag_ghost(drag, &pal, global_alpha);
                }
            }

            // 8. 底部 5 秒可点击「撤销」胶囊与轻提示气泡
            self.draw_undo_and_toast(state, &pal, global_alpha);

            let end_res = self.rt.EndDraw(None, None);
            if end_res.is_err() {
                return Err(format!("D2D EndDraw 失败: {:?}", end_res));
            }
        }
        Ok(())
    }

    pub fn render_and_present(&mut self, hwnd: HWND, state: &WheelState) -> Result<(), String> {
        if self.mem_dc.0.is_null() {
            return Ok(());
        }
        self.render_frame(state)?;

        unsafe {
            let dst_pt = POINT {
                x: state.window_origin_px.0,
                y: state.window_origin_px.1,
            };
            let size = SIZE {
                cx: self.dib_w,
                cy: self.dib_h,
            };
            let src_pt = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA,
            };
            UpdateLayeredWindow(
                hwnd,
                None,
                Some(&dst_pt),
                Some(&size),
                self.mem_dc,
                Some(&src_pt),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .map_err(|e| format!("UpdateLayeredWindow 失败: {e}"))?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn render_to_bgra(&mut self, state: &WheelState) -> Result<Vec<u8>, String> {
        self.render_frame(state)?;
        if self.bits_ptr.is_null() || self.dib_w <= 0 || self.dib_h <= 0 {
            return Err("离屏表面未初始化".to_string());
        }
        let len = (self.dib_w as usize) * (self.dib_h as usize) * 4;
        let slice = unsafe { std::slice::from_raw_parts(self.bits_ptr, len) };
        Ok(slice.to_vec())
    }

    /// 环形径向弥散柔影：中心内孔处透明度自然衰减回 0，绝不弄脏透明内孔，只在环带内外沿投出高级浮空柔影！
    unsafe fn draw_hollow_ring_shadow(
        &self,
        m: &WheelMetrics,
        r_in: f32,
        r_out: f32,
        pal: &ThemePalette,
        alpha: f32,
    ) {
        let (sr, sg, sb) = pal.shadow_rgb;
        let outer_lim = r_out + 28.0;
        let c = D2D_POINT_2F {
            x: m.center_x,
            y: m.center_y + 6.5,
        };
        let s_hole = ((r_in - 14.0).max(4.0) / outer_lim).clamp(0.05, 0.50);
        let s_in = (r_in / outer_lim).clamp(s_hole + 0.04, 0.65);
        let s_out = (r_out / outer_lim).clamp(s_in + 0.12, 0.88);
        let s_mid = ((r_out + 8.0) / outer_lim).clamp(s_out + 0.02, 0.95);

        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: rgba(sr, sg, sb, 0.0),
            },
            D2D1_GRADIENT_STOP {
                position: s_hole,
                color: rgba(sr, sg, sb, 0.0),
            },
            D2D1_GRADIENT_STOP {
                position: s_in,
                color: rgba(sr, sg, sb, pal.ring_shadow_alpha * 0.72 * alpha),
            },
            D2D1_GRADIENT_STOP {
                position: s_out,
                color: rgba(sr, sg, sb, pal.ring_shadow_alpha * alpha),
            },
            D2D1_GRADIENT_STOP {
                position: s_mid,
                color: rgba(sr, sg, sb, pal.ring_shadow_alpha * 0.36 * alpha),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(sr, sg, sb, 0.0),
            },
        ];

        if let Some(sh_brush) = self.make_radial_brush(c, outer_lim, outer_lim, &stops) {
            self.rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: c,
                    radiusX: outer_lim,
                    radiusY: outer_lim,
                },
                &sh_brush,
            );
        }
    }

    /// 真正镂空圆环（Annulus）：通过 `D2D1_FILL_MODE_ALTERNATE` 双椭圆几何组精确挖空内孔。
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_hollow_ring(
        &self,
        m: &WheelMetrics,
        r_in: f32,
        r_out: f32,
        pal: &ThemePalette,
        alpha: f32,
        ring_highlight: bool,
        base_xf: &Matrix3x2,
        ui_xf: &Matrix3x2,
    ) {
        let outer_ellipse = D2D1_ELLIPSE {
            point: D2D_POINT_2F {
                x: m.center_x,
                y: m.center_y,
            },
            radiusX: r_out,
            radiusY: r_out,
        };
        let inner_ellipse = D2D1_ELLIPSE {
            point: D2D_POINT_2F {
                x: m.center_x,
                y: m.center_y,
            },
            radiusX: r_in,
            radiusY: r_in,
        };

        if let (Ok(og), Ok(ig)) = (
            self.d2d_factory.CreateEllipseGeometry(&outer_ellipse),
            self.d2d_factory.CreateEllipseGeometry(&inner_ellipse),
        ) {
            let og_base: ID2D1Geometry = og.cast().unwrap();
            let ig_base: ID2D1Geometry = ig.cast().unwrap();
            if let Ok(annulus) = self.d2d_factory.CreateGeometryGroup(
                D2D1_FILL_MODE_ALTERNATE,
                &[Some(og_base), Some(ig_base)],
            ) {
                let annulus_base: ID2D1Geometry = annulus.cast().unwrap();
                let layer_params = D2D1_LAYER_PARAMETERS {
                    contentBounds: D2D_RECT_F {
                        left: m.center_x - r_out - 2.0,
                        top: m.center_y - r_out - 2.0,
                        right: m.center_x + r_out + 2.0,
                        bottom: m.center_y + r_out + 2.0,
                    },
                    geometricMask: ManuallyDrop::new(Some(annulus_base.clone())),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: mat_identity(),
                    opacity: alpha,
                    opacityBrush: ManuallyDrop::new(None),
                    layerOptions: D2D1_LAYER_OPTIONS_NONE,
                };
                self.rt.PushLayer(&layer_params, &self.layer);

                // 液态玻璃模式：屏幕锁死透传真桌面散焦背景（仅在环带内可见，内孔完全透明）
                if pal.glass_mode {
                    if let Some(bmp) = &self.backdrop_bmp {
                        self.rt.SetTransform(ui_xf);
                        let dst = D2D_RECT_F {
                            left: 0.0,
                            top: 0.0,
                            right: m.logical_w,
                            bottom: m.logical_h,
                        };
                        self.rt.DrawBitmap(
                            bmp,
                            Some(&dst),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                        self.rt.SetTransform(base_xf);
                    }
                }

                // 环带主体填充（纯净纸面 / 通透玻璃叠色）
                self.brush.SetColor(&pal.ring_fill);
                self.rt.FillGeometry(&annulus_base, &self.brush, None);

                // 液态玻璃顶部受光曲面折射光泽
                if pal.glass_mode
                    && (pal.ring_sheen_top.a > 0.001 || pal.ring_sheen_bottom.a > 0.001)
                {
                    let sheen_stops = [
                        D2D1_GRADIENT_STOP {
                            position: 0.0,
                            color: pal.ring_sheen_top,
                        },
                        D2D1_GRADIENT_STOP {
                            position: 0.48,
                            color: rgba(1.0, 1.0, 1.0, 0.0),
                        },
                        D2D1_GRADIENT_STOP {
                            position: 1.0,
                            color: pal.ring_sheen_bottom,
                        },
                    ];
                    if let Some(sheen_brush) = self.make_linear_brush(
                        D2D_POINT_2F {
                            x: m.center_x,
                            y: m.center_y - r_out,
                        },
                        D2D_POINT_2F {
                            x: m.center_x,
                            y: m.center_y + r_out,
                        },
                        &sheen_stops,
                    ) {
                        self.rt.FillGeometry(&annulus_base, &sheen_brush, None);
                    }
                }

                self.rt.PopLayer();
                let _ = ManuallyDrop::into_inner(layer_params.geometricMask);
                let _ = ManuallyDrop::into_inner(layer_params.opacityBrush);
            }
        }

        // 外沿极轻暗轮廓防亮背景融化 + 45° 左上向右下对角定向镜面玻璃切边（两侧自然渐隐，绝无死白满圈线）
        let rim_alpha = if pal.glass_mode { 0.35 * alpha } else { alpha };
        self.brush
            .SetColor(&scale_alpha(pal.ring_outer_rim, rim_alpha));
        self.rt.DrawEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F {
                    x: m.center_x,
                    y: m.center_y,
                },
                radiusX: r_out + 0.35,
                radiusY: r_out + 0.35,
            },
            &self.brush,
            0.85,
            None,
        );

        let diag = std::f32::consts::FRAC_1_SQRT_2;
        let outer_bevel_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: scale_alpha(
                    pal.ring_bevel_top,
                    (if pal.is_dark { 0.62 } else { 0.92 }) * alpha,
                ),
            },
            D2D1_GRADIENT_STOP {
                position: 0.22,
                color: scale_alpha(
                    pal.ring_bevel_top,
                    (if pal.is_dark { 0.14 } else { 0.28 }) * alpha,
                ),
            },
            D2D1_GRADIENT_STOP {
                position: 0.44,
                color: rgba(1.0, 1.0, 1.0, 0.0),
            },
            D2D1_GRADIENT_STOP {
                position: 0.72,
                color: rgba(1.0, 1.0, 1.0, 0.0),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: scale_alpha(
                    pal.ring_bevel_bottom,
                    (if pal.is_dark { 0.65 } else { 0.75 }) * alpha,
                ),
            },
        ];
        if ring_highlight {
            self.brush.SetColor(&scale_alpha(pal.ink, 0.85 * alpha));
            self.rt.DrawEllipse(&outer_ellipse, &self.brush, 1.8, None);
            self.rt.DrawEllipse(&inner_ellipse, &self.brush, 1.4, None);
        } else {
            // 光学水晶环外沿：45° 左上锐利镜面丝光 -> 两侧自然渐隐透明 -> 右下极微弱冷折射
            if let Some(bevel_brush) = self.make_linear_brush(
                D2D_POINT_2F {
                    x: m.center_x - r_out * diag,
                    y: m.center_y - r_out * diag,
                },
                D2D_POINT_2F {
                    x: m.center_x + r_out * diag,
                    y: m.center_y + r_out * diag,
                },
                &outer_bevel_stops,
            ) {
                self.rt.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: m.center_x,
                            y: m.center_y,
                        },
                        radiusX: r_out - 0.60,
                        radiusY: r_out - 0.60,
                    },
                    &bevel_brush,
                    1.15,
                    None,
                );
            }

            // 光学水晶环内孔：极淡轮廓 + 反向 45° 镜面内壁折射光（右下受光、两侧完全渐隐，彻底告别死白内圈）
            self.brush.SetColor(&scale_alpha(
                pal.ring_inner_rim,
                (if pal.glass_mode { 0.28 } else { 0.75 }) * alpha,
            ));
            self.rt.DrawEllipse(&inner_ellipse, &self.brush, 0.75, None);
            let inner_bevel_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: scale_alpha(
                        pal.ring_bevel_top,
                        (if pal.is_dark { 0.44 } else { 0.78 }) * alpha,
                    ),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.24,
                    color: scale_alpha(pal.ring_bevel_top, 0.08 * alpha),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.48,
                    color: rgba(1.0, 1.0, 1.0, 0.0),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.76,
                    color: rgba(1.0, 1.0, 1.0, 0.0),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: scale_alpha(pal.ring_bevel_bottom, 0.45 * alpha),
                },
            ];
            if let Some(in_bevel) = self.make_linear_brush(
                D2D_POINT_2F {
                    x: m.center_x + r_in * diag,
                    y: m.center_y + r_in * diag,
                },
                D2D_POINT_2F {
                    x: m.center_x - r_in * diag,
                    y: m.center_y - r_in * diag,
                },
                &inner_bevel_stops,
            ) {
                self.rt.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: m.center_x,
                            y: m.center_y,
                        },
                        radiusX: r_in + 0.65,
                        radiusY: r_in + 0.65,
                    },
                    &in_bevel,
                    0.95,
                    None,
                );
            }
        }
    }

    /// 在展开主槽位与二级浮岛之间的安全走廊（含 10px 面板外扩与连接三角）绘制 `alpha = 2/255`
    /// 肉眼完全不可见的隐形承接像素，消除 `UpdateLayeredWindow` 在纯透明缝隙鼠标穿透并触发 `WM_MOUSELEAVE` 导致二级菜单闪灭的 Win32 顽疾。
    unsafe fn draw_corridor_hit_catch(
        &self,
        m: &WheelMetrics,
        panel: &OuterPanelRect,
        base_xf: &Matrix3x2,
    ) {
        self.rt.SetTransform(base_xf);
        let pad = 10.0f32;
        let l = (panel.left - pad).max(0.0);
        let t = (panel.top - pad).max(0.0);
        let r = (panel.right + pad).min(m.logical_w);
        let b = (panel.bottom + pad).min(m.logical_h);

        let ax = m.center_x + panel.anchor_angle_rad.cos() * m.inner_radius;
        let ay = m.center_y + panel.anchor_angle_rad.sin() * m.inner_radius;

        self.brush.SetColor(&rgba(0.0, 0.0, 0.0, 2.0 / 255.0));
        self.rt.FillRectangle(
            &D2D_RECT_F {
                left: l,
                top: t,
                right: r,
                bottom: b,
            },
            &self.brush,
        );

        let corners = [(l, t), (r, t), (r, b), (l, b)];
        for i in 0..4 {
            let (x1, y1) = corners[i];
            let (x2, y2) = corners[(i + 1) % 4];
            if let Ok(geo) = self.d2d_factory.CreatePathGeometry() {
                if let Ok(sink) = geo.Open() {
                    sink.BeginFigure(D2D_POINT_2F { x: ax, y: ay }, D2D1_FIGURE_BEGIN_FILLED);
                    sink.AddLine(D2D_POINT_2F { x: x1, y: y1 });
                    sink.AddLine(D2D_POINT_2F { x: x2, y: y2 });
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    if sink.Close().is_ok() {
                        self.rt.FillGeometry(&geo, &self.brush, None);
                    }
                }
            }
        }
    }

    /// 基于 `ID2D1PathGeometry` + `AddArc` + `AddQuadraticBezier` 构造平滑圆角弯曲扇环路径（无尖刺、无拓扑自交）。
    #[allow(clippy::too_many_arguments)]
    unsafe fn build_rounded_annular_sector_geometry(
        &self,
        cx: f32,
        cy: f32,
        r_in: f32,
        r_out: f32,
        start_angle: f32,
        end_angle: f32,
        corner_r: f32,
    ) -> Option<ID2D1PathGeometry> {
        let raw_span = end_angle - start_angle;
        if raw_span <= 1e-3 || r_out <= r_in + 1.0 || r_in <= 1.0 {
            return None;
        }
        let max_safe_span = (359.5f32).to_radians();
        let (start_angle, end_angle) = if raw_span > max_safe_span {
            let mid = 0.5 * (start_angle + end_angle);
            (mid - max_safe_span * 0.5, mid + max_safe_span * 0.5)
        } else {
            (start_angle, end_angle)
        };
        let span = end_angle - start_angle;
        let max_cr_rad = (r_out - r_in) * 0.45;
        let max_cr_ang = r_in * span * 0.42;
        let cr = corner_r.min(max_cr_rad).min(max_cr_ang).max(0.0);

        let pt = |r: f32, a: f32| D2D_POINT_2F {
            x: cx + r * a.cos(),
            y: cy + r * a.sin(),
        };

        let geo = self.d2d_factory.CreatePathGeometry().ok()?;
        let sink = geo.Open().ok()?;

        if cr <= 0.15 {
            let arc_size = if span > std::f32::consts::PI {
                D2D1_ARC_SIZE_LARGE
            } else {
                D2D1_ARC_SIZE_SMALL
            };
            sink.BeginFigure(pt(r_out, start_angle), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: pt(r_out, end_angle),
                size: D2D_SIZE_F {
                    width: r_out,
                    height: r_out,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: arc_size,
            });
            sink.AddLine(pt(r_in, end_angle));
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: pt(r_in, start_angle),
                size: D2D_SIZE_F {
                    width: r_in,
                    height: r_in,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
                arcSize: arc_size,
            });
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close().ok()?;
            return Some(geo);
        }

        let da_out = cr / r_out;
        let da_in = cr / r_in;
        let a_out0 = start_angle + da_out;
        let a_out1 = end_angle - da_out;
        let a_in0 = start_angle + da_in;
        let a_in1 = end_angle - da_in;
        let r_rad_in = r_in + cr;
        let r_rad_out = r_out - cr;

        let outer_arc_size = if (a_out1 - a_out0) > std::f32::consts::PI {
            D2D1_ARC_SIZE_LARGE
        } else {
            D2D1_ARC_SIZE_SMALL
        };
        let inner_arc_size = if (a_in1 - a_in0) > std::f32::consts::PI {
            D2D1_ARC_SIZE_LARGE
        } else {
            D2D1_ARC_SIZE_SMALL
        };

        sink.BeginFigure(pt(r_out, a_out0), D2D1_FIGURE_BEGIN_FILLED);
        // 1. 外弧（顺时针）
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: pt(r_out, a_out1),
            size: D2D_SIZE_F {
                width: r_out,
                height: r_out,
            },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: outer_arc_size,
        });
        // 2. 外右圆角
        sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
            point1: pt(r_out, end_angle),
            point2: pt(r_rad_out, end_angle),
        });
        // 3. 右径向直边
        if r_rad_out > r_rad_in + 0.05 {
            sink.AddLine(pt(r_rad_in, end_angle));
        }
        // 4. 内右圆角
        sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
            point1: pt(r_in, end_angle),
            point2: pt(r_in, a_in1),
        });
        // 5. 内弧（逆时针）
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: pt(r_in, a_in0),
            size: D2D_SIZE_F {
                width: r_in,
                height: r_in,
            },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
            arcSize: inner_arc_size,
        });
        // 6. 内左圆角
        sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
            point1: pt(r_in, start_angle),
            point2: pt(r_rad_in, start_angle),
        });
        // 7. 左径向直边
        if r_rad_out > r_rad_in + 0.05 {
            sink.AddLine(pt(r_rad_out, start_angle));
        }
        // 8. 外左圆角
        sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
            point1: pt(r_out, start_angle),
            point2: pt(r_out, a_out0),
        });

        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close().ok()?;
        Some(geo)
    }

    /// 在主圆环外沿与同心外环扇环切片之间绘制 `alpha = 2/255` 扇环隐形承接层，
    /// 彻底覆盖 `ring_outer_radius - 2.0` 至 `r_out + 8.0` 及全部扇环张角，防 `WM_MOUSELEAVE` 断触。
    unsafe fn draw_orbital_hit_catch(
        &self,
        m: &WheelMetrics,
        orbital: &OrbitalArcLayout,
        base_xf: &Matrix3x2,
    ) {
        if orbital.sectors.is_empty() {
            return;
        }
        self.rt.SetTransform(base_xf);
        let mut a_min = f32::MAX;
        let mut a_max = f32::MIN;
        for sec in &orbital.sectors {
            a_min = a_min.min(sec.start_angle);
            a_max = a_max.max(sec.end_angle);
        }
        let pad_ang = 0.09f32;
        let mut start_a = a_min - pad_ang;
        let mut end_a = a_max + pad_ang;
        let max_span = (355.0f32).to_radians();
        if end_a - start_a > max_span {
            let mid = 0.5 * (start_a + end_a);
            start_a = mid - max_span * 0.5;
            end_a = mid + max_span * 0.5;
        }
        let catch_in = (m.ring_outer_radius() - 2.0).max(12.0);
        let catch_out = orbital.r_out + 8.0;
        if let Some(geo) = self.build_rounded_annular_sector_geometry(
            m.center_x,
            m.center_y,
            catch_in,
            catch_out,
            start_a,
            end_a,
            4.0,
        ) {
            self.brush.SetColor(&rgba(0.0, 0.0, 0.0, 2.0 / 255.0));
            self.rt.FillGeometry(&geo, &self.brush, None);
        }
    }

    /// 在镂空环带外沿对应极角处绘制一段 21° 单色圆头微光弧刻痕（侧翼浮岛与同心外环共用）。
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_ring_anchor_notch(
        &self,
        m: &WheelMetrics,
        r_out: f32,
        anchor_angle_rad: f32,
        pal: &ThemePalette,
        alpha: f32,
    ) {
        if alpha <= 0.01 {
            return;
        }
        let half_arc = 10.5f32.to_radians(); // 总张角 21°
        let a0 = anchor_angle_rad - half_arc;
        let a1 = anchor_angle_rad + half_arc;
        let arc_r = r_out - 0.4;

        if let Ok(geo) = self.d2d_factory.CreatePathGeometry() {
            if let Ok(sink) = geo.Open() {
                let p0 = D2D_POINT_2F {
                    x: m.center_x + a0.cos() * arc_r,
                    y: m.center_y + a0.sin() * arc_r,
                };
                let p1 = D2D_POINT_2F {
                    x: m.center_x + a1.cos() * arc_r,
                    y: m.center_y + a1.sin() * arc_r,
                };
                sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_HOLLOW);
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: p1,
                    size: D2D_SIZE_F {
                        width: arc_r,
                        height: arc_r,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
                if sink.Close().is_ok() {
                    let props = D2D1_STROKE_STYLE_PROPERTIES {
                        startCap: D2D1_CAP_STYLE_ROUND,
                        endCap: D2D1_CAP_STYLE_ROUND,
                        ..Default::default()
                    };
                    let style: Option<ID2D1StrokeStyle> =
                        self.d2d_factory.CreateStrokeStyle(&props, None).ok();
                    self.brush.SetColor(&scale_alpha(pal.ink, 0.14 * alpha));
                    self.rt
                        .DrawGeometry(&geo, &self.brush, 4.2, style.as_ref());
                    self.brush.SetColor(&scale_alpha(pal.ink, 0.72 * alpha));
                    self.rt
                        .DrawGeometry(&geo, &self.brush, 1.85, style.as_ref());
                }
            }
        }
    }

    /// 悬停主槽位且有侧翼浮岛时，在镂空环带外沿对应极角处绘制：
    /// 1. 一段极克制的纤细单色高光弧刻痕（约 20° 张角、2px 圆头）；
    /// 2. 环沿到浮岛缝隙之间的精致微光导桥（渐隐细丝 + 居中微光点），将圆环与浮岛用引力连成一体。
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_ring_gravity_notch(
        &self,
        m: &WheelMetrics,
        r_out: f32,
        panel: &OuterPanelRect,
        pal: &ThemePalette,
        alpha: f32,
    ) {
        if alpha <= 0.01 {
            return;
        }
        self.draw_ring_anchor_notch(m, r_out, panel.anchor_angle_rad, pal, alpha);

        // 环沿与浮岛缝隙中点：仅当浮岛紧贴在主槽位正外侧（距离 <= 28px）时才绘制磁悬浮焦点珠，
        // 贴边降级换侧时绝不在半空中留出悬空孤点。
        let (x0, y0) = panel.bridge_start;
        let (x1, y1) = panel.bridge_end;
        let dist = (x1 - x0).hypot(y1 - y0);
        if dist >= 4.0 && dist <= 28.0 {
            let mx = (x0 + x1) * 0.5;
            let my = (y0 + y1) * 0.5;
            let glow_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: scale_alpha(pal.ink, 0.24 * alpha),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: scale_alpha(pal.ink, 0.0),
                },
            ];
            if let Some(gbrush) =
                self.make_radial_brush(D2D_POINT_2F { x: mx, y: my }, 4.2, 4.2, &glow_stops)
            {
                self.rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: mx, y: my },
                        radiusX: 4.2,
                        radiusY: 4.2,
                    },
                    &gbrush,
                );
            }
            self.brush.SetColor(&scale_alpha(pal.ink, 0.56 * alpha));
            self.rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: mx, y: my },
                    radiusX: 1.5,
                    radiusY: 1.5,
                },
                &self.brush,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_remove_ring(
        &self,
        cx: f32,
        cy: f32,
        radius: f32,
        phase: f32,
        active_hot: bool,
        pal: &ThemePalette,
        alpha: f32,
    ) {
        if active_hot {
            self.brush.SetColor(&scale_alpha(pal.danger_soft, alpha));
            self.rt.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: radius + 10.0,
                    radiusY: radius + 10.0,
                },
                &self.brush,
                20.0,
                None,
            );
        }

        let props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            dashStyle: D2D1_DASH_STYLE_CUSTOM,
            dashOffset: phase * 10.0,
            ..Default::default()
        };
        let dashes = [6.0f32, 6.0f32];
        let style = self.d2d_factory.CreateStrokeStyle(&props, Some(&dashes)).ok();
        let col = if active_hot {
            pal.danger
        } else {
            pal.ink_muted
        };
        self.brush.SetColor(&rgba(
            col.r,
            col.g,
            col.b,
            (if active_hot { 0.90 } else { 0.40 }) * alpha,
        ));
        self.rt.DrawEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: radius,
                radiusY: radius,
            },
            &self.brush,
            if active_hot { 2.0 } else { 1.4 },
            style.as_ref(),
        );
    }

    /// 内环「无框悬浮图标」（OneRing 原创标志语言）：
    /// - 平时彻底去掉小方框底板与边框，让超清归一化应用图标直接轻盈悬浮于镂空水晶环带上；
    /// - 仅在悬停选中或拖拽归组命中时，柔和渐显一枚通透圆形磁吸玻璃托盘 + 极克制单色细描边 + 轻盈放大；
    /// - 未悬停图标柔和降透明度（~0.76），运行中图标正下方保留极精致 3.5px 单色腕表刻度圆点。
    unsafe fn draw_inner_tiles(
        &self,
        state: &WheelState,
        pal: &ThemePalette,
        global_alpha: f32,
        base_xf: &Matrix3x2,
    ) {
        let hovered = state.hovered_inner_idx;
        let expanded_idx = state
            .expanded_parent_id
            .as_deref()
            .and_then(|pid| state.slots.iter().position(|s| s.id == pid));
        let active_idx = hovered.or(expanded_idx);

        let drag_src_id = state
            .drag
            .as_ref()
            .filter(|d| d.active && !d.is_child)
            .map(|d| d.source_id.as_str());

        for item in &state.inner_layout_cache {
            let Some(slot) = state.slots.get(item.slot_index) else {
                continue;
            };
            let is_drag_src = drag_src_id == Some(slot.id.as_str());
            let is_focused = active_idx == Some(item.slot_index);
            let is_group_target = state
                .drag
                .as_ref()
                .and_then(|d| d.hover_group_parent_id.as_deref())
                == Some(slot.id.as_str())
                || state.ole_hover_parent_id.as_deref() == Some(slot.id.as_str());

            // 焦点如聚光灯般纯净聚焦：
            // 普通悬停时其余图标温和退让至 0.76；当光标进入通往二级浮岛的安全走廊或浮岛内部（in_corridor_lock）时，
            // 吸收罗技焦点隔离理念，将无关主槽位进一步柔和压暗至 0.42，视觉上明确“已锁定当前二级菜单，放心穿过”。
            let dim = if active_idx.is_some() && !is_focused && !is_group_target {
                if state.in_corridor_lock {
                    0.42
                } else {
                    0.76
                }
            } else {
                1.0
            };
            let tile_alpha =
                item.edge_alpha * global_alpha * dim * if is_drag_src { 0.28 } else { 1.0 };
            if tile_alpha <= 0.01 {
                continue;
            }

            let return_override = state
                .return_anim
                .as_ref()
                .filter(|(id, _, _, _, _, _)| id == &slot.id)
                .map(|(_, rx, ry, _, _, p)| (*rx, *ry, *p));
            let draw_cx = return_override.map_or(item.cx, |(rx, _, _)| rx);
            let draw_cy = return_override.map_or(item.cy, |(_, ry, _)| ry);
            let return_lift = return_override
                .map_or(1.0, |(_, _, p)| 1.0 + 0.06 * (1.0 - p.clamp(0.0, 1.0)));

            let sc = state.slot_scales.get(item.slot_index).copied().unwrap_or(1.0) * return_lift;
            // 用放大进度自然驱动悬停圆形磁吸托盘的渐显透明度（丝滑不突兀）
            let focus_p = if is_focused || is_group_target {
                ((sc - 1.0) / 0.13).clamp(0.35, 1.0)
            } else {
                0.0
            };

            let tile_xf = mat_mul(mat_scale_around(sc, draw_cx, draw_cy), *base_xf);
            self.rt.SetTransform(&tile_xf);

            let tray_r = (item.size * 0.52).clamp(19.0, 21.8);

            // 仅在悬停或拖拽归组命中时，图标下方渐显一枚温润通透的光学圆形磁吸玻璃托盘
            if focus_p > 0.01 {
                let tray_alpha = focus_p * tile_alpha;
                let (sr, sg, sb) = pal.shadow_rgb;
                // 极柔微影
                self.brush
                    .SetColor(&rgba(sr, sg, sb, pal.tile_shadow_alpha * 1.25 * tray_alpha));
                self.rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: draw_cx,
                            y: draw_cy + 2.0,
                        },
                        radiusX: tray_r + 0.8,
                        radiusY: tray_r + 0.8,
                    },
                    &self.brush,
                );
                // 通透圆形磁吸玻璃托盘填充（柔和光泽、绝无硬边框）
                let tray_bg = if pal.is_dark {
                    rgba(1.0, 1.0, 1.0, 0.145 * tray_alpha)
                } else {
                    rgba(1.0, 1.0, 1.0, 0.86 * tray_alpha)
                };
                self.brush.SetColor(&tray_bg);
                self.rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: draw_cx,
                            y: draw_cy,
                        },
                        radiusX: tray_r,
                        radiusY: tray_r,
                    },
                    &self.brush,
                );
                // 温润克制的单色光学细描边（拖拽归组命中时才提高对比度）
                if is_group_target {
                    self.brush
                        .SetColor(&scale_alpha(pal.tile_border_hover, 0.94 * tray_alpha));
                    self.rt.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F {
                                x: draw_cx,
                                y: draw_cy,
                            },
                            radiusX: tray_r,
                            radiusY: tray_r,
                        },
                        &self.brush,
                        1.65,
                        None,
                    );
                } else {
                    let diag = std::f32::consts::FRAC_1_SQRT_2;
                    let rim_stops = [
                        D2D1_GRADIENT_STOP {
                            position: 0.0,
                            color: if pal.is_dark {
                                rgba(1.0, 1.0, 1.0, 0.48 * tray_alpha)
                            } else {
                                rgba(1.0, 1.0, 1.0, 0.92 * tray_alpha)
                            },
                        },
                        D2D1_GRADIENT_STOP {
                            position: 0.35,
                            color: rgba(1.0, 1.0, 1.0, 0.0),
                        },
                        D2D1_GRADIENT_STOP {
                            position: 0.72,
                            color: rgba(1.0, 1.0, 1.0, 0.0),
                        },
                        D2D1_GRADIENT_STOP {
                            position: 1.0,
                            color: if pal.is_dark {
                                rgba(0.75, 0.86, 1.0, 0.20 * tray_alpha)
                            } else {
                                rgba(0.09, 0.10, 0.14, 0.16 * tray_alpha)
                            },
                        },
                    ];
                    if let Some(rbrush) = self.make_linear_brush(
                        D2D_POINT_2F {
                            x: draw_cx - tray_r * diag,
                            y: draw_cy - tray_r * diag,
                        },
                        D2D_POINT_2F {
                            x: draw_cx + tray_r * diag,
                            y: draw_cy + tray_r * diag,
                        },
                        &rim_stops,
                    ) {
                        self.rt.DrawEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F {
                                    x: draw_cx,
                                    y: draw_cy,
                                },
                                radiusX: tray_r,
                                radiusY: tray_r,
                            },
                            &rbrush,
                            1.0,
                            None,
                        );
                    }
                }
            }

            // 无框轻盈悬浮图标 + 极微妙底部接触投影（消除平贴感，让方/圆/异形图标都像悬浮在液态玻璃表面之上）
            let icon_size = (item.size * 0.76).round();
            let shadow_r = icon_size * 0.52;
            let (sr, sg, sb) = pal.shadow_rgb;
            let icon_sh_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: rgba(
                        sr,
                        sg,
                        sb,
                        (if pal.is_dark { 0.28 } else { 0.12 }) * tile_alpha,
                    ),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.55,
                    color: rgba(
                        sr,
                        sg,
                        sb,
                        (if pal.is_dark { 0.10 } else { 0.04 }) * tile_alpha,
                    ),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: rgba(sr, sg, sb, 0.0),
                },
            ];
            if let Some(sh_brush) = self.make_radial_brush(
                D2D_POINT_2F {
                    x: draw_cx,
                    y: draw_cy + 2.4,
                },
                shadow_r,
                shadow_r,
                &icon_sh_stops,
            ) {
                self.rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: draw_cx,
                            y: draw_cy + 2.4,
                        },
                        radiusX: shadow_r,
                        radiusY: shadow_r,
                    },
                    &sh_brush,
                );
            }

            let icon_rect = D2D_RECT_F {
                left: draw_cx - icon_size * 0.5,
                top: draw_cy - icon_size * 0.5,
                right: draw_cx + icon_size * 0.5,
                bottom: draw_cy + icon_size * 0.5,
            };
            let drew_icon = WheelState::slot_icon_target(slot)
                .and_then(|p| self.pick_icon_bitmap(&p, pal.is_dark))
                .map(|bmp| {
                    self.rt.DrawBitmap(
                        bmp,
                        Some(&icon_rect),
                        tile_alpha,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                    true
                })
                .unwrap_or(false);

            if !drew_icon {
                let is_search_module = matches!(
                    &slot.action,
                    crate::config::SlotAction::ModuleAction { action, .. }
                        if action.eq_ignore_ascii_case("search")
                ) || slot.label.contains("检索")
                    || slot.label.contains("搜索");

                if is_search_module {
                    self.draw_monochrome_search_glyph(draw_cx, draw_cy, icon_size, pal, tile_alpha);
                } else {
                    let initial: String = slot
                        .label
                        .chars()
                        .next()
                        .map(|c| c.to_uppercase().to_string())
                        .unwrap_or_else(|| "?".to_string());
                    self.brush.SetColor(&scale_alpha(pal.ink, tile_alpha));
                    let text = HSTRING::from(initial);
                    self.rt.DrawText(
                        text.as_wide(),
                        &self.fmt_fallback,
                        &icon_rect,
                        &self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            // 运行中极精致 3.5px 单色小圆点：
            // 静态无框时轻贴图标下方；悬停圆形托盘渐显时优雅平滑退至托盘外沿下方，绝不压在圆边线上。
            let win_count = state.window_map.get(&slot.id).map(|v| v.len()).unwrap_or(0);
            if win_count > 0 {
                let rest_off = icon_size * 0.5 + 4.8;
                let hover_off = tray_r + 3.4;
                let dot_y = draw_cy + rest_off + (hover_off - rest_off) * focus_p;
                self.brush
                    .SetColor(&scale_alpha(pal.running_dot, 0.90 * tile_alpha));
                self.rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: draw_cx,
                            y: dot_y,
                        },
                        radiusX: 1.75,
                        radiusY: 1.75,
                    },
                    &self.brush,
                );
            }
        }
        self.rt.SetTransform(base_xf);
    }

    /// 极简克制的单色矢量放大镜图标（用于「检索 / filebutler」等模块槽位，视觉重心与真实应用图标对齐）。
    unsafe fn draw_monochrome_search_glyph(
        &self,
        cx: f32,
        cy: f32,
        icon_size: f32,
        pal: &ThemePalette,
        alpha: f32,
    ) {
        let r = icon_size * 0.255;
        let lens_cx = cx - icon_size * 0.065;
        let lens_cy = cy - icon_size * 0.065;
        let stroke_w = (icon_size * 0.085).clamp(1.9, 2.5);

        let props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            ..Default::default()
        };
        let style = self.d2d_factory.CreateStrokeStyle(&props, None).ok();

        self.brush.SetColor(&scale_alpha(pal.ink, 0.90 * alpha));
        self.rt.DrawEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F {
                    x: lens_cx,
                    y: lens_cy,
                },
                radiusX: r,
                radiusY: r,
            },
            &self.brush,
            stroke_w,
            style.as_ref(),
        );

        let diag = std::f32::consts::FRAC_1_SQRT_2;
        let p0 = D2D_POINT_2F {
            x: lens_cx + r * diag,
            y: lens_cy + r * diag,
        };
        let handle_len = icon_size * 0.23;
        let p1 = D2D_POINT_2F {
            x: p0.x + handle_len * diag,
            y: p0.y + handle_len * diag,
        };
        self.rt
            .DrawLine(p0, p1, &self.brush, stroke_w * 1.05, style.as_ref());
    }

    /// 独立悬浮圆形中枢（位于镂空内孔正中，与环带保持 14~18px 清晰透明呼吸缝）：
    /// - 永远不渲染任何应用名称文字；
    /// - 默认展示极简 OneRing 几何双环徽标；
    /// - 配置自定义图片时抗锯齿圆形 Cover 裁剪展示 + 1px 细腻描边。
    unsafe fn draw_floating_center_hub(
        &self,
        state: &WheelState,
        pal: &ThemePalette,
        global_alpha: f32,
        base_xf: &Matrix3x2,
    ) {
        let m = state.metrics;
        let hub_r = m.hub_radius();
        self.rt.SetTransform(base_xf);

        let (sr, sg, sb) = pal.shadow_rgb;
        // 独立悬浮中枢的轻盈投影（仅在自身外沿 8px 柔和弥散，绝不填满透明呼吸缝）
        let sh_r = hub_r + 8.0;
        let sh_c = D2D_POINT_2F {
            x: m.center_x,
            y: m.center_y + 3.0,
        };
        let sh_stops = [
            D2D1_GRADIENT_STOP {
                position: (hub_r * 0.75 / sh_r).clamp(0.45, 0.85),
                color: rgba(sr, sg, sb, pal.hub_shadow_alpha * global_alpha),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(sr, sg, sb, 0.0),
            },
        ];
        if let Some(sh_brush) = self.make_radial_brush(sh_c, sh_r, sh_r, &sh_stops) {
            self.rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: sh_c,
                    radiusX: sh_r,
                    radiusY: sh_r,
                },
                &sh_brush,
            );
        }

        let hub_ellipse = D2D1_ELLIPSE {
            point: D2D_POINT_2F {
                x: m.center_x,
                y: m.center_y,
            },
            radiusX: hub_r,
            radiusY: hub_r,
        };

        if let Some(img_bmp) = &self.center_img_bmp {
            if let Ok(clip_geo) = self.d2d_factory.CreateEllipseGeometry(&hub_ellipse) {
                let clip_base: ID2D1Geometry = clip_geo.cast().unwrap();
                let layer_params = D2D1_LAYER_PARAMETERS {
                    contentBounds: D2D_RECT_F {
                        left: m.center_x - hub_r - 1.0,
                        top: m.center_y - hub_r - 1.0,
                        right: m.center_x + hub_r + 1.0,
                        bottom: m.center_y + hub_r + 1.0,
                    },
                    geometricMask: ManuallyDrop::new(Some(clip_base)),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: mat_identity(),
                    opacity: global_alpha,
                    opacityBrush: ManuallyDrop::new(None),
                    layerOptions: D2D1_LAYER_OPTIONS_NONE,
                };
                self.rt.PushLayer(&layer_params, &self.layer);
                let dst = D2D_RECT_F {
                    left: m.center_x - hub_r,
                    top: m.center_y - hub_r,
                    right: m.center_x + hub_r,
                    bottom: m.center_y + hub_r,
                };
                self.rt.DrawBitmap(
                    img_bmp,
                    Some(&dst),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
                self.rt.PopLayer();
                let _ = ManuallyDrop::into_inner(layer_params.geometricMask);
                let _ = ManuallyDrop::into_inner(layer_params.opacityBrush);
            }
        } else {
            // 重塑中心圆盘：液态玻璃模式下同样透出背后柔和散焦桌面 + 低雾玻璃微暗底，彻底告别孤立死黑贴片感
            let mut drew_glass_hub = false;
            if pal.glass_mode {
                if let Some(bmp) = &self.backdrop_bmp {
                    if let Ok(hub_geo) = self.d2d_factory.CreateEllipseGeometry(&hub_ellipse) {
                        let mask: ID2D1Geometry = hub_geo.into();
                        let layer_params = D2D1_LAYER_PARAMETERS {
                            contentBounds: D2D_RECT_F {
                                left: m.center_x - hub_r - 2.0,
                                top: m.center_y - hub_r - 2.0,
                                right: m.center_x + hub_r + 2.0,
                                bottom: m.center_y + hub_r + 2.0,
                            },
                            geometricMask: ManuallyDrop::new(Some(mask)),
                            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                            maskTransform: mat_identity(),
                            opacity: global_alpha,
                            opacityBrush: ManuallyDrop::new(None),
                            layerOptions: D2D1_LAYER_OPTIONS_NONE,
                        };
                        self.rt.PushLayer(&layer_params, &self.layer);
                        self.rt.DrawBitmap(
                            bmp,
                            Some(&D2D_RECT_F {
                                left: 0.0,
                                top: 0.0,
                                right: m.logical_w,
                                bottom: m.logical_h,
                            }),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                        self.brush.SetColor(&scale_alpha(
                            pal.hub_fill,
                            if pal.is_dark { 0.56 } else { 0.72 },
                        ));
                        self.rt.FillEllipse(&hub_ellipse, &self.brush);
                        self.rt.PopLayer();
                        let _ = ManuallyDrop::into_inner(layer_params.geometricMask);
                        let _ = ManuallyDrop::into_inner(layer_params.opacityBrush);
                        drew_glass_hub = true;
                    }
                }
            }
            if !drew_glass_hub {
                self.brush.SetColor(&scale_alpha(pal.hub_fill, global_alpha));
                self.rt.FillEllipse(&hub_ellipse, &self.brush);
            }

            // 智能动态中枢内容：
            // 1. 悬停主槽位时：显示当前分类/应用名 + 子项数（或运行中）；
            // 2. 「此刻建议」展开时：显示「此刻建议」+ 推荐数量；
            // 3. 静止态：显示极简纤细时钟 HH:MM + 极轻副标（此刻建议 / 时段名）。
            let rec_open = state.expanded_parent_id.as_deref() == Some(HUB_RECOMMEND_PARENT_ID);
            let hovered_slot = state
                .hovered_inner_idx
                .and_then(|idx| state.slots.get(idx));
            let text_pad = 5.0;
            let main_color = scale_alpha(pal.hub_ring_outer, 0.96 * global_alpha);
            let sub_color = scale_alpha(
                pal.hub_ring_outer,
                (if state.hovered_hub || rec_open { 0.78 } else { 0.56 }) * global_alpha,
            );

            if let Some(slot) = hovered_slot {
                let kids = slot.children.len();
                let wins = state.window_map.get(&slot.id).map(|v| v.len()).unwrap_or(0);
                let sub = if kids > 0 {
                    format!("{kids} 项")
                } else if wins > 0 {
                    "运行中".to_string()
                } else {
                    String::new()
                };
                let label_w = HSTRING::from(slot.label.as_str());
                self.brush.SetColor(&main_color);
                if sub.is_empty() {
                    self.rt.DrawText(
                        label_w.as_wide(),
                        &self.fmt_hub_label,
                        &D2D_RECT_F {
                            left: m.center_x - hub_r + text_pad,
                            top: m.center_y - 11.0,
                            right: m.center_x + hub_r - text_pad,
                            bottom: m.center_y + 11.0,
                        },
                        &self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );
                } else {
                    self.rt.DrawText(
                        label_w.as_wide(),
                        &self.fmt_hub_label,
                        &D2D_RECT_F {
                            left: m.center_x - hub_r + text_pad,
                            top: m.center_y - 14.0,
                            right: m.center_x + hub_r - text_pad,
                            bottom: m.center_y + 2.0,
                        },
                        &self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );
                    let sub_w = HSTRING::from(sub);
                    self.brush.SetColor(&sub_color);
                    self.rt.DrawText(
                        sub_w.as_wide(),
                        &self.fmt_hub_sub,
                        &D2D_RECT_F {
                            left: m.center_x - hub_r + text_pad,
                            top: m.center_y + 2.0,
                            right: m.center_x + hub_r - text_pad,
                            bottom: m.center_y + 15.0,
                        },
                        &self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            } else if rec_open {
                let title_w = HSTRING::from("此刻建议");
                let sub_w = HSTRING::from(format!("{} 项", state.recommendations.len()));
                self.brush.SetColor(&main_color);
                self.rt.DrawText(
                    title_w.as_wide(),
                    &self.fmt_hub_label,
                    &D2D_RECT_F {
                        left: m.center_x - hub_r + text_pad,
                        top: m.center_y - 14.0,
                        right: m.center_x + hub_r - text_pad,
                        bottom: m.center_y + 2.0,
                    },
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );
                self.brush.SetColor(&sub_color);
                self.rt.DrawText(
                    sub_w.as_wide(),
                    &self.fmt_hub_sub,
                    &D2D_RECT_F {
                        left: m.center_x - hub_r + text_pad,
                        top: m.center_y + 2.0,
                        right: m.center_x + hub_r - text_pad,
                        bottom: m.center_y + 15.0,
                    },
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );
            } else {
                let (hh, mm) = local_time_hm();
                let clock_w = HSTRING::from(format!("{hh:02}:{mm:02}"));
                let sub_str = if !state.recommendations.is_empty() {
                    "此刻建议"
                } else {
                    time_slot_label(hh)
                };
                let sub_w = HSTRING::from(sub_str);
                self.brush.SetColor(&main_color);
                self.rt.DrawText(
                    clock_w.as_wide(),
                    &self.fmt_hub_clock,
                    &D2D_RECT_F {
                        left: m.center_x - hub_r + 3.0,
                        top: m.center_y - 16.0,
                        right: m.center_x + hub_r - 3.0,
                        bottom: m.center_y + 3.0,
                    },
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );
                self.brush.SetColor(&sub_color);
                self.rt.DrawText(
                    sub_w.as_wide(),
                    &self.fmt_hub_sub,
                    &D2D_RECT_F {
                        left: m.center_x - hub_r + text_pad,
                        top: m.center_y + 4.0,
                        right: m.center_x + hub_r - text_pad,
                        bottom: m.center_y + 16.0,
                    },
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        // 中心圆盘 45° 定向光学玻璃切边（悬停中心圆盘或「此刻建议」展开时微提亮）
        let hub_boost: f32 = if state.hovered_hub
            || state.expanded_parent_id.as_deref() == Some(HUB_RECOMMEND_PARENT_ID)
        {
            1.35
        } else {
            1.0
        };
        let diag = std::f32::consts::FRAC_1_SQRT_2;
        let hub_rim_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: scale_alpha(pal.hub_border, (0.95 * hub_boost).min(1.0) * global_alpha),
            },
            D2D1_GRADIENT_STOP {
                position: 0.26,
                color: scale_alpha(pal.hub_border, (0.14 * hub_boost).min(0.45) * global_alpha),
            },
            D2D1_GRADIENT_STOP {
                position: 0.52,
                color: rgba(1.0, 1.0, 1.0, 0.0),
            },
            D2D1_GRADIENT_STOP {
                position: 0.78,
                color: rgba(1.0, 1.0, 1.0, 0.0),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: scale_alpha(pal.hub_border, (0.42 * hub_boost).min(0.85) * global_alpha),
            },
        ];
        if let Some(hub_rim_brush) = self.make_linear_brush(
            D2D_POINT_2F {
                x: m.center_x - hub_r * diag,
                y: m.center_y - hub_r * diag,
            },
            D2D_POINT_2F {
                x: m.center_x + hub_r * diag,
                y: m.center_y + hub_r * diag,
            },
            &hub_rim_stops,
        ) {
            self.rt
                .DrawEllipse(&hub_ellipse, &hub_rim_brush, 1.0, None);
        } else {
            self.brush
                .SetColor(&scale_alpha(pal.hub_border, 0.55 * global_alpha));
            self.rt.DrawEllipse(&hub_ellipse, &self.brush, 0.9, None);
        }

        // 仅拖拽移除或归组时在外沿显示极克制状态环
        let is_danger = state.drag.as_ref().is_some_and(|d| d.hover_remove_zone);
        let is_group = state
            .drag
            .as_ref()
            .is_some_and(|d| d.active && d.hover_group_parent_id.is_some())
            || state.ole_drag_active;
        if is_danger || is_group {
            let status_col = if is_danger { pal.danger } else { pal.ink };
            self.brush
                .SetColor(&scale_alpha(status_col, 0.90 * global_alpha));
            self.rt.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F {
                        x: m.center_x,
                        y: m.center_y,
                    },
                    radiusX: hub_r + 3.0,
                    radiusY: hub_r + 3.0,
                },
                &self.brush,
                1.6,
                None,
            );
        }
    }

    /// 退场钻入式二级弧形气泡菜单（Drilldown Arc）：
    /// - 其余 7 个主图标已退场，仅留当前主图标圆形液态玻璃锚点 + 内侧 `← 返回` 玻璃胶囊；
    /// - 外侧沿柔和大圆弧排开圆形图标气泡 + 水平液态玻璃文字标签胶囊，零邻居干扰、零断触。
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_drilldown_arc(
        &self,
        state: &WheelState,
        dd: &DrilldownArcLayout,
        pal: &ThemePalette,
        global_alpha: f32,
        base_xf: &Matrix3x2,
        ui_xf: &Matrix3x2,
    ) {
        let t = state.outer_open_progress.clamp(0.0, 1.0);
        let eased = ease_out_cubic(t);
        let alpha = eased * global_alpha;
        if alpha <= 0.01 {
            return;
        }
        let m = state.metrics;
        let (sr, sg, sb) = pal.shadow_rgb;

        // 辅助：绘制带真桌面散焦液态玻璃材质的圆角胶囊
        let draw_glass_pill = |rect: D2D_RECT_F, radius: f32, hovered: bool, a: f32, xf: &Matrix3x2| {
            self.rt.SetTransform(xf);
            // 柔和投影
            self.brush
                .SetColor(&rgba(sr, sg, sb, pal.panel_shadow_alpha * 0.58 * a));
            self.rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: rect.left,
                        top: rect.top + 3.0,
                        right: rect.right,
                        bottom: rect.bottom + 5.0,
                    },
                    radiusX: radius,
                    radiusY: radius,
                },
                &self.brush,
            );

            let rr = D2D1_ROUNDED_RECT {
                rect,
                radiusX: radius,
                radiusY: radius,
            };
            if let Ok(geo) = self.d2d_factory.CreateRoundedRectangleGeometry(&rr) {
                let geo_base: ID2D1Geometry = geo.cast().unwrap();
                let layer_params = D2D1_LAYER_PARAMETERS {
                    contentBounds: D2D_RECT_F {
                        left: rect.left - 2.0,
                        top: rect.top - 2.0,
                        right: rect.right + 2.0,
                        bottom: rect.bottom + 2.0,
                    },
                    geometricMask: ManuallyDrop::new(Some(geo_base.clone())),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: mat_identity(),
                    opacity: a,
                    opacityBrush: ManuallyDrop::new(None),
                    layerOptions: D2D1_LAYER_OPTIONS_NONE,
                };
                self.rt.PushLayer(&layer_params, &self.layer);
                if pal.glass_mode {
                    if let Some(bmp) = &self.backdrop_bmp {
                        self.rt.SetTransform(ui_xf);
                        let dst = D2D_RECT_F {
                            left: 0.0,
                            top: 0.0,
                            right: m.logical_w,
                            bottom: m.logical_h,
                        };
                        self.rt.DrawBitmap(
                            bmp,
                            Some(&dst),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                        self.rt.SetTransform(xf);
                    }
                }
                self.brush.SetColor(&pal.panel_fill);
                self.rt.FillGeometry(&geo_base, &self.brush, None);
                if hovered {
                    self.brush.SetColor(&pal.panel_row_hover);
                    self.rt.FillGeometry(&geo_base, &self.brush, None);
                }
                self.rt.PopLayer();
                let _ = ManuallyDrop::into_inner(layer_params.geometricMask);
                let _ = ManuallyDrop::into_inner(layer_params.opacityBrush);
            }
            let rim = if hovered {
                scale_alpha(pal.ink, 0.55 * a)
            } else {
                scale_alpha(pal.panel_outer_rim, a)
            };
            self.brush.SetColor(&rim);
            self.rt
                .DrawRoundedRectangle(&rr, &self.brush, if hovered { 1.15 } else { 0.9 }, None);
        };

        // 辅助：绘制带真桌面散焦液态玻璃材质的圆形气泡
        let draw_glass_circle = |cx: f32, cy: f32, r: f32, hovered: bool, a: f32, xf: &Matrix3x2| {
            self.rt.SetTransform(xf);
            self.brush
                .SetColor(&rgba(sr, sg, sb, pal.panel_shadow_alpha * 0.62 * a));
            self.rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy + 3.0 },
                    radiusX: r + 0.8,
                    radiusY: r + 0.8,
                },
                &self.brush,
            );
            let el = D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: r,
                radiusY: r,
            };
            if let Ok(geo) = self.d2d_factory.CreateEllipseGeometry(&el) {
                let geo_base: ID2D1Geometry = geo.cast().unwrap();
                let layer_params = D2D1_LAYER_PARAMETERS {
                    contentBounds: D2D_RECT_F {
                        left: cx - r - 2.0,
                        top: cy - r - 2.0,
                        right: cx + r + 2.0,
                        bottom: cy + r + 2.0,
                    },
                    geometricMask: ManuallyDrop::new(Some(geo_base.clone())),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: mat_identity(),
                    opacity: a,
                    opacityBrush: ManuallyDrop::new(None),
                    layerOptions: D2D1_LAYER_OPTIONS_NONE,
                };
                self.rt.PushLayer(&layer_params, &self.layer);
                if pal.glass_mode {
                    if let Some(bmp) = &self.backdrop_bmp {
                        self.rt.SetTransform(ui_xf);
                        let dst = D2D_RECT_F {
                            left: 0.0,
                            top: 0.0,
                            right: m.logical_w,
                            bottom: m.logical_h,
                        };
                        self.rt.DrawBitmap(
                            bmp,
                            Some(&dst),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                        self.rt.SetTransform(xf);
                    }
                }
                self.brush.SetColor(&pal.panel_fill);
                self.rt.FillGeometry(&geo_base, &self.brush, None);
                if hovered {
                    self.brush.SetColor(&pal.panel_row_hover);
                    self.rt.FillGeometry(&geo_base, &self.brush, None);
                }
                self.rt.PopLayer();
                let _ = ManuallyDrop::into_inner(layer_params.geometricMask);
                let _ = ManuallyDrop::into_inner(layer_params.opacityBrush);
            }
            let rim = if hovered {
                scale_alpha(pal.ink, 0.65 * a)
            } else {
                scale_alpha(pal.panel_bevel_top, 0.72 * a)
            };
            self.brush.SetColor(&rim);
            self.rt
                .DrawEllipse(&el, &self.brush, if hovered { 1.35 } else { 1.0 }, None);
        };

        // 1. 绘制内侧「← 返回」液态玻璃胶囊
        let (bl, bt, br, bb) = dd.back_rect;
        let back_rect_d2d = D2D_RECT_F {
            left: bl,
            top: bt,
            right: br,
            bottom: bb,
        };
        draw_glass_pill(back_rect_d2d, (bb - bt) * 0.5, state.hovered_drilldown_back, alpha, base_xf);
        self.rt.SetTransform(base_xf);
        self.brush.SetColor(&scale_alpha(pal.ink, 0.92 * alpha));
        let back_txt = HSTRING::from("← 返回");
        self.rt.DrawText(
            back_txt.as_wide(),
            &self.fmt_fallback,
            &back_rect_d2d,
            &self.brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
        );

        // 2. 绘制当前主槽位圆形大锚点气泡（再次点击即可直接切回/启动主应用）
        let anchor_scale = if state.hovered_drilldown_anchor { 1.07 } else { 1.0 };
        let anchor_xf = mat_mul(
            mat_scale_around(anchor_scale, dd.anchor_cx, dd.anchor_cy),
            *base_xf,
        );
        draw_glass_circle(
            dd.anchor_cx,
            dd.anchor_cy,
            dd.anchor_r,
            state.hovered_drilldown_anchor,
            alpha,
            &anchor_xf,
        );
        self.rt.SetTransform(&anchor_xf);
        if let Some(parent_slot) = state
            .expanded_parent_id
            .as_deref()
            .and_then(|pid| state.slots.iter().find(|s| s.id == pid))
        {
            let icon_sz = 28.0f32;
            let icon_rc = D2D_RECT_F {
                left: dd.anchor_cx - icon_sz * 0.5,
                top: dd.anchor_cy - icon_sz * 0.5,
                right: dd.anchor_cx + icon_sz * 0.5,
                bottom: dd.anchor_cy + icon_sz * 0.5,
            };
            if let Some(bmp) = WheelState::slot_icon_target(parent_slot)
                .and_then(|p| self.pick_icon_bitmap(&p, pal.is_dark))
            {
                self.rt.DrawBitmap(
                    bmp,
                    Some(&icon_rc),
                    alpha,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
            // 主锚点下方极轻盈标注主应用名（提示可再点锚点直达）
            self.rt.SetTransform(base_xf);
            let name_rc = D2D_RECT_F {
                left: dd.anchor_cx - 48.0,
                top: dd.anchor_cy + dd.anchor_r + 5.0,
                right: dd.anchor_cx + 48.0,
                bottom: dd.anchor_cy + dd.anchor_r + 22.0,
            };
            self.brush.SetColor(&scale_alpha(pal.ink_muted, 0.85 * alpha));
            let nw = HSTRING::from(parent_slot.label.as_str());
            self.rt.DrawText(
                nw.as_wide(),
                &self.fmt_fallback,
                &name_rc,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        // 3. 绘制外侧扇形弧子气泡 + 水平液态玻璃文字标签
        let dir_sign = if dd.expand_right { 1.0f32 } else { -1.0f32 };
        let push_base = (1.0 - eased) * 10.0 * dir_sign;

        for (i, b) in dd.bubbles.iter().enumerate() {
            let Some(item) = state.outer_items.get(b.index) else {
                continue;
            };
            let edit_ref = state.edit.as_ref().filter(|ed| {
                matches!(
                    item,
                    OuterItemKind::ChildSlot { child_id, .. } if child_id == &ed.slot_id
                )
            });
            let is_editing = edit_ref.is_some();
            let is_hovered = state.hovered_outer_idx == Some(b.index);
            let hover_nudge = if is_hovered || is_editing { 3.5 * dir_sign } else { 0.0 };
            let row_xf = mat_mul(mat_translate(-push_base + hover_nudge, 0.0), *base_xf);

            // 3a. 圆形图标气泡
            draw_glass_circle(
                b.bubble_cx,
                b.bubble_cy,
                b.bubble_r,
                is_hovered || is_editing,
                alpha,
                &row_xf,
            );
            self.rt.SetTransform(&row_xf);

            match item {
                OuterItemKind::Window {
                    is_foreground,
                    is_minimized,
                    ..
                } => {
                    if *is_minimized {
                        self.brush.SetColor(&scale_alpha(pal.ink_muted, 0.80 * alpha));
                        self.rt.DrawEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F {
                                    x: b.bubble_cx,
                                    y: b.bubble_cy,
                                },
                                radiusX: 5.0,
                                radiusY: 5.0,
                            },
                            &self.brush,
                            1.5,
                            None,
                        );
                    } else {
                        let a_dot = if *is_foreground { 0.96 } else { 0.62 };
                        self.brush.SetColor(&scale_alpha(pal.running_dot, a_dot * alpha));
                        self.rt.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F {
                                    x: b.bubble_cx,
                                    y: b.bubble_cy,
                                },
                                radiusX: 5.2,
                                radiusY: 5.2,
                            },
                            &self.brush,
                        );
                    }
                }
                OuterItemKind::ChildSlot {
                    target_path,
                    running_windows,
                    ..
                } => {
                    let isz = 21.0f32;
                    let irc = D2D_RECT_F {
                        left: b.bubble_cx - isz * 0.5,
                        top: b.bubble_cy - isz * 0.5,
                        right: b.bubble_cx + isz * 0.5,
                        bottom: b.bubble_cy + isz * 0.5,
                    };
                    if let Some(bmp) = target_path
                        .as_deref()
                        .and_then(|p| self.pick_icon_bitmap(p, pal.is_dark))
                    {
                        self.rt.DrawBitmap(
                            bmp,
                            Some(&irc),
                            alpha,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                    }
                    if !running_windows.is_empty() {
                        self.brush.SetColor(&scale_alpha(pal.running_dot, 0.90 * alpha));
                        self.rt.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F {
                                    x: b.bubble_cx,
                                    y: b.bubble_cy + b.bubble_r - 3.0,
                                },
                                radiusX: 1.8,
                                radiusY: 1.8,
                            },
                            &self.brush,
                        );
                    }
                }
            }

            // 3b. 水平液态玻璃文字标签胶囊
            let lbl_rc = D2D_RECT_F {
                left: b.label_left,
                top: b.label_top,
                right: b.label_right,
                bottom: b.label_bottom,
            };
            draw_glass_pill(lbl_rc, 11.0, is_hovered || is_editing, alpha, &row_xf);
            self.rt.SetTransform(&row_xf);

            if is_editing {
                let rr = D2D1_ROUNDED_RECT {
                    rect: lbl_rc,
                    radiusX: 11.0,
                    radiusY: 11.0,
                };
                self.brush.SetColor(&scale_alpha(pal.ink, 0.92 * alpha));
                self.rt.DrawRoundedRectangle(&rr, &self.brush, 1.35, None);
            }

            if let Some(ed) = edit_ref {
                let text_left = b.label_left + 11.0;
                let text_right = (b.label_right - 10.0).max(text_left + 20.0);
                let text_w = (text_right - text_left).max(16.0);
                let lbl_h = (b.label_bottom - b.label_top).max(16.0);
                let lbl_cy = 0.5 * (b.label_top + b.label_bottom);

                let display_text = if ed.ime_comp.is_empty() {
                    ed.text.clone()
                } else {
                    let split_byte = ed
                        .text
                        .char_indices()
                        .nth(ed.cursor_chars)
                        .map(|(idx, _)| idx)
                        .unwrap_or(ed.text.len());
                    let mut combined = String::with_capacity(ed.text.len() + ed.ime_comp.len());
                    combined.push_str(&ed.text[..split_byte]);
                    combined.push_str(&ed.ime_comp);
                    combined.push_str(&ed.text[split_byte..]);
                    combined
                };

                let wide = HSTRING::from(display_text.as_str());
                if let Ok(layout) = self.dwrite_factory.CreateTextLayout(
                    wide.as_wide(),
                    &self.fmt_row,
                    text_w,
                    lbl_h,
                ) {
                    if ed.select_all && !display_text.is_empty() {
                        let mut metrics = Default::default();
                        if layout.GetMetrics(&mut metrics).is_ok() {
                            self.brush.SetColor(&scale_alpha(pal.ink, 0.16 * alpha));
                            self.rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: D2D_RECT_F {
                                        left: text_left - 1.5,
                                        top: lbl_cy - 8.5,
                                        right: (text_left
                                            + metrics.widthIncludingTrailingWhitespace
                                            + 1.5)
                                            .min(text_right),
                                        bottom: lbl_cy + 8.5,
                                    },
                                    radiusX: 3.0,
                                    radiusY: 3.0,
                                },
                                &self.brush,
                            );
                        }
                    }

                    if pal.glass_mode && pal.is_dark {
                        self.brush.SetColor(&rgba(0.0, 0.0, 0.0, 0.52 * alpha));
                        self.rt.DrawTextLayout(
                            D2D_POINT_2F {
                                x: text_left,
                                y: b.label_top + 0.8,
                            },
                            &layout,
                            &self.brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        );
                    }
                    self.brush.SetColor(&scale_alpha(pal.ink, 0.96 * alpha));
                    self.rt.DrawTextLayout(
                        D2D_POINT_2F {
                            x: text_left,
                            y: b.label_top,
                        },
                        &layout,
                        &self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    );

                    let comp_start_u16 = ed
                        .text
                        .chars()
                        .take(ed.cursor_chars)
                        .map(|c| c.len_utf16())
                        .sum::<usize>();
                    let comp_len_u16 = ed.ime_comp.encode_utf16().count();
                    let comp_end_u16 = comp_start_u16 + comp_len_u16;

                    if comp_len_u16 > 0 {
                        let mut sx = 0.0f32;
                        let mut sy = 0.0f32;
                        let mut ex = 0.0f32;
                        let mut ey = 0.0f32;
                        let mut hm1 = Default::default();
                        let mut hm2 = Default::default();
                        let _ = layout.HitTestTextPosition(
                            comp_start_u16 as u32,
                            false,
                            &mut sx,
                            &mut sy,
                            &mut hm1,
                        );
                        let _ = layout.HitTestTextPosition(
                            comp_end_u16 as u32,
                            false,
                            &mut ex,
                            &mut ey,
                            &mut hm2,
                        );
                        let ul_left = (text_left + sx).clamp(text_left, text_right - 1.0);
                        let ul_right = (text_left + ex).clamp(ul_left, text_right - 1.0);
                        if ul_right > ul_left + 0.5 {
                            self.brush.SetColor(&scale_alpha(pal.ink, 0.85 * alpha));
                            self.rt.DrawLine(
                                D2D_POINT_2F {
                                    x: ul_left,
                                    y: lbl_cy + 7.5,
                                },
                                D2D_POINT_2F {
                                    x: ul_right,
                                    y: lbl_cy + 7.5,
                                },
                                &self.brush,
                                1.2,
                                None,
                            );
                        }
                    }

                    if ed.blink_phase < 0.55 {
                        let mut cx = 0.0f32;
                        let mut cy = 0.0f32;
                        let mut hm = Default::default();
                        let _ = layout.HitTestTextPosition(
                            comp_end_u16 as u32,
                            false,
                            &mut cx,
                            &mut cy,
                            &mut hm,
                        );
                        let px = (text_left + cx).min(text_right - 1.0);
                        self.brush.SetColor(&scale_alpha(pal.ink, alpha));
                        self.rt.DrawLine(
                            D2D_POINT_2F {
                                x: px,
                                y: lbl_cy - 8.0,
                            },
                            D2D_POINT_2F {
                                x: px,
                                y: lbl_cy + 8.0,
                            },
                            &self.brush,
                            1.4,
                            None,
                        );
                    }
                }
            } else {
                let (text, is_min) = match item {
                    OuterItemKind::Window {
                        title,
                        is_minimized,
                        ..
                    } => (title.as_str(), *is_minimized),
                    OuterItemKind::ChildSlot { label, .. } => (label.as_str(), false),
                };
                let mut text_right = b.label_right - 10.0;
                if is_min {
                    let tag_w = 34.0;
                    let tag_rc = D2D_RECT_F {
                        left: b.label_right - tag_w - 8.0,
                        top: b.label_top,
                        right: b.label_right - 8.0,
                        bottom: b.label_bottom,
                    };
                    self.brush.SetColor(&scale_alpha(pal.ink_muted, 0.72 * alpha));
                    let tw = HSTRING::from("最小化");
                    self.rt.DrawText(
                        tw.as_wide(),
                        &self.fmt_row_tag,
                        &tag_rc,
                        &self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );
                    text_right = b.label_right - tag_w - 12.0;
                }
                let text_rc = D2D_RECT_F {
                    left: b.label_left + 11.0,
                    top: b.label_top,
                    right: text_right.max(b.label_left + 20.0),
                    bottom: b.label_bottom,
                };
                self.brush.SetColor(&scale_alpha(
                    if is_min { pal.ink_muted } else { pal.ink },
                    0.94 * alpha,
                ));
                let w_txt = HSTRING::from(text);
                self.rt.DrawText(
                    w_txt.as_wide(),
                    &self.fmt_row,
                    &text_rc,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            let _ = i;
        }

        // 4. 多页圆点指示
        if state.outer_arc.total_outer_pages > 1 {
            self.rt.SetTransform(base_xf);
            let total_p = state.outer_arc.total_outer_pages;
            let cur_p = state.outer_arc.outer_page;
            if let Some(last_b) = dd.bubbles.last() {
                let cx = (last_b.label_left + last_b.label_right) * 0.5;
                let py = last_b.label_bottom + 14.0;
                let step = 8.0f32;
                let start_x = cx - ((total_p as f32 - 1.0) * 0.5) * step;
                for p in 0..total_p {
                    let active = p == cur_p;
                    let col = if active { pal.ink } else { pal.ink_muted };
                    self.brush
                        .SetColor(&scale_alpha(col, if active { 0.90 } else { 0.36 }) );
                    let dr = if active { 2.4 } else { 1.7 };
                    self.rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F {
                                x: start_x + p as f32 * step,
                                y: py,
                            },
                            radiusX: dr,
                            radiusY: dr,
                        },
                        &self.brush,
                    );
                }
            }
        }

        self.rt.SetTransform(base_xf);
    }

    /// 同心外环（OrbitalArc）弯曲扇环切片渲染：
    /// 紧贴主圆环外沿以平滑圆角弯曲扇环（`ID2D1PathGeometry`）展开，
    /// 裁剪透出真桌面散焦液态玻璃或纯净纸面底色，叠加受光亮边、柔和投影与悬停微外推；
    /// 扇环内沿圆弧排布图标/运行状态点与逐字切向弯曲文本（下半弧智能翻转防倒立），
    /// 原地重命名态在弧中点叠加紧凑水平编辑浮条。
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_orbital_arc(
        &self,
        state: &WheelState,
        orbital: &OrbitalArcLayout,
        pal: &ThemePalette,
        global_alpha: f32,
        base_xf: &Matrix3x2,
        ui_xf: &Matrix3x2,
    ) {
        let t = state.outer_open_progress.clamp(0.0, 1.0);
        let eased = ease_out_cubic(t);
        let base_alpha = eased * global_alpha;
        if base_alpha <= 0.01 {
            return;
        }

        let m = state.metrics;
        let (sr, sg, sb) = pal.shadow_rgb;

        let mut editing_overlay: Option<(
            OuterCapsuleLayout,
            &OuterItemKind,
            &crate::engine::state::InlineEditState,
            f32,
        )> = None;

        for (local_i, sec) in orbital.sectors.iter().enumerate() {
            let Some(item) = state.outer_items.get(sec.index) else {
                continue;
            };

            // 极轻盈微错峰淡入（总延迟不超过 0.14，保持 0ms 响应感）
            let delay = (local_i as f32 * 0.022).min(0.14);
            let local_t = ((t - delay) / (1.0 - delay).max(0.2)).clamp(0.0, 1.0);
            let local_eased = ease_out_cubic(local_t);
            let alpha = local_eased * global_alpha;
            if alpha <= 0.01 {
                continue;
            }

            let is_hovered = state.hovered_outer_idx == Some(sec.index);
            let edit_ref = state.edit.as_ref().filter(|ed| {
                matches!(
                    item,
                    OuterItemKind::ChildSlot { child_id, .. } if child_id == &ed.slot_id
                )
            });
            let is_editing = edit_ref.is_some();

            // 紧贴主环微径向展开 + 悬停柔和外推（~2.5px）
            let pop_pull = (1.0 - local_eased) * 5.5;
            let hover_push = if is_hovered || is_editing { 2.5 } else { 0.0 };
            let r_in = (sec.r_in + hover_push - pop_pull).max(m.ring_outer_radius() - 1.0);
            let r_out = r_in + (sec.r_out - sec.r_in);
            let r_mid = 0.5 * (r_in + r_out);

            let Some(geo) = self.build_rounded_annular_sector_geometry(
                m.center_x,
                m.center_y,
                r_in,
                r_out,
                sec.start_angle,
                sec.end_angle,
                8.0,
            ) else {
                continue;
            };
            let geo_base: ID2D1Geometry = geo.cast().unwrap();

            // 1. 柔和投影
            let shadow_xf = mat_mul(mat_translate(0.0, 2.5), *base_xf);
            self.rt.SetTransform(&shadow_xf);
            self.brush.SetColor(&rgba(
                sr,
                sg,
                sb,
                pal.panel_shadow_alpha * if is_hovered { 0.68 } else { 0.50 } * alpha,
            ));
            self.rt.FillGeometry(&geo_base, &self.brush, None);

            // 2. 液态玻璃散焦裁剪 / 纯净纸面主体
            self.rt.SetTransform(base_xf);
            let layer_bounds = D2D_RECT_F {
                left: (m.center_x - r_out - 6.0).max(0.0),
                top: (m.center_y - r_out - 6.0).max(0.0),
                right: (m.center_x + r_out + 6.0).min(m.logical_w),
                bottom: (m.center_y + r_out + 6.0).min(m.logical_h),
            };
            let layer_params = D2D1_LAYER_PARAMETERS {
                contentBounds: layer_bounds,
                geometricMask: ManuallyDrop::new(Some(geo_base.clone())),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: mat_identity(),
                opacity: alpha,
                opacityBrush: ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS_NONE,
            };
            self.rt.PushLayer(&layer_params, &self.layer);

            if pal.glass_mode {
                if let Some(bmp) = &self.backdrop_bmp {
                    self.rt.SetTransform(ui_xf);
                    let dst = D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: m.logical_w,
                        bottom: m.logical_h,
                    };
                    self.rt.DrawBitmap(
                        bmp,
                        Some(&dst),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                    self.rt.SetTransform(base_xf);
                }
            }

            self.brush.SetColor(&pal.panel_fill);
            self.rt.FillGeometry(&geo_base, &self.brush, None);
            if is_hovered || is_editing {
                self.brush.SetColor(&pal.panel_row_hover);
                self.rt.FillGeometry(&geo_base, &self.brush, None);
            }

            // 2.5 扇环内部（在几何裁剪层内绘制）：沿圆弧排列图标/运行状态点与逐字切向弯曲文本，
            // 保证字符与图标严格裁剪在圆角扇环内、永不探出边界，且与主体淡入透明度一致。
            if !is_editing {
                // 下半弧智能翻转阅读方向（保证所有文字永不倒立）
                let flip_bottom = sec.mid_angle.sin() > 0.15;
                let usable_arc = (sec.arc_span * r_mid - 16.0).max(12.0);
                let (label_str, is_window, icon_path, is_fg, is_min) = match item {
                    OuterItemKind::Window {
                        title,
                        is_foreground,
                        is_minimized,
                        ..
                    } => (title.as_str(), true, None, *is_foreground, *is_minimized),
                    OuterItemKind::ChildSlot {
                        label,
                        icon_path,
                        target_path,
                        running_windows,
                        ..
                    } => (
                        label.as_str(),
                        false,
                        icon_path.as_deref().or(target_path.as_deref()),
                        !running_windows.is_empty(),
                        false,
                    ),
                };

                let icon_w = if is_window { 7.0f32 } else { 16.0f32 };
                let icon_gap = if is_window { 5.0f32 } else { 4.5f32 };
                let icon_block_w = icon_w + icon_gap;
                let max_text_arc = (usable_arc - icon_block_w).max(0.0);

                // 按可用弧长收集要渲染的字符（使用 DirectWrite 精确单字宽度 + 缓存，消除中英/窄字母字距不均）
                let all_chars: Vec<(char, f32)> = label_str
                    .chars()
                    .map(|ch| (ch, self.measure_arc_char_width(ch)))
                    .collect();
                let full_text_w: f32 = all_chars.iter().map(|&(_, w)| w).sum();
                let mut draw_chars: Vec<(char, f32)> = Vec::with_capacity(all_chars.len());
                if full_text_w <= max_text_arc + 0.5 {
                    draw_chars = all_chars;
                } else if max_text_arc >= 9.5 {
                    let ellipsis_w = self.measure_arc_char_width('…');
                    let limit = (max_text_arc - ellipsis_w).max(0.0);
                    let mut acc = 0.0f32;
                    for (ch, w) in all_chars {
                        if acc + w > limit {
                            break;
                        }
                        draw_chars.push((ch, w));
                        acc += w;
                    }
                    draw_chars.push(('…', ellipsis_w));
                }
                let text_arc_w: f32 = draw_chars.iter().map(|&(_, w)| w).sum();
                let content_arc = if draw_chars.is_empty() {
                    icon_w
                } else {
                    icon_block_w + text_arc_w
                };

                let arc_offset_to_angle = |s_px: f32| -> f32 {
                    if flip_bottom {
                        sec.mid_angle - s_px / r_mid.max(40.0)
                    } else {
                        sec.mid_angle + s_px / r_mid.max(40.0)
                    }
                };

                let mut s_cursor = -content_arc * 0.5;
                let icon_angle = arc_offset_to_angle(s_cursor + icon_w * 0.5);
                let ix = m.center_x + icon_angle.cos() * r_mid;
                let iy = m.center_y + icon_angle.sin() * r_mid;

                self.rt.SetTransform(base_xf);
                if is_window {
                    let dot_r = if is_fg { 3.2 } else { 2.5 };
                    let dot_alpha = if is_min { 0.42 } else if is_fg { 0.96 } else { 0.72 };
                    self.brush.SetColor(&scale_alpha(pal.running_dot, dot_alpha));
                    self.rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: ix, y: iy },
                            radiusX: dot_r,
                            radiusY: dot_r,
                        },
                        &self.brush,
                    );
                } else {
                    let icon_half = icon_w * 0.5;
                    let dst = D2D_RECT_F {
                        left: ix - icon_half,
                        top: iy - icon_half,
                        right: ix + icon_half,
                        bottom: iy + icon_half,
                    };
                    if let Some(bmp) =
                        icon_path.and_then(|p| self.pick_icon_bitmap(p, pal.is_dark))
                    {
                        self.rt.DrawBitmap(
                            bmp,
                            Some(&dst),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                    } else {
                        self.brush.SetColor(&scale_alpha(pal.ink_muted, 0.24));
                        self.rt.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F { x: ix, y: iy },
                                radiusX: icon_half,
                                radiusY: icon_half,
                            },
                            &self.brush,
                        );
                    }
                    if is_fg {
                        self.brush.SetColor(&scale_alpha(pal.running_dot, 0.90));
                        self.rt.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F {
                                    x: ix + icon_half - 1.5,
                                    y: iy + icon_half - 1.5,
                                },
                                radiusX: 2.0,
                                radiusY: 2.0,
                            },
                            &self.brush,
                        );
                    }
                }

                s_cursor += icon_block_w;
                let text_color = if is_hovered {
                    pal.ink
                } else if is_min {
                    scale_alpha(pal.ink_muted, 0.85)
                } else {
                    scale_alpha(pal.ink, 0.92)
                };
                self.brush.SetColor(&text_color);

                for (ch, cw) in draw_chars {
                    let ch_angle = arc_offset_to_angle(s_cursor + cw * 0.5);
                    s_cursor += cw;
                    if ch.is_whitespace() {
                        continue;
                    }
                    let px = m.center_x + ch_angle.cos() * r_mid;
                    let py = m.center_y + ch_angle.sin() * r_mid;
                    let rot = if flip_bottom {
                        ch_angle - std::f32::consts::FRAC_PI_2
                    } else {
                        ch_angle + std::f32::consts::FRAC_PI_2
                    };
                    let ch_xf =
                        mat_mul(mat_mul(mat_rotate(rot), mat_translate(px, py)), *base_xf);
                    self.rt.SetTransform(&ch_xf);
                    let mut buf = [0u16; 2];
                    let slice = ch.encode_utf16(&mut buf);
                    let box_half_w = (cw * 0.95).max(8.0);
                    self.rt.DrawText(
                        slice,
                        &self.fmt_arc_char,
                        &D2D_RECT_F {
                            left: -box_half_w,
                            top: -10.0,
                            right: box_half_w,
                            bottom: 10.0,
                        },
                        &self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                self.rt.SetTransform(base_xf);
            }

            self.rt.PopLayer();
            let _ = ManuallyDrop::into_inner(layer_params.geometricMask);
            let _ = ManuallyDrop::into_inner(layer_params.opacityBrush);

            // 3. 细腻受光亮边 + 外轮廓（悬停/编辑单色高亮描边）
            let bevel_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: scale_alpha(pal.panel_bevel_top, 0.90 * alpha),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.45,
                    color: scale_alpha(pal.panel_bevel_top, 0.22 * alpha),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: scale_alpha(pal.panel_bevel_bottom, 0.72 * alpha),
                },
            ];
            if let Some(inner_geo) = self.build_rounded_annular_sector_geometry(
                m.center_x,
                m.center_y,
                r_in + 0.7,
                r_out - 0.7,
                sec.start_angle + 0.7 / r_mid.max(40.0),
                sec.end_angle - 0.7 / r_mid.max(40.0),
                7.2,
            ) {
                if let Some(bevel_brush) = self.make_linear_brush(
                    D2D_POINT_2F {
                        x: m.center_x,
                        y: m.center_y - r_out,
                    },
                    D2D_POINT_2F {
                        x: m.center_x,
                        y: m.center_y + r_out,
                    },
                    &bevel_stops,
                ) {
                    self.rt.DrawGeometry(&inner_geo, &bevel_brush, 0.95, None);
                }
            }

            let outer_rim = if is_editing {
                scale_alpha(pal.ink, 0.92 * alpha)
            } else if is_hovered {
                scale_alpha(pal.ink, 0.62 * alpha)
            } else {
                scale_alpha(pal.panel_outer_rim, alpha)
            };
            self.brush.SetColor(&outer_rim);
            self.rt.DrawGeometry(
                &geo_base,
                &self.brush,
                if is_editing {
                    1.4
                } else if is_hovered {
                    1.2
                } else {
                    0.9
                },
                None,
            );

            // 若当前切片处于原地重命名态，稍后在顶层居中叠加水平编辑浮条，避免被相邻切片压住
            if let Some(ed) = edit_ref {
                let cx = m.center_x + sec.mid_angle.cos() * r_mid;
                let cy = m.center_y + sec.mid_angle.sin() * r_mid;
                let (clamped_cx, clamped_cy, edit_w, edit_h) =
                    orbital_edit_overlay_rect(cx, cy, m.logical_w, m.logical_h);
                editing_overlay = Some((
                    OuterCapsuleLayout {
                        index: sec.index,
                        ring_layer: 0,
                        radius: r_mid,
                        theta_rad: sec.mid_angle,
                        angle_rad: 0.0,
                        cx: clamped_cx,
                        cy: clamped_cy,
                        w: edit_w,
                        h: edit_h,
                    },
                    item,
                    ed,
                    alpha,
                ));
            }
        }

        // 5. 若某切片正处于原地重命名态，在其弧中点顶层叠加紧凑水平编辑浮条
        if let Some((edit_cap, item, ed, alpha)) = editing_overlay {
            self.rt.SetTransform(base_xf);
            let left = edit_cap.cx - edit_cap.w * 0.5;
            let top = edit_cap.cy - edit_cap.h * 0.5;
            let right = edit_cap.cx + edit_cap.w * 0.5;
            let bottom = edit_cap.cy + edit_cap.h * 0.5;
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left,
                    top,
                    right,
                    bottom,
                },
                radiusX: 15.0,
                radiusY: 15.0,
            };
            self.brush
                .SetColor(&rgba(sr, sg, sb, pal.panel_shadow_alpha * 0.78 * alpha));
            self.rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: left - 0.5,
                        top: top + 2.5,
                        right: right + 0.5,
                        bottom: bottom + 4.5,
                    },
                    radiusX: 15.5,
                    radiusY: 15.5,
                },
                &self.brush,
            );
            self.brush
                .SetColor(&scale_alpha(pal.panel_fill, 0.98 * alpha));
            self.rt.FillRoundedRectangle(&rr, &self.brush);
            self.brush.SetColor(&scale_alpha(pal.ink, 0.92 * alpha));
            self.rt.DrawRoundedRectangle(&rr, &self.brush, 1.35, None);
            self.draw_capsule_inner_content(&edit_cap, item, true, Some(ed), pal, alpha, 3.0);
        }

        // 6. 多页轻盈页码提示（位于外环外侧锚点）
        if state.outer_arc.total_outer_pages > 1 {
            self.rt.SetTransform(base_xf);
            let (px, py) = orbital.page_indicator_pos;
            let pill_w = 42.0f32;
            let pill_h = 18.0f32;
            let pill_rc = D2D_RECT_F {
                left: px - pill_w * 0.5,
                top: py - pill_h * 0.5,
                right: px + pill_w * 0.5,
                bottom: py + pill_h * 0.5,
            };
            let pill_rr = D2D1_ROUNDED_RECT {
                rect: pill_rc,
                radiusX: pill_h * 0.5,
                radiusY: pill_h * 0.5,
            };
            self.brush
                .SetColor(&scale_alpha(pal.panel_fill, 0.92 * base_alpha));
            self.rt.FillRoundedRectangle(&pill_rr, &self.brush);
            self.brush
                .SetColor(&scale_alpha(pal.panel_outer_rim, base_alpha));
            self.rt
                .DrawRoundedRectangle(&pill_rr, &self.brush, 0.85, None);

            let page_txt = HSTRING::from(format!(
                "{}/{}",
                state.outer_arc.outer_page + 1,
                state.outer_arc.total_outer_pages
            ));
            self.brush
                .SetColor(&scale_alpha(pal.ink_muted, 0.92 * base_alpha));
            self.rt.DrawText(
                page_txt.as_wide(),
                &self.fmt_toast,
                &pill_rc,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        self.rt.SetTransform(base_xf);
    }

    /// 悬浮侧翼光学浮岛（Adaptive Optical Island）：
    /// - 大圆角（17px）光学磨砂/纸面浮岛，彻底告别右键菜单尖角方框感；
    /// - 首次展开沿主槽位极角方向轻盈推展 10px 淡入，切换主应用时通过 `panel_morph_rect` 平滑游走变形；
    /// - 1~2 项同类型自动进入「无顶栏超轻盈紧凑浮岛」，>= 3 项或混合窗口+子应用舒展为完整浮岛；
    /// - 内部行支持极轻盈微错峰淡入与 10px 大圆角柔和单色选中胶囊。
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_satellite_panel(
        &self,
        state: &WheelState,
        panel: &OuterPanelRect,
        pal: &ThemePalette,
        global_alpha: f32,
        base_xf: &Matrix3x2,
        ui_xf: &Matrix3x2,
    ) {
        let t = state.outer_open_progress.clamp(0.0, 1.0);
        let eased = ease_out_cubic(t);
        let alpha = eased * global_alpha;
        if alpha <= 0.01 {
            return;
        }

        // 取当前 Morph 插值外框（首次展开直接等于 target，切换主槽位时丝滑游走变形）
        let (ml, mt, mw, mh) = state.panel_morph_rect.unwrap_or((
            panel.left,
            panel.top,
            panel.right - panel.left,
            panel.bottom - panel.top,
        ));
        let mr = ml + mw;
        let mb = mt + mh;
        let morph_dx = ml - panel.left;
        let morph_dy = mt - panel.top;

        // 展开时沿停靠法向仅做 4px 极克制原地微推展，稳重不晃眼
        let slide_dist = (1.0 - eased) * 4.0;
        let dx = -panel.slide_dir.0 * slide_dist;
        let dy = -panel.slide_dir.1 * slide_dist;
        let panel_xf = mat_mul(mat_translate(dx, dy), *base_xf);
        self.rt.SetTransform(&panel_xf);

        let m = state.metrics;
        let radius = if panel.is_compact { 16.0f32 } else { 17.5f32 };
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: ml,
                top: mt,
                right: mr,
                bottom: mb,
            },
            radiusX: radius,
            radiusY: radius,
        };

        // 1. 双层柔和弥散投影
        let (sr, sg, sb) = pal.shadow_rgb;
        self.brush
            .SetColor(&rgba(sr, sg, sb, pal.panel_shadow_alpha * 0.45 * alpha));
        self.rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: ml - 2.5,
                    top: mt + 6.5,
                    right: mr + 2.5,
                    bottom: mb + 11.0,
                },
                radiusX: radius + 2.5,
                radiusY: radius + 2.5,
            },
            &self.brush,
        );
        self.brush
            .SetColor(&rgba(sr, sg, sb, pal.panel_shadow_alpha * 0.68 * alpha));
        self.rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: ml,
                    top: mt + 2.5,
                    right: mr,
                    bottom: mb + 4.5,
                },
                radiusX: radius,
                radiusY: radius,
            },
            &self.brush,
        );

        // 2. 浮岛主体（纯净纸面 / 屏幕锁死真桌面模糊液态玻璃 + 顶部受光光泽）
        if let Ok(rr_geo) = self.d2d_factory.CreateRoundedRectangleGeometry(&rr) {
            let geo_base: ID2D1Geometry = rr_geo.cast().unwrap();
            let layer_params = D2D1_LAYER_PARAMETERS {
                contentBounds: D2D_RECT_F {
                    left: ml - 2.0,
                    top: mt - 2.0,
                    right: mr + 2.0,
                    bottom: mb + 2.0,
                },
                geometricMask: ManuallyDrop::new(Some(geo_base.clone())),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: mat_identity(),
                opacity: alpha,
                opacityBrush: ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS_NONE,
            };
            self.rt.PushLayer(&layer_params, &self.layer);

            if pal.glass_mode {
                if let Some(bmp) = &self.backdrop_bmp {
                    self.rt.SetTransform(ui_xf);
                    let dst = D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: m.logical_w,
                        bottom: m.logical_h,
                    };
                    self.rt.DrawBitmap(
                        bmp,
                        Some(&dst),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                    self.rt.SetTransform(&panel_xf);
                }
            }

            self.brush.SetColor(&pal.panel_fill);
            self.rt.FillGeometry(&geo_base, &self.brush, None);

            if pal.glass_mode && pal.panel_sheen_top.a > 0.001 {
                let sheen_stops = [
                    D2D1_GRADIENT_STOP {
                        position: 0.0,
                        color: pal.panel_sheen_top,
                    },
                    D2D1_GRADIENT_STOP {
                        position: 0.44,
                        color: rgba(1.0, 1.0, 1.0, 0.0),
                    },
                ];
                if let Some(sbrush) = self.make_linear_brush(
                    D2D_POINT_2F { x: ml, y: mt },
                    D2D_POINT_2F { x: ml, y: mb },
                    &sheen_stops,
                ) {
                    self.rt.FillGeometry(&geo_base, &sbrush, None);
                }
            }

            // 内部内容按 Morph 后的浮岛裁剪绘制，确保变形过渡期间内容绝不溢出外框
            let content_xf = mat_mul(mat_translate(morph_dx, morph_dy), panel_xf);
            self.rt.SetTransform(&content_xf);

            // 3. 完整浮岛顶部微标题行（紧凑浮岛跳过顶栏，极致轻盈）
            if !panel.is_compact && panel.header_height > 0.0 {
                let (title_text, meta_text) = if state.expanded_parent_id.as_deref()
                    == Some(HUB_RECOMMEND_PARENT_ID)
                {
                    (
                        "此刻建议".to_string(),
                        format!("{} 项", state.recommendations.len()),
                    )
                } else {
                    state
                        .expanded_parent_id
                        .as_deref()
                        .and_then(|pid| state.slots.iter().find(|s| s.id == pid))
                        .map(|slot| {
                            let wins = state.window_map.get(&slot.id).map(|v| v.len()).unwrap_or(0);
                            let kids = slot.children.len();
                            let meta = match (wins, kids) {
                                (w, c) if w > 0 && c > 0 => format!("{w} 窗 · {c} 项"),
                                (w, 0) if w > 0 => format!("{w} 窗"),
                                (0, c) if c > 0 => format!("{c}"),
                                _ => String::new(),
                            };
                            (slot.label.clone(), meta)
                        })
                        .unwrap_or_default()
                };

                let header_rect_left = panel.left + 14.0;
                let header_rect_right = panel.right - 14.0;
                let meta_w = if meta_text.is_empty() { 0.0 } else { 62.0 };
                let title_rect = D2D_RECT_F {
                    left: header_rect_left,
                    top: panel.top + 3.5,
                    right: (header_rect_right - meta_w).max(header_rect_left + 40.0),
                    bottom: panel.top + panel.header_height - 2.0,
                };
                self.brush.SetColor(&scale_alpha(pal.ink, 0.88));
                let title_w = HSTRING::from(title_text);
                self.rt.DrawText(
                    title_w.as_wide(),
                    &self.fmt_panel_title,
                    &title_rect,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );

                if !meta_text.is_empty() {
                    let meta_rect = D2D_RECT_F {
                        left: header_rect_right - meta_w,
                        top: panel.top + 3.5,
                        right: header_rect_right,
                        bottom: panel.top + panel.header_height - 2.0,
                    };
                    self.brush.SetColor(&scale_alpha(pal.ink_muted, 0.72));
                    let mw = HSTRING::from(meta_text);
                    self.rt.DrawText(
                        mw.as_wide(),
                        &self.fmt_panel_meta,
                        &meta_rect,
                        &self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );
                }

                let hdr_line_y = panel.top + panel.header_height - 1.2;
                self.brush.SetColor(&pal.panel_divider);
                self.rt.DrawLine(
                    D2D_POINT_2F {
                        x: panel.left + 12.0,
                        y: hdr_line_y,
                    },
                    D2D_POINT_2F {
                        x: panel.right - 12.0,
                        y: hdr_line_y,
                    },
                    &self.brush,
                    0.8,
                    None,
                );
            }

            // 4. 窗口区与子应用区之间的极细 1px 分隔线
            if let Some(div_y) = panel.divider_y {
                self.brush.SetColor(&pal.panel_divider);
                self.rt.DrawLine(
                    D2D_POINT_2F {
                        x: panel.left + 13.0,
                        y: div_y,
                    },
                    D2D_POINT_2F {
                        x: panel.right - 13.0,
                        y: div_y,
                    },
                    &self.brush,
                    0.85,
                    None,
                );
            }

            // 5. 逐行绘制水平条目（带极轻盈微错峰淡入）
            let total_rows = state.outer_arc.capsules.len().max(1);
            for (row_i, cap) in state.outer_arc.capsules.iter().enumerate() {
                let Some(item) = state.outer_items.get(cap.index) else {
                    continue;
                };
                let delay = if total_rows > 1 {
                    (row_i as f32 / (total_rows - 1) as f32) * 0.16
                } else {
                    0.0
                };
                let row_alpha = ((t - delay) / (1.0 - 0.16)).clamp(0.0, 1.0);
                if row_alpha <= 0.01 {
                    continue;
                }
                let is_hovered = state.hovered_outer_idx == Some(cap.index);
                let is_editing = match (&state.edit, item) {
                    (Some(ed), OuterItemKind::ChildSlot { child_id, .. }) => {
                        ed.slot_id == *child_id
                    }
                    _ => false,
                };
                self.draw_panel_row(
                    cap,
                    item,
                    is_hovered,
                    is_editing,
                    state.edit.as_ref().filter(|_| is_editing),
                    pal,
                    row_alpha,
                );
            }

            // 6. 多页时底部极简圆点指示
            if state.outer_arc.total_outer_pages > 1 {
                let total_p = state.outer_arc.total_outer_pages;
                let cur_p = state.outer_arc.outer_page;
                let cx = (panel.left + panel.right) * 0.5;
                let py = panel.bottom - 8.5;
                let step = 8.0f32;
                let start_x = cx - ((total_p as f32 - 1.0) * 0.5) * step;
                for p in 0..total_p {
                    let active = p == cur_p;
                    let col = if active { pal.ink } else { pal.ink_muted };
                    self.brush
                        .SetColor(&scale_alpha(col, if active { 0.88 } else { 0.36 }));
                    let dr = if active { 2.4 } else { 1.7 };
                    self.rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F {
                                x: start_x + p as f32 * step,
                                y: py,
                            },
                            radiusX: dr,
                            radiusY: dr,
                        },
                        &self.brush,
                    );
                }
            }

            self.rt.SetTransform(&panel_xf);
            self.rt.PopLayer();
            let _ = ManuallyDrop::into_inner(layer_params.geometricMask);
            let _ = ManuallyDrop::into_inner(layer_params.opacityBrush);
        }

        // 7. 浮岛极细外轮廓 + 顶部 1.2px 锐利镜面丝光与底部微冷反光边（清脆光学玻璃手感）
        self.brush
            .SetColor(&scale_alpha(pal.panel_outer_rim, alpha));
        self.rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: ml - 0.3,
                    top: mt - 0.3,
                    right: mr + 0.3,
                    bottom: mb + 0.3,
                },
                radiusX: radius + 0.3,
                radiusY: radius + 0.3,
            },
            &self.brush,
            0.9,
            None,
        );
        let bevel_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: scale_alpha(pal.panel_bevel_top, alpha),
            },
            D2D1_GRADIENT_STOP {
                position: 0.22,
                color: scale_alpha(pal.panel_bevel_top, 0.30 * alpha),
            },
            D2D1_GRADIENT_STOP {
                position: 0.78,
                color: scale_alpha(pal.panel_bevel_bottom, 0.45 * alpha),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: scale_alpha(pal.panel_bevel_bottom, alpha),
            },
        ];
        if let Some(bbrush) = self.make_linear_brush(
            D2D_POINT_2F { x: ml, y: mt },
            D2D_POINT_2F { x: ml, y: mb },
            &bevel_stops,
        ) {
            self.rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: ml + 0.55,
                        top: mt + 0.55,
                        right: mr - 0.55,
                        bottom: mb - 0.55,
                    },
                    radiusX: radius - 0.55,
                    radiusY: radius - 0.55,
                },
                &bbrush,
                1.2,
                None,
            );
        }
        if pal.glass_mode {
            let inner_refract = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: scale_alpha(
                        pal.panel_bevel_top,
                        (if pal.is_dark { 0.26 } else { 0.45 }) * alpha,
                    ),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.30,
                    color: rgba(1.0, 1.0, 1.0, 0.0),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: scale_alpha(
                        pal.panel_bevel_bottom,
                        (if pal.is_dark { 0.34 } else { 0.26 }) * alpha,
                    ),
                },
            ];
            if let Some(irbrush) = self.make_linear_brush(
                D2D_POINT_2F { x: ml, y: mt },
                D2D_POINT_2F { x: ml, y: mb },
                &inner_refract,
            ) {
                self.rt.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: ml + 1.9,
                            top: mt + 1.9,
                            right: mr - 1.9,
                            bottom: mb - 1.9,
                        },
                        radiusX: (radius - 1.9).max(4.0),
                        radiusY: (radius - 1.9).max(4.0),
                    },
                    &irbrush,
                    0.75,
                    None,
                );
            }
        }

        self.rt.SetTransform(base_xf);
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_panel_row(
        &self,
        cap: &OuterCapsuleLayout,
        item: &OuterItemKind,
        is_hovered: bool,
        is_editing: bool,
        edit: Option<&crate::engine::state::InlineEditState>,
        pal: &ThemePalette,
        alpha: f32,
    ) {
        let left = cap.cx - cap.w * 0.5;
        let top = cap.cy - cap.h * 0.5;
        let right = cap.cx + cap.w * 0.5;
        let bottom = cap.cy + cap.h * 0.5;

        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left,
                top,
                right,
                bottom,
            },
            radiusX: 10.0,
            radiusY: 10.0,
        };

        if is_hovered || is_editing {
            self.brush
                .SetColor(&scale_alpha(pal.panel_row_hover, alpha));
            self.rt.FillRoundedRectangle(&rr, &self.brush);

            let stroke_col = if is_editing {
                pal.ink
            } else {
                pal.panel_row_hover_border
            };
            self.brush.SetColor(&scale_alpha(stroke_col, alpha));
            self.rt.DrawRoundedRectangle(
                &rr,
                &self.brush,
                if is_editing { 1.25 } else { 0.9 },
                None,
            );
        }

        self.draw_capsule_inner_content(cap, item, is_hovered, edit, pal, alpha, 0.0);
    }

    /// 渲染二级菜单条目内部内容（状态点/18px 高清图标、标题、最小化微标、运行点及完整原地重命名 IME 光标）。
    /// 供侧翼浮岛行（`extra_pad_x = 0.0`）与同心外环全圆角胶囊（`extra_pad_x = 3.0`）共享。
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_capsule_inner_content(
        &self,
        cap: &OuterCapsuleLayout,
        item: &OuterItemKind,
        is_hovered: bool,
        edit: Option<&crate::engine::state::InlineEditState>,
        pal: &ThemePalette,
        alpha: f32,
        extra_pad_x: f32,
    ) {
        let left = cap.cx - cap.w * 0.5 + extra_pad_x;
        let top = cap.cy - cap.h * 0.5;
        let right = cap.cx + cap.w * 0.5 - extra_pad_x;
        let bottom = cap.cy + cap.h * 0.5;

        let mut text_right = right - 10.0;
        let text_left: f32;

        match item {
            OuterItemKind::Window {
                is_foreground,
                is_minimized,
                ..
            } => {
                // 左侧窗口状态极简小圆点（前台实心、普通半实心、最小化空心细环）
                let dot_x = left + 13.0;
                let dot_y = cap.cy;
                if *is_minimized {
                    self.brush
                        .SetColor(&scale_alpha(pal.ink_muted, 0.72 * alpha));
                    self.rt.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: dot_x, y: dot_y },
                            radiusX: 2.7,
                            radiusY: 2.7,
                        },
                        &self.brush,
                        1.1,
                        None,
                    );
                    // 右侧极淡最小化微标
                    let tag_w = 34.0;
                    let tag_rect = D2D_RECT_F {
                        left: right - tag_w - 8.0,
                        top,
                        right: right - 8.0,
                        bottom,
                    };
                    self.brush
                        .SetColor(&scale_alpha(pal.ink_muted, 0.72 * alpha));
                    let tag_txt = HSTRING::from("最小化");
                    self.rt.DrawText(
                        tag_txt.as_wide(),
                        &self.fmt_row_tag,
                        &tag_rect,
                        &self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );
                    text_right = right - tag_w - 12.0;
                } else {
                    let dot_a = if *is_foreground { 0.95 } else { 0.55 };
                    self.brush
                        .SetColor(&scale_alpha(pal.running_dot, dot_a * alpha));
                    self.rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: dot_x, y: dot_y },
                            radiusX: 2.8,
                            radiusY: 2.8,
                        },
                        &self.brush,
                    );
                }
                text_left = left + 25.0;
            }
            OuterItemKind::ChildSlot {
                target_path,
                running_windows,
                ..
            } => {
                // 左侧 18px 清晰超采样图标
                let icon_sz = 18.0;
                let icon_rect = D2D_RECT_F {
                    left: left + 8.0,
                    top: cap.cy - icon_sz * 0.5,
                    right: left + 8.0 + icon_sz,
                    bottom: cap.cy + icon_sz * 0.5,
                };
                if let Some(bmp) = target_path
                    .as_deref()
                    .and_then(|p| self.pick_icon_bitmap(p, pal.is_dark))
                {
                    self.rt.DrawBitmap(
                        bmp,
                        Some(&icon_rect),
                        alpha,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                } else {
                    self.brush
                        .SetColor(&scale_alpha(pal.ink_muted, 0.65 * alpha));
                    self.rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F {
                                x: left + 17.0,
                                y: cap.cy,
                            },
                            radiusX: 3.0,
                            radiusY: 3.0,
                        },
                        &self.brush,
                    );
                }

                // 若该子应用正在运行，在行末右侧点一颗极克制小圆点
                if !running_windows.is_empty() {
                    self.brush
                        .SetColor(&scale_alpha(pal.running_dot, 0.85 * alpha));
                    self.rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F {
                                x: right - 11.0,
                                y: cap.cy,
                            },
                            radiusX: 2.3,
                            radiusY: 2.3,
                        },
                        &self.brush,
                    );
                    text_right = right - 20.0;
                }
                text_left = left + 33.0;
            }
        }

        let text_w = (text_right - text_left).max(16.0);
        let display_text = if let Some(ed) = edit {
            if ed.ime_comp.is_empty() {
                ed.text.clone()
            } else {
                let split_byte = ed
                    .text
                    .char_indices()
                    .nth(ed.cursor_chars)
                    .map(|(i, _)| i)
                    .unwrap_or(ed.text.len());
                let mut combined = String::with_capacity(ed.text.len() + ed.ime_comp.len());
                combined.push_str(&ed.text[..split_byte]);
                combined.push_str(&ed.ime_comp);
                combined.push_str(&ed.text[split_byte..]);
                combined
            }
        } else {
            match item {
                OuterItemKind::Window { title, .. } => title.clone(),
                OuterItemKind::ChildSlot { label, .. } => label.clone(),
            }
        };

        let wide = HSTRING::from(display_text.as_str());
        if let Ok(layout) = self
            .dwrite_factory
            .CreateTextLayout(wide.as_wide(), &self.fmt_row, text_w, cap.h)
        {
            if let Some(ed) = edit {
                if ed.select_all && !display_text.is_empty() {
                    let mut metrics = Default::default();
                    if layout.GetMetrics(&mut metrics).is_ok() {
                        self.brush.SetColor(&scale_alpha(pal.ink, 0.16 * alpha));
                        self.rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: text_left - 1.5,
                                    top: cap.cy - 8.5,
                                    right: (text_left
                                        + metrics.widthIncludingTrailingWhitespace
                                        + 1.5)
                                        .min(text_right),
                                    bottom: cap.cy + 8.5,
                                },
                                radiusX: 3.0,
                                radiusY: 3.0,
                            },
                            &self.brush,
                        );
                    }
                }
            }

            let text_col = match item {
                OuterItemKind::Window {
                    is_minimized: true, ..
                } if !is_hovered => scale_alpha(pal.ink, 0.70 * alpha),
                _ => scale_alpha(pal.ink, alpha),
            };
            // 清澈深色液态玻璃文字微底影：在复杂高彩/高对比桌面背景上保证文字如刀刻般清晰锐利
            if pal.glass_mode && pal.is_dark {
                self.brush.SetColor(&rgba(0.0, 0.0, 0.0, 0.52 * alpha));
                self.rt.DrawTextLayout(
                    D2D_POINT_2F {
                        x: text_left,
                        y: top + 0.8,
                    },
                    &layout,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }
            self.brush.SetColor(&text_col);
            self.rt.DrawTextLayout(
                D2D_POINT_2F { x: text_left, y: top },
                &layout,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );

            if let Some(ed) = edit {
                if ed.blink_phase < 0.55 {
                    let caret_pos = ed
                        .text
                        .chars()
                        .take(ed.cursor_chars)
                        .map(|c| c.len_utf16())
                        .sum::<usize>()
                        + ed.ime_comp.encode_utf16().count();
                    let mut cx = 0.0f32;
                    let mut cy = 0.0f32;
                    let mut hm = Default::default();
                    let _ = layout.HitTestTextPosition(
                        caret_pos as u32,
                        false,
                        &mut cx,
                        &mut cy,
                        &mut hm,
                    );
                    let px = (text_left + cx).min(text_right - 1.0);
                    self.brush.SetColor(&scale_alpha(pal.ink, alpha));
                    self.rt.DrawLine(
                        D2D_POINT_2F {
                            x: px,
                            y: cap.cy - 8.0,
                        },
                        D2D_POINT_2F {
                            x: px,
                            y: cap.cy + 8.0,
                        },
                        &self.brush,
                        1.4,
                        None,
                    );
                }
            }
        }
    }

    unsafe fn draw_drag_ghost(
        &self,
        drag: &crate::engine::state::DragState,
        pal: &ThemePalette,
        alpha: f32,
    ) {
        let half = 20.0;
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: drag.cur_x - half,
                top: drag.cur_y - half,
                right: drag.cur_x + half,
                bottom: drag.cur_y + half,
            },
            radiusX: 10.0,
            radiusY: 10.0,
        };
        let (sr, sg, sb) = pal.shadow_rgb;
        self.brush.SetColor(&rgba(sr, sg, sb, 0.22 * alpha));
        self.rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: drag.cur_x - half,
                    top: drag.cur_y - half + 3.0,
                    right: drag.cur_x + half,
                    bottom: drag.cur_y + half + 3.0,
                },
                radiusX: 10.0,
                radiusY: 10.0,
            },
            &self.brush,
        );

        let bg = if drag.hover_remove_zone {
            pal.danger_soft
        } else {
            pal.tile_bg_hover
        };
        self.brush.SetColor(&scale_alpha(bg, 0.94 * alpha));
        self.rt.FillRoundedRectangle(&rr, &self.brush);

        let border = if drag.hover_remove_zone {
            pal.danger
        } else {
            pal.tile_border_hover
        };
        self.brush.SetColor(&scale_alpha(border, 0.92 * alpha));
        self.rt.DrawRoundedRectangle(&rr, &self.brush, 1.5, None);

        let drew = drag
            .source_icon_path
            .as_deref()
            .and_then(|p| self.pick_icon_bitmap(p, pal.is_dark))
            .map(|bmp| {
                self.rt.DrawBitmap(
                    bmp,
                    Some(&D2D_RECT_F {
                        left: drag.cur_x - 14.0,
                        top: drag.cur_y - 14.0,
                        right: drag.cur_x + 14.0,
                        bottom: drag.cur_y + 14.0,
                    }),
                    0.96 * alpha,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
                true
            })
            .unwrap_or(false);

        if !drew {
            let init = HSTRING::from(
                drag.source_label
                    .chars()
                    .next()
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "?".to_string()),
            );
            self.brush.SetColor(&scale_alpha(pal.ink, alpha));
            self.rt.DrawText(
                init.as_wide(),
                &self.fmt_fallback,
                &rr.rect,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    unsafe fn draw_undo_and_toast(
        &self,
        state: &WheelState,
        pal: &ThemePalette,
        global_alpha: f32,
    ) {
        if let Some(undo) = &state.undo {
            if let Some((l, t, r, b)) = state.undo_button_rect() {
                let h = b - t;
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: l,
                        top: t,
                        right: r,
                        bottom: b,
                    },
                    radiusX: h * 0.5,
                    radiusY: h * 0.5,
                };
                self.brush
                    .SetColor(&scale_alpha(pal.toast_bg, 0.96 * global_alpha));
                self.rt.FillRoundedRectangle(&rr, &self.brush);

                let border = if undo.hovered {
                    pal.tile_border_hover
                } else {
                    pal.panel_outer_rim
                };
                self.brush
                    .SetColor(&scale_alpha(border, 0.90 * global_alpha));
                self.rt.DrawRoundedRectangle(
                    &rr,
                    &self.brush,
                    if undo.hovered { 1.5 } else { 1.0 },
                    None,
                );

                let secs = undo.remaining_secs.ceil().max(1.0) as i32;
                let txt = HSTRING::from(format!("已移除 · 点击撤销 ({secs}s)"));
                self.brush.SetColor(&scale_alpha(pal.ink, global_alpha));
                self.rt.DrawText(
                    txt.as_wide(),
                    &self.fmt_toast,
                    &rr.rect,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );

                let ratio = (undo.remaining_secs / 5.0).clamp(0.0, 1.0);
                let pad = 16.0;
                let pw = ((r - l) - pad * 2.0) * ratio;
                if pw > 1.0 {
                    self.brush
                        .SetColor(&scale_alpha(pal.ink, 0.65 * global_alpha));
                    self.rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: l + pad,
                                top: b - 3.0,
                                right: l + pad + pw,
                                bottom: b - 1.4,
                            },
                            radiusX: 0.8,
                            radiusY: 0.8,
                        },
                        &self.brush,
                    );
                }
            }
        } else if let Some(toast) = &state.toast {
            let fade = (toast.remaining_secs / 0.45).clamp(0.0, 1.0) * global_alpha;
            let w = 206.0;
            let h = 32.0;
            let cx = state.metrics.logical_w * 0.5;
            let bottom = (state.metrics.logical_h - 14.0).max(h + 8.0);
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cx - w * 0.5,
                    top: bottom - h,
                    right: cx + w * 0.5,
                    bottom,
                },
                radiusX: h * 0.5,
                radiusY: h * 0.5,
            };
            self.brush
                .SetColor(&scale_alpha(pal.toast_bg, 0.94 * fade));
            self.rt.FillRoundedRectangle(&rr, &self.brush);
            self.brush
                .SetColor(&scale_alpha(pal.panel_outer_rim, 0.85 * fade));
            self.rt.DrawRoundedRectangle(&rr, &self.brush, 1.0, None);

            let tw = HSTRING::from(toast.message.as_str());
            self.brush.SetColor(&scale_alpha(pal.ink, fade));
            self.rt.DrawText(
                tw.as_wide(),
                &self.fmt_toast,
                &rr.rect,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

impl Drop for WheelRenderer {
    fn drop(&mut self) {
        self.icon_bitmaps.clear();
        self.center_img_bmp = None;
        self.backdrop_bmp = None;
        self.release_surface();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AppConfig, RingSlot, SlotAction};
    use crate::win32::backdrop::{apply_glass_vibrancy_bgra, blur_box_separable_bgra};
    use crate::win32::windows::WindowInfo;

    fn write_rgba_png(path: &std::path::Path, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
        fn crc32(data: &[u8]) -> u32 {
            let mut c: u32 = 0xFFFF_FFFF;
            for &b in data {
                c ^= b as u32;
                for _ in 0..8 {
                    c = if (c & 1) != 0 {
                        (c >> 1) ^ 0xEDB8_8320
                    } else {
                        c >> 1
                    };
                }
            }
            !c
        }
        fn adler32(data: &[u8]) -> u32 {
            let mut s1: u32 = 1;
            let mut s2: u32 = 0;
            for &b in data {
                s1 = (s1 + b as u32) % 65521;
                s2 = (s2 + s1) % 65521;
            }
            (s2 << 16) | s1
        }
        fn push_chunk(out: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) {
            out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
            let start = out.len();
            out.extend_from_slice(tag);
            out.extend_from_slice(payload);
            let crc = crc32(&out[start..]);
            out.extend_from_slice(&crc.to_be_bytes());
        }

        let row_bytes = (w as usize) * 4;
        let mut raw = Vec::with_capacity((row_bytes + 1) * (h as usize));
        for y in 0..(h as usize) {
            raw.push(0);
            raw.extend_from_slice(&rgba[y * row_bytes..(y + 1) * row_bytes]);
        }

        let mut z = Vec::with_capacity(raw.len() + 64);
        z.push(0x78);
        z.push(0x01);
        let mut offset = 0usize;
        while offset < raw.len() {
            let len = (raw.len() - offset).min(65535);
            let is_final = offset + len >= raw.len();
            z.push(if is_final { 0x01 } else { 0x00 });
            let l16 = len as u16;
            z.extend_from_slice(&l16.to_le_bytes());
            z.extend_from_slice(&(!l16).to_le_bytes());
            z.extend_from_slice(&raw[offset..offset + len]);
            offset += len;
        }
        z.extend_from_slice(&adler32(&raw).to_be_bytes());

        let mut png = Vec::with_capacity(z.len() + 128);
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.push(8);
        ihdr.push(6);
        ihdr.push(0);
        ihdr.push(0);
        ihdr.push(0);
        push_chunk(&mut png, b"IHDR", &ihdr);
        push_chunk(&mut png, b"IDAT", &z);
        push_chunk(&mut png, b"IEND", &[]);

        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(path, png).map_err(|e| format!("写入 PNG 失败: {e}"))
    }

    fn write_sample_center_artwork_png(path: &std::path::Path) -> Result<(), String> {
        let w = 256u32;
        let h = 192u32;
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            let ny = y as f32 / h as f32;
            for x in 0..w {
                let nx = x as f32 / w as f32;
                let dx = nx - 0.5;
                let dy = ny - 0.42;
                let sun_d = (dx * dx + dy * dy).sqrt();
                let (mut r, mut g, mut b) = (
                    242.0 - ny * 110.0,
                    198.0 - ny * 126.0,
                    172.0 - ny * 72.0,
                );
                if sun_d < 0.22 {
                    let t = ((0.22 - sun_d) / 0.03).clamp(0.0, 1.0);
                    r = r * (1.0 - t) + 255.0 * t;
                    g = g * (1.0 - t) + 244.0 * t;
                    b = b * (1.0 - t) + 218.0 * t;
                }
                let m1 = 0.62 + 0.07 * (nx * 7.2).sin() + 0.04 * (nx * 14.0).cos();
                let m2 = 0.75 + 0.06 * (nx * 5.5 + 1.8).cos();
                if ny > m1 {
                    r = 62.0;
                    g = 56.0;
                    b = 78.0;
                }
                if ny > m2 {
                    r = 28.0;
                    g = 28.0;
                    b = 38.0;
                }
                let o = ((y * w + x) * 4) as usize;
                rgba[o] = r.clamp(0.0, 255.0) as u8;
                rgba[o + 1] = g.clamp(0.0, 255.0) as u8;
                rgba[o + 2] = b.clamp(0.0, 255.0) as u8;
                rgba[o + 3] = 255;
            }
        }
        write_rgba_png(path, w, h, &rgba)
    }

    fn synth_wallpaper_bgra(w: usize, h: usize, is_dark: bool, studio_paper_bg: bool) -> Vec<u8> {
        let mut buf = vec![0u8; w * h * 4];
        for y in 0..h {
            let ny = y as f32 / h as f32;
            for x in 0..w {
                let nx = x as f32 / w as f32;
                let (r, g, b) = if studio_paper_bg {
                    // 极淡建筑微格底纹，清楚展示镂空内孔 100% 直透桌面壁纸的呼吸感！
                    let d = ((nx - 0.5).powi(2) + (ny - 0.5).powi(2)).sqrt();
                    let base = 236.0 - ny * 6.0 - d * 10.0;
                    let grid = if x % 36 == 0 || y % 36 == 0 { -5.0 } else { 0.0 };
                    (base + grid, base + 2.0 + grid, base + 6.0 + grid)
                } else if is_dark {
                    let d1 = ((nx - 0.24).powi(2) + (ny - 0.26).powi(2)).sqrt();
                    let d2 = ((nx - 0.78).powi(2) + (ny - 0.34).powi(2)).sqrt();
                    let d3 = ((nx - 0.52).powi(2) + (ny - 0.80).powi(2)).sqrt();
                    let w1 = (-d1 * d1 * 6.0).exp();
                    let w2 = (-d2 * d2 * 5.2).exp();
                    let w3 = (-d3 * d3 * 6.2).exp();
                    let grid = if x % 44 == 0 || y % 44 == 0 { 6.0 } else { 0.0 };
                    (
                        18.0 + 16.0 * ny + w1 * 62.0 + w2 * 94.0 + w3 * 22.0 + grid,
                        22.0 + 18.0 * (1.0 - nx * 0.3) + w1 * 96.0 + w2 * 48.0 + w3 * 72.0 + grid,
                        36.0 + 24.0 * (1.0 - ny * 0.4) + w1 * 136.0 + w2 * 118.0 + w3 * 102.0 + grid,
                    )
                } else {
                    let d1 = ((nx - 0.25).powi(2) + (ny - 0.28).powi(2)).sqrt();
                    let d2 = ((nx - 0.78).powi(2) + (ny - 0.24).powi(2)).sqrt();
                    let d3 = ((nx - 0.50).powi(2) + (ny - 0.78).powi(2)).sqrt();
                    let w1 = (-d1 * d1 * 5.5).exp();
                    let w2 = (-d2 * d2 * 4.8).exp();
                    let w3 = (-d3 * d3 * 5.5).exp();
                    let grid = if x % 44 == 0 || y % 44 == 0 { -6.0 } else { 0.0 };
                    (
                        216.0 + 20.0 * (1.0 - ny) - w1 * 38.0 + w2 * 24.0 - w3 * 22.0 + grid,
                        224.0 + 16.0 * (1.0 - nx * 0.3) - w1 * 12.0 - w2 * 16.0 + w3 * 8.0 + grid,
                        238.0 + 12.0 * nx + w1 * 14.0 - w2 * 34.0 + w3 * 10.0 + grid,
                    )
                };
                let idx = (y * w + x) * 4;
                buf[idx] = b.clamp(0.0, 255.0) as u8;
                buf[idx + 1] = g.clamp(0.0, 255.0) as u8;
                buf[idx + 2] = r.clamp(0.0, 255.0) as u8;
                buf[idx + 3] = 255;
            }
        }
        buf
    }

    fn build_realistic_user_slots() -> Vec<RingSlot> {
        let mk = |id: &str, label: &str, target: &str, children: Vec<RingSlot>| RingSlot {
            id: id.to_string(),
            label: label.to_string(),
            action: SlotAction::LaunchApp {
                target: target.to_string(),
                args: None,
                working_dir: None,
                match_exe: None,
                wake_hotkey: None,
            },
            enabled: true,
            icon_path: None,
            children,
        };
        let pick = |primary: &str, fallback: &str| -> String {
            if std::path::Path::new(primary).exists() {
                primary.to_string()
            } else {
                fallback.to_string()
            }
        };
        vec![
            mk(
                "slot-workbuddy",
                "WorkBuddy",
                &pick(
                    r"C:\Users\Demo\Stacky\开发设计\WorkBuddy.lnk",
                    r"C:\Windows\System32\notepad.exe",
                ),
                vec![
                    mk(
                        "c-ds",
                        "DeepSeek Harness",
                        &pick(
                            r"C:\Users\Demo\Stacky\开发设计\DeepSeek Harness.lnk",
                            r"C:\Windows\System32\cmd.exe",
                        ),
                        vec![],
                    ),
                    mk(
                        "c-gpt",
                        "ChatGPT",
                        &pick(
                            r"C:\Users\Demo\Stacky\开发设计\ChatGPT.lnk",
                            r"C:\Windows\System32\calc.exe",
                        ),
                        vec![],
                    ),
                    mk(
                        "c-jb",
                        "JetBrains Toolbox",
                        &pick(
                            r"C:\Users\Demo\Stacky\开发设计\JetBrains Toolbox.lnk",
                            r"C:\Windows\System32\Taskmgr.exe",
                        ),
                        vec![],
                    ),
                    mk(
                        "c-zcode",
                        "ZCode",
                        &pick(
                            r"C:\Users\Demo\Stacky\开发设计\ZCode.lnk",
                            r"C:\Windows\System32\control.exe",
                        ),
                        vec![],
                    ),
                    mk(
                        "c-doubao",
                        "豆包",
                        &pick(
                            r"C:\Users\Demo\Stacky\开发设计\豆包.lnk",
                            r"C:\Windows\explorer.exe",
                        ),
                        vec![],
                    ),
                    mk(
                        "c-agy",
                        "Antigravity",
                        &pick(
                            r"C:\Users\Demo\Desktop\Antigravity.lnk",
                            r"C:\Windows\System32\mspaint.exe",
                        ),
                        vec![],
                    ),
                ],
            ),
            mk(
                "slot-edge",
                "Edge 浏览器",
                &pick(
                    r"C:\Users\Demo\Stacky\常用应用\Edge 浏览器.lnk",
                    r"C:\Windows\explorer.exe",
                ),
                vec![mk(
                    "c-chrome",
                    "Google Chrome",
                    &pick(
                        r"C:\Users\Demo\Stacky\常用应用\Google Chrome.lnk",
                        r"C:\Windows\System32\control.exe",
                    ),
                    vec![],
                )],
            ),
            mk(
                "slot-clash",
                "FlClash",
                &pick(
                    r"C:\Users\Demo\Stacky\加速\FlClash.lnk",
                    r"C:\Windows\System32\Taskmgr.exe",
                ),
                vec![
                    mk(
                        "c-xunyou",
                        "迅游加速器",
                        &pick(
                            r"C:\Users\Public\Desktop\迅游加速器.lnk",
                            r"C:\Windows\System32\cmd.exe",
                        ),
                        vec![],
                    ),
                    mk(
                        "c-net1",
                        "节点测速工具",
                        r"C:\Windows\System32\control.exe",
                        vec![],
                    ),
                    mk(
                        "c-net2",
                        "流量监控面板",
                        r"C:\Windows\System32\Taskmgr.exe",
                        vec![],
                    ),
                ],
            ),
            mk(
                "slot-mchose",
                "MCHOSE HUB",
                &pick(
                    r"C:\Users\Demo\Stacky\系统工具\MCHOSE HUB.lnk",
                    r"C:\Windows\System32\calc.exe",
                ),
                vec![],
            ),
            mk(
                "slot-music",
                "QQ音乐",
                &pick(
                    r"C:\Users\Demo\Stacky\社交沟通\QQ音乐.lnk",
                    r"C:\Windows\System32\mspaint.exe",
                ),
                vec![
                    mk(
                        "c-kazumi",
                        "Kazumi",
                        &pick(
                            r"C:\Users\Demo\Stacky\常用应用\Kazumi.lnk",
                            r"C:\Windows\System32\notepad.exe",
                        ),
                        vec![],
                    ),
                    mk(
                        "c-sunshine",
                        "Sunshine",
                        &pick(
                            r"C:\Users\Demo\Stacky\常用应用\Sunshine.lnk",
                            r"C:\Windows\System32\cmd.exe",
                        ),
                        vec![],
                    ),
                ],
            ),
            mk(
                "slot-steam",
                "Steam",
                &pick(
                    r"C:\Users\Demo\Stacky\游戏\Steam.lnk",
                    r"C:\Windows\System32\cmd.exe",
                ),
                vec![
                    mk(
                        "c-5e",
                        "5E对战平台",
                        &pick(
                            r"C:\Users\Demo\Stacky\游戏\5E对战平台.lnk",
                            r"C:\Windows\System32\calc.exe",
                        ),
                        vec![],
                    ),
                    mk(
                        "c-mumu",
                        "MuMu模拟器",
                        &pick(
                            r"C:\Users\Demo\Stacky\游戏\MuMu模拟器.lnk",
                            r"C:\Windows\System32\notepad.exe",
                        ),
                        vec![],
                    ),
                ],
            ),
            mk(
                "slot-qq",
                "QQ",
                &pick(
                    r"C:\Users\Demo\Stacky\社交沟通\QQ.lnk",
                    r"C:\Windows\explorer.exe",
                ),
                vec![
                    mk(
                        "c-oopz",
                        "Oopz",
                        &pick(
                            r"C:\Users\Demo\Stacky\社交沟通\Oopz.lnk",
                            r"C:\Windows\System32\notepad.exe",
                        ),
                        vec![],
                    ),
                    mk(
                        "c-wechat",
                        "微信",
                        &pick(
                            r"C:\Users\Demo\Stacky\社交沟通\微信.lnk",
                            r"C:\Windows\System32\calc.exe",
                        ),
                        vec![],
                    ),
                ],
            ),
        ]
    }

    fn composite_premul_bgra_over_bg(fg_bgra: &[u8], bg_bgra: &[u8]) -> Vec<u8> {
        let mut rgba = vec![0u8; fg_bgra.len()];
        for (i, (fg, bg)) in fg_bgra
            .chunks_exact(4)
            .zip(bg_bgra.chunks_exact(4))
            .enumerate()
        {
            let a = fg[3] as f32 / 255.0;
            let inv_a = 1.0 - a;
            let out_b = (fg[0] as f32 + bg[0] as f32 * inv_a).clamp(0.0, 255.0) as u8;
            let out_g = (fg[1] as f32 + bg[1] as f32 * inv_a).clamp(0.0, 255.0) as u8;
            let out_r = (fg[2] as f32 + bg[2] as f32 * inv_a).clamp(0.0, 255.0) as u8;
            let o = i * 4;
            rgba[o] = out_r;
            rgba[o + 1] = out_g;
            rgba[o + 2] = out_b;
            rgba[o + 3] = 255;
        }
        rgba
    }

    /// 严格只读加载本机配置供离屏预览测试使用；绝不写入、迁移回写或备份覆盖真实 `config.json`。
    fn load_user_config_readonly_for_preview(path: &std::path::Path) -> Option<AppConfig> {
        let raw = std::fs::read_to_string(path).ok()?;
        let mut cfg: AppConfig = serde_json::from_str(&raw).ok()?;
        cfg.normalize();
        Some(cfg)
    }

    #[test]
    fn render_offscreen_v3_hollow_ring_and_satellite_panel() {
        let out_guard = tempfile::tempdir().expect("create preview tempdir");
        let out_dir = out_guard.path();
        let scratch_dir = out_dir.join("scratch");
        std::fs::create_dir_all(&scratch_dir).expect("create preview scratch dir");
        let sample_art = scratch_dir.join("sample_center_art.png");
        write_sample_center_artwork_png(&sample_art).expect("write sample center artwork");

        let logical_size = 760.0f32;
        let scale = 1.5f64;
        let px_w = (logical_size as f64 * scale).round() as usize;
        let px_h = px_w;

        let mut cfg = AppConfig::default();
        cfg.slots = build_realistic_user_slots();

        let mut win_map: HashMap<String, Vec<WindowInfo>> = HashMap::new();
        win_map.insert(
            "slot-workbuddy".to_string(),
            vec![WindowInfo {
                hwnd: 401,
                title: "WorkBuddy — 架构设计工作台".to_string(),
                pid: 4,
                exe_path: String::new(),
                exe_name: "workbuddy.exe".to_string(),
                is_minimized: false,
                is_foreground: true,
            }],
        );
        win_map.insert(
            "c-agy".to_string(),
            vec![WindowInfo {
                hwnd: 402,
                title: "Antigravity".to_string(),
                pid: 5,
                exe_path: String::new(),
                exe_name: "antigravity.exe".to_string(),
                is_minimized: false,
                is_foreground: false,
            }],
        );
        win_map.insert(
            "slot-edge".to_string(),
            vec![WindowInfo {
                hwnd: 101,
                title: "GitHub - OneRing".to_string(),
                pid: 1,
                exe_path: String::new(),
                exe_name: "msedge.exe".to_string(),
                is_minimized: false,
                is_foreground: true,
            }],
        );
        win_map.insert(
            "slot-clash".to_string(),
            vec![WindowInfo {
                hwnd: 201,
                title: "FlClash — 规则代理".to_string(),
                pid: 2,
                exe_path: String::new(),
                exe_name: "flclash.exe".to_string(),
                is_minimized: true,
                is_foreground: false,
            }],
        );
        win_map.insert(
            "slot-qq".to_string(),
            vec![WindowInfo {
                hwnd: 301,
                title: "QQ".to_string(),
                pid: 3,
                exe_path: String::new(),
                exe_name: "qq.exe".to_string(),
                is_minimized: false,
                is_foreground: false,
            }],
        );

        struct Scenario<'a> {
            filename: &'a str,
            is_dark: bool,
            glass_mode: bool,
            studio_paper_bg: bool,
            hover_slot: Option<usize>,
            hover_outer: Option<usize>,
            center_img: Option<String>,
        }

        let scenarios = [
            // 1. 浅色纸面镂空纯圆环（通透内孔呼吸缝 + 独立悬浮 OneRing 双环中心）
            Scenario {
                filename: "v3_light_paper_hollow.png",
                is_dark: false,
                glass_mode: false,
                studio_paper_bg: true,
                hover_slot: None,
                hover_outer: None,
                center_img: None,
            },
            // 2. 浅色液态玻璃镂空环 + 12 点 WorkBuddy 悬浮侧翼玻璃卡（窗口 + 6 子应用）
            Scenario {
                filename: "v3_light_glass_panel_12.png",
                is_dark: false,
                glass_mode: true,
                studio_paper_bg: false,
                hover_slot: Some(0),
                hover_outer: Some(2),
                center_img: None,
            },
            // 3. 深色液态玻璃镂空环 + 12 点 WorkBuddy 悬浮侧翼玻璃卡
            Scenario {
                filename: "v3_dark_glass_panel_12.png",
                is_dark: true,
                glass_mode: true,
                studio_paper_bg: false,
                hover_slot: Some(0),
                hover_outer: Some(3),
                center_img: None,
            },
            // 4. 深色液态玻璃镂空环 + 3 点右侧悬浮玻璃卡 + 独立悬浮自定义圆形中心图片
            Scenario {
                filename: "v3_dark_glass_panel_3_custom.png",
                is_dark: true,
                glass_mode: true,
                studio_paper_bg: false,
                hover_slot: Some(2),
                hover_outer: Some(1),
                center_img: Some(sample_art.to_string_lossy().to_string()),
            },
        ];

        for sc in scenarios {
            let bg_sharp = synth_wallpaper_bgra(px_w, px_h, sc.is_dark, sc.studio_paper_bg);
            let mut bg_blur = bg_sharp.clone();
            blur_box_separable_bgra(&mut bg_blur, px_w, px_h, 24, 3);
            apply_glass_vibrancy_bgra(&mut bg_blur, 1.20);

            let cap = CapturedBackdrop {
                width: px_w as u32,
                height: px_h as u32,
                premul_bgra: bg_blur,
            };

            let mut renderer = WheelRenderer::new().expect("create WheelRenderer");
            renderer
                .ensure_surface(px_w as i32, px_h as i32, scale)
                .expect("ensure_surface");
            renderer.set_backdrop(Some(&cap));

            let mut run_cfg = cfg.clone();
            run_cfg.appearance.glass_mode = sc.glass_mode;
            run_cfg.appearance.center_image_path = sc.center_img.clone();

            let mut st = WheelState::new(&run_cfg);
            let metrics = WheelMetrics::new(
                logical_size * 0.5,
                logical_size * 0.5,
                logical_size,
                logical_size,
                run_cfg.appearance.inner_radius,
                run_cfg.appearance.outer_gap,
                run_cfg.appearance.slots_per_page,
            );
            st.open_at(metrics, (0, 0), scale, sc.is_dark, win_map.clone());
            st.open_progress = 1.0;
            st.glass_mode = sc.glass_mode;
            st.center_image_path = sc.center_img.clone();

            if let Some(h_idx) = sc.hover_slot {
                st.hovered_inner_idx = Some(h_idx);
                st.expanded_parent_id = Some(st.slots[h_idx].id.clone());
                st.rebuild_inner_layout();
                st.rebuild_outer_layout();
                st.outer_open_progress = 1.0;
                st.hovered_outer_idx = sc.hover_outer;
                for (i, s) in st.slot_scales.iter_mut().enumerate() {
                    *s = if i == h_idx { 1.08 } else { 0.97 };
                }
            }

            let fg = renderer.render_to_bgra(&st).expect("render_to_bgra");
            assert_eq!(fg.len(), bg_sharp.len());
            let rgba = composite_premul_bgra_over_bg(&fg, &bg_sharp);

            let out_path = out_dir.join(sc.filename);
            write_rgba_png(&out_path, px_w as u32, px_h as u32, &rgba)
                .expect("write preview PNG");
        }
    }

    #[test]
    fn render_offscreen_v4_all_24_icons_audit_and_wheel_previews() {
        use crate::config::default_config_path;
        use crate::win32::icons::extract_icon_with_report;

        let out_guard = tempfile::tempdir().expect("create v4 preview tempdir");
        let out_dir = out_guard.path();

        // 优先只读加载用户真实 %APPDATA%\OneRing\config.json，否则回退模拟配置
        let real_cfg_path = default_config_path();
        let cfg = load_user_config_readonly_for_preview(&real_cfg_path).unwrap_or_else(|| {
            let mut c = AppConfig::default();
            c.slots = build_realistic_user_slots();
            c
        });

        // 1. 收集全部主槽位 + 子槽位（用户真实配置共 24 项：8 主 + 16 子）
        struct AuditEntry {
            label: String,
            kind: &'static str,
            target: Option<String>,
            is_search: bool,
        }
        let mut entries: Vec<AuditEntry> = Vec::new();
        for s in &cfg.slots {
            let is_search = matches!(
                &s.action,
                SlotAction::ModuleAction { action, .. } if action.eq_ignore_ascii_case("search")
            ) || s.label.contains("检索");
            entries.push(AuditEntry {
                label: s.label.clone(),
                kind: "主",
                target: WheelState::slot_icon_target(s),
                is_search,
            });
            for c in &s.children {
                entries.push(AuditEntry {
                    label: c.label.clone(),
                    kind: "子",
                    target: WheelState::slot_icon_target(c),
                    is_search: false,
                });
            }
        }

        // 2. 绘制高清 24 图标全量检视图（同时呈现浅色磁贴底与深色磁贴底 + 应用名 + 原始提取尺寸/来源）
        let cols = 4usize;
        let rows = (entries.len() + cols - 1) / cols;
        let cell_w = 276.0f32;
        let cell_h = 104.0f32;
        let pad_x = 22.0f32;
        let pad_y = 22.0f32;
        let header_h = 42.0f32;
        let sheet_w = (pad_x * 2.0 + cols as f32 * cell_w).round() as i32;
        let sheet_h = (pad_y * 2.0 + header_h + rows as f32 * cell_h).round() as i32;

        let mut sheet_renderer = WheelRenderer::new().expect("create sheet renderer");
        sheet_renderer
            .ensure_surface(sheet_w, sheet_h, 1.0)
            .expect("ensure sheet surface");

        // 预先提取全部真实图标并上传至 D2D 位图（同时准备暗色原图与浅色反色版）
        let mut audit_reports: Vec<(
            AuditEntry,
            Option<(String, u32, u32, ID2D1Bitmap, Option<ID2D1Bitmap>)>,
        )> = Vec::with_capacity(entries.len());
        let bmp_props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        for e in entries {
            let rep = e.target.as_deref().and_then(|p| {
                let r = extract_icon_with_report(p)?;
                let bmp = unsafe {
                    sheet_renderer
                        .rt
                        .CreateBitmap(
                            D2D_SIZE_U {
                                width: r.bitmap.width,
                                height: r.bitmap.height,
                            },
                            Some(r.bitmap.premul_bgra.as_ptr() as *const c_void),
                            r.bitmap.width * 4,
                            &bmp_props,
                        )
                        .ok()?
                };
                let light_alt = if r.bitmap.is_monochrome_white {
                    let dark_t = tint_icon_monochrome_dark(&r.bitmap);
                    unsafe {
                        sheet_renderer
                            .rt
                            .CreateBitmap(
                                D2D_SIZE_U {
                                    width: dark_t.width,
                                    height: dark_t.height,
                                },
                                Some(dark_t.premul_bgra.as_ptr() as *const c_void),
                                dark_t.width * 4,
                                &bmp_props,
                            )
                            .ok()
                    }
                } else {
                    None
                };
                Some((r.source, r.raw_width, r.raw_height, bmp, light_alt))
            });
            audit_reports.push((e, rep));
        }

        let pal_light = ThemePalette::build(false, false);
        let pal_dark = ThemePalette::build(true, false);

        unsafe {
            sheet_renderer.rt.BeginDraw();
            sheet_renderer.rt.SetTransform(&mat_identity());
            sheet_renderer
                .rt
                .Clear(Some(&rgba(0.935, 0.942, 0.955, 1.0)));

            // 顶部标题
            sheet_renderer.brush.SetColor(&rgba(0.10, 0.11, 0.14, 1.0));
            let title = HSTRING::from(format!(
                "OneRing 全量图标管线真机检视图（共 {} 项 · 左浅色磁贴 / 右深色磁贴）",
                audit_reports.len()
            ));
            sheet_renderer.rt.DrawText(
                title.as_wide(),
                &sheet_renderer.fmt_toast,
                &D2D_RECT_F {
                    left: pad_x,
                    top: 12.0,
                    right: sheet_w as f32 - pad_x,
                    bottom: pad_y + header_h - 6.0,
                },
                &sheet_renderer.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );

            for (idx, (entry, rep)) in audit_reports.iter().enumerate() {
                let col = idx % cols;
                let row = idx / cols;
                let x = pad_x + col as f32 * cell_w + 5.0;
                let y = pad_y + header_h + row as f32 * cell_h + 5.0;
                let cw = cell_w - 10.0;
                let ch = cell_h - 10.0;

                let card = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x,
                        top: y,
                        right: x + cw,
                        bottom: y + ch,
                    },
                    radiusX: 10.0,
                    radiusY: 10.0,
                };
                sheet_renderer.brush.SetColor(&rgba(0.99, 0.992, 0.996, 1.0));
                sheet_renderer.rt.FillRoundedRectangle(&card, &sheet_renderer.brush);
                sheet_renderer.brush.SetColor(&rgba(0.10, 0.12, 0.16, 0.12));
                sheet_renderer
                    .rt
                    .DrawRoundedRectangle(&card, &sheet_renderer.brush, 1.0, None);

                // 左：浅色磁贴；右：深色磁贴
                let tile_sz = 44.0f32;
                let l_cx = x + 32.0;
                let d_cx = x + 84.0;
                let t_cy = y + 34.0;
                for (tcx, is_dark_tile) in [(l_cx, false), (d_cx, true)] {
                    let tile_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: tcx - tile_sz * 0.5,
                            top: t_cy - tile_sz * 0.5,
                            right: tcx + tile_sz * 0.5,
                            bottom: t_cy + tile_sz * 0.5,
                        },
                        radiusX: 10.0,
                        radiusY: 10.0,
                    };
                    if is_dark_tile {
                        sheet_renderer.brush.SetColor(&rgba(0.13, 0.14, 0.17, 1.0));
                        sheet_renderer.rt.FillRoundedRectangle(&tile_rr, &sheet_renderer.brush);
                        sheet_renderer.brush.SetColor(&rgba(1.0, 1.0, 1.0, 0.18));
                        sheet_renderer
                            .rt
                            .DrawRoundedRectangle(&tile_rr, &sheet_renderer.brush, 1.0, None);
                    } else {
                        sheet_renderer.brush.SetColor(&rgba(1.0, 1.0, 1.0, 1.0));
                        sheet_renderer.rt.FillRoundedRectangle(&tile_rr, &sheet_renderer.brush);
                        sheet_renderer.brush.SetColor(&rgba(0.09, 0.10, 0.14, 0.16));
                        sheet_renderer
                            .rt
                            .DrawRoundedRectangle(&tile_rr, &sheet_renderer.brush, 1.0, None);
                    }

                    let icon_sz = 31.0f32;
                    let irect = D2D_RECT_F {
                        left: tcx - icon_sz * 0.5,
                        top: t_cy - icon_sz * 0.5,
                        right: tcx + icon_sz * 0.5,
                        bottom: t_cy + icon_sz * 0.5,
                    };
                    if let Some((_, _, _, bmp, light_alt)) = rep {
                        let chosen = if !is_dark_tile {
                            light_alt.as_ref().unwrap_or(bmp)
                        } else {
                            bmp
                        };
                        sheet_renderer.rt.DrawBitmap(
                            chosen,
                            Some(&irect),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                    } else if entry.is_search {
                        let pal = if is_dark_tile { &pal_dark } else { &pal_light };
                        sheet_renderer.draw_monochrome_search_glyph(tcx, t_cy, icon_sz, pal, 1.0);
                    }
                }

                // 右侧文字：名称 + 来源与原始分辨率
                let label_str = format!("[{}] {}", entry.kind, entry.label);
                sheet_renderer.brush.SetColor(&rgba(0.09, 0.10, 0.13, 0.96));
                let lw = HSTRING::from(label_str);
                sheet_renderer.rt.DrawText(
                    lw.as_wide(),
                    &sheet_renderer.fmt_panel_title,
                    &D2D_RECT_F {
                        left: x + 114.0,
                        top: y + 12.0,
                        right: x + cw - 8.0,
                        bottom: y + 34.0,
                    },
                    &sheet_renderer.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );

                let meta = match rep {
                    Some((src, rw, rh, _, light_alt)) => {
                        let tag = if light_alt.is_some() { " [auto-ink]" } else { "" };
                        format!("{rw}x{rh} · {src}{tag}")
                    }
                    None if entry.is_search => "Vector · search glyph".to_string(),
                    None => "MISSING".to_string(),
                };
                sheet_renderer.brush.SetColor(&rgba(0.36, 0.40, 0.48, 0.90));
                let mw = HSTRING::from(meta);
                sheet_renderer.rt.DrawText(
                    mw.as_wide(),
                    &sheet_renderer.fmt_row,
                    &D2D_RECT_F {
                        left: x + 114.0,
                        top: y + 36.0,
                        right: x + cw - 8.0,
                        bottom: y + 60.0,
                    },
                    &sheet_renderer.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );

                // 底部补充 18px 卡片小图标实寸预览（浅底自动取炭黑反色版）
                if let Some((_, _, _, bmp, light_alt)) = rep {
                    let chosen = light_alt.as_ref().unwrap_or(bmp);
                    let s18 = D2D_RECT_F {
                        left: x + 114.0,
                        top: y + 64.0,
                        right: x + 132.0,
                        bottom: y + 82.0,
                    };
                    sheet_renderer.rt.DrawBitmap(
                        chosen,
                        Some(&s18),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                }
            }

            sheet_renderer.rt.EndDraw(None, None).expect("sheet EndDraw");
        }

        let sheet_len = (sheet_w as usize) * (sheet_h as usize) * 4;
        let sheet_bgra = unsafe { std::slice::from_raw_parts(sheet_renderer.bits_ptr, sheet_len) };
        let mut sheet_rgba = vec![0u8; sheet_len];
        for (i, px) in sheet_bgra.chunks_exact(4).enumerate() {
            let o = i * 4;
            sheet_rgba[o] = px[2];
            sheet_rgba[o + 1] = px[1];
            sheet_rgba[o + 2] = px[0];
            sheet_rgba[o + 3] = 255;
        }
        write_rgba_png(
            &out_dir.join("v4_icons_audit_sheet.png"),
            sheet_w as u32,
            sheet_h as u32,
            &sheet_rgba,
        )
        .expect("write v4_icons_audit_sheet.png");

        // 3. 用用户真实配置渲染 3 张 v4 轮盘实渲图（含 8 主槽位含「检索」放大镜 + ChatGPT + Kazumi）
        let logical_size = 760.0f32;
        let scale = 1.5f64;
        let px_w = (logical_size as f64 * scale).round() as usize;
        let px_h = px_w;

        let mut win_map: HashMap<String, Vec<WindowInfo>> = HashMap::new();
        if let Some(wb) = cfg.slots.first() {
            win_map.insert(
                wb.id.clone(),
                vec![WindowInfo {
                    hwnd: 401,
                    title: "WorkBuddy — 工作台".to_string(),
                    pid: 4,
                    exe_path: String::new(),
                    exe_name: "workbuddy.exe".to_string(),
                    is_minimized: false,
                    is_foreground: true,
                }],
            );
        }
        if let Some(edge) = cfg.slots.get(1) {
            win_map.insert(
                edge.id.clone(),
                vec![WindowInfo {
                    hwnd: 101,
                    title: "GitHub - OneRing".to_string(),
                    pid: 1,
                    exe_path: String::new(),
                    exe_name: "msedge.exe".to_string(),
                    is_minimized: false,
                    is_foreground: true,
                }],
            );
        }
        let qqmusic_idx = cfg
            .slots
            .iter()
            .position(|s| s.label.contains("QQ音乐"))
            .unwrap_or(4);

        let wheel_cases: &[(&str, bool, usize, Option<usize>)] = &[
            ("v4_light_glass_panel_12.png", false, 0, Some(2)),
            ("v4_dark_glass_panel_12.png", true, 0, Some(3)),
            ("v4_dark_glass_panel_qqmusic.png", true, qqmusic_idx, Some(0)),
        ];

        for &(filename, is_dark, hover_slot, hover_outer) in wheel_cases {
            let bg_sharp = synth_wallpaper_bgra(px_w, px_h, is_dark, false);
            let mut bg_blur = bg_sharp.clone();
            blur_box_separable_bgra(&mut bg_blur, px_w, px_h, 24, 3);
            apply_glass_vibrancy_bgra(&mut bg_blur, 1.20);
            let cap = CapturedBackdrop {
                width: px_w as u32,
                height: px_h as u32,
                premul_bgra: bg_blur,
            };

            let mut renderer = WheelRenderer::new().expect("create WheelRenderer");
            renderer
                .ensure_surface(px_w as i32, px_h as i32, scale)
                .expect("ensure_surface");
            renderer.set_backdrop(Some(&cap));

            let mut run_cfg = cfg.clone();
            run_cfg.appearance.glass_mode = true;
            run_cfg.appearance.center_image_path = None;

            let mut st = WheelState::new(&run_cfg);
            let metrics = WheelMetrics::new(
                logical_size * 0.5,
                logical_size * 0.5,
                logical_size,
                logical_size,
                run_cfg.appearance.inner_radius,
                run_cfg.appearance.outer_gap,
                run_cfg.appearance.slots_per_page,
            );
            st.open_at(metrics, (0, 0), scale, is_dark, win_map.clone());
            st.open_progress = 1.0;
            st.glass_mode = true;
            st.hovered_inner_idx = Some(hover_slot);
            if let Some(slot) = st.slots.get(hover_slot) {
                st.expanded_parent_id = Some(slot.id.clone());
            }
            st.rebuild_inner_layout();
            st.rebuild_outer_layout();
            st.outer_open_progress = 1.0;
            st.hovered_outer_idx = hover_outer;
            for (i, s) in st.slot_scales.iter_mut().enumerate() {
                *s = if i == hover_slot { 1.08 } else { 0.97 };
            }

            let fg = renderer.render_to_bgra(&st).expect("render_to_bgra");
            let rgba = composite_premul_bgra_over_bg(&fg, &bg_sharp);
            write_rgba_png(&out_dir.join(filename), px_w as u32, px_h as u32, &rgba)
                .expect("write v4 preview PNG");
        }
    }

    #[test]
    fn render_offscreen_v5_original_aesthetics_previews() {
        use crate::config::default_config_path;
        use crate::win32::backdrop::{apply_glass_vibrancy_bgra, blur_box_separable_bgra};

        let out_guard = tempfile::tempdir().expect("create v5 preview tempdir");
        let out_dir = out_guard.path();

        let real_cfg_path = default_config_path();
        let cfg = load_user_config_readonly_for_preview(&real_cfg_path).unwrap_or_else(|| {
            let mut c = AppConfig::default();
            c.slots = build_realistic_user_slots();
            c
        });
        assert!(cfg.slots.len() >= 7);

        let logical_size = 760.0f32;
        let scale = 1.5f64;
        let px_w = (logical_size as f64 * scale).round() as usize;
        let px_h = px_w;

        let mut win_map: HashMap<String, Vec<WindowInfo>> = HashMap::new();
        if let Some(wb) = cfg.slots.first() {
            win_map.insert(
                wb.id.clone(),
                vec![WindowInfo {
                    hwnd: 401,
                    title: "WorkBuddy — 工作台".to_string(),
                    pid: 4,
                    exe_path: String::new(),
                    exe_name: "workbuddy.exe".to_string(),
                    is_minimized: false,
                    is_foreground: true,
                }],
            );
        }
        if let Some(edge) = cfg.slots.get(1) {
            win_map.insert(
                edge.id.clone(),
                vec![WindowInfo {
                    hwnd: 101,
                    title: "GitHub - OneRing".to_string(),
                    pid: 1,
                    exe_path: String::new(),
                    exe_name: "msedge.exe".to_string(),
                    is_minimized: false,
                    is_foreground: true,
                }],
            );
        }
        let qqmusic_idx = cfg
            .slots
            .iter()
            .position(|s| s.label.contains("QQ音乐"))
            .unwrap_or(4);

        struct V5Case<'a> {
            filename: &'a str,
            is_dark: bool,
            glass_mode: bool,
            studio_paper_bg: bool,
            hover_slot: Option<usize>,
            hover_outer: Option<usize>,
            expect_compact: Option<bool>,
            expect_above_ring: bool,
        }

        let cases = [
            V5Case {
                filename: "v5_light_paper_frameless.png",
                is_dark: false,
                glass_mode: false,
                studio_paper_bg: true,
                hover_slot: None,
                hover_outer: None,
                expect_compact: None,
                expect_above_ring: false,
            },
            V5Case {
                filename: "v5_light_glass_full_island_12.png",
                is_dark: false,
                glass_mode: true,
                studio_paper_bg: false,
                hover_slot: Some(0),
                hover_outer: Some(2),
                expect_compact: Some(false),
                expect_above_ring: true,
            },
            V5Case {
                filename: "v5_dark_glass_full_island_12.png",
                is_dark: true,
                glass_mode: true,
                studio_paper_bg: false,
                hover_slot: Some(0),
                hover_outer: Some(3),
                expect_compact: Some(false),
                expect_above_ring: true,
            },
            V5Case {
                filename: "v5_dark_glass_compact_island_6.png",
                is_dark: true,
                glass_mode: true,
                studio_paper_bg: false,
                hover_slot: Some(qqmusic_idx),
                hover_outer: Some(0),
                expect_compact: Some(true),
                expect_above_ring: false,
            },
        ];

        for c in cases {
            let bg_sharp = synth_wallpaper_bgra(px_w, px_h, c.is_dark, c.studio_paper_bg);
            let mut renderer = WheelRenderer::new().expect("create WheelRenderer");
            renderer
                .ensure_surface(px_w as i32, px_h as i32, scale)
                .expect("ensure_surface");
            if c.glass_mode {
                let mut bg_blur = bg_sharp.clone();
                blur_box_separable_bgra(&mut bg_blur, px_w, px_h, 24, 3);
                apply_glass_vibrancy_bgra(&mut bg_blur, 1.20);
                let cap = CapturedBackdrop {
                    width: px_w as u32,
                    height: px_h as u32,
                    premul_bgra: bg_blur,
                };
                renderer.set_backdrop(Some(&cap));
            } else {
                renderer.set_backdrop(None);
            }

            let mut run_cfg = cfg.clone();
            run_cfg.slot_source = crate::config::SlotSourceMode::Standalone;
            run_cfg.appearance.glass_mode = c.glass_mode;
            run_cfg.appearance.submenu_style = crate::config::SubmenuStyle::SatelliteIsland;
            run_cfg.appearance.center_image_path = None;

            let mut st = WheelState::new(&run_cfg);
            let metrics = WheelMetrics::new(
                logical_size * 0.5,
                logical_size * 0.5,
                logical_size,
                logical_size,
                run_cfg.appearance.inner_radius,
                run_cfg.appearance.outer_gap,
                run_cfg.appearance.slots_per_page,
            );
            st.open_at(metrics, (0, 0), scale, c.is_dark, win_map.clone());
            st.open_progress = 1.0;
            st.glass_mode = c.glass_mode;
            st.hovered_inner_idx = c.hover_slot;
            if let Some(hi) = c.hover_slot {
                if let Some(slot) = st.slots.get(hi) {
                    st.expanded_parent_id = Some(slot.id.clone());
                }
            }
            st.rebuild_inner_layout();
            st.rebuild_outer_layout();
            st.outer_open_progress = 1.0;
            st.hovered_outer_idx = c.hover_outer;
            st.panel_morph_rect = st
                .outer_arc
                .panel
                .map(|p| (p.left, p.top, p.right - p.left, p.bottom - p.top));

            for (i, s) in st.slot_scales.iter_mut().enumerate() {
                *s = match c.hover_slot {
                    Some(hi) if hi == i => 1.13,
                    Some(_) => 0.96,
                    None => 1.0,
                };
            }

            if let Some(expect_compact) = c.expect_compact {
                let p = st
                    .outer_arc
                    .panel
                    .expect("expected outer panel in v5 preview");
                assert_eq!(
                    p.is_compact, expect_compact,
                    "unexpected compact mode for {}",
                    c.filename
                );
                if c.expect_above_ring {
                    assert!(
                        p.bottom <= metrics.center_y - metrics.ring_outer_radius(),
                        "expected 12-o'clock panel docked directly above ring for {}, got bottom={} vs ring_top={}",
                        c.filename,
                        p.bottom,
                        metrics.center_y - metrics.ring_outer_radius()
                    );
                }
            }

            let fg = renderer.render_to_bgra(&st).expect("render_to_bgra");
            let rgba = composite_premul_bgra_over_bg(&fg, &bg_sharp);
            write_rgba_png(&out_dir.join(c.filename), px_w as u32, px_h as u32, &rgba)
                .expect("write v5 preview PNG");
        }
    }

    /// 构造高饱和丰富细节的真实感桌面壁纸 + 模拟前台代码/内容窗口条纹（BGRA premul），
    /// 严苛检验清澈液态玻璃在复杂背景上的透光层次感与文字锐利可读性。
    fn synth_complex_desktop_bgra(w: usize, h: usize, is_dark: bool) -> Vec<u8> {
        let mut out = vec![0u8; w * h * 4];
        for y in 0..h {
            let ny = y as f32 / h.max(1) as f32;
            for x in 0..w {
                let nx = x as f32 / w.max(1) as f32;

                // 1. 多重高饱和色彩流光光斑（模拟现代渐变壁纸 / 多彩窗口内容）
                let d1 = ((nx - 0.24).powi(2) + (ny - 0.28).powi(2)).sqrt();
                let d2 = ((nx - 0.78).powi(2) + (ny - 0.30).powi(2)).sqrt();
                let d3 = ((nx - 0.56).powi(2) + (ny - 0.76).powi(2)).sqrt();
                let d4 = ((nx - 0.22).powi(2) + (ny - 0.78).powi(2)).sqrt();
                let g1 = (-d1 * d1 * 6.5).exp();
                let g2 = (-d2 * d2 * 6.0).exp();
                let g3 = (-d3 * d3 * 5.8).exp();
                let g4 = (-d4 * d4 * 7.2).exp();

                let (mut r, mut g, mut b) = if is_dark {
                    // 真实深色桌面壁纸亮度（深靛蓝/紫晶/电青/珊瑚微光，既高饱和丰富细节，又不过曝泛白）
                    let r = 14.0 + 24.0 * g1 + 158.0 * g2 + 175.0 * g3 * 0.40 + 18.0 * g4;
                    let g = 18.0 + 118.0 * g1 + 42.0 * g2 + 86.0 * g3 + 82.0 * g4;
                    let b = 34.0 + 168.0 * g1 + 178.0 * g2 + 158.0 * g3 + 165.0 * g4;
                    (r, g, b)
                } else {
                    let r = 228.0 - 45.0 * g1 + 32.0 * g2 + 24.0 * g3 - 12.0 * g4;
                    let g = 234.0 + 18.0 * g1 - 52.0 * g2 + 14.0 * g3 + 18.0 * g4;
                    let b = 246.0 + 20.0 * g1 - 14.0 * g2 - 58.0 * g3 + 12.0 * g4;
                    (r, g, b)
                };

                // 2. 锐利彩色几何斜带与细微玻璃折射参照线条（让清澈散焦 + 边缘凸镜折射一眼分明！）
                let wave1 = (nx * 10.0 + ny * 6.0).sin();
                if wave1 > 0.78 {
                    let k = ((wave1 - 0.78) / 0.22).clamp(0.0, 1.0);
                    if is_dark {
                        r += 34.0 * k;
                        g += 62.0 * k;
                        b += 92.0 * k;
                    } else {
                        r -= 26.0 * k;
                        g -= 10.0 * k;
                        b += 12.0 * k;
                    }
                }

                // 3. 模拟背后的应用卡片/文本行结构（带清晰边框与色块，便于检验 7~11px 轻散焦层次感）
                let in_mock_card = nx > 0.14 && nx < 0.86 && ny > 0.16 && ny < 0.84;
                if in_mock_card {
                    // 模拟代码/文档水平行条纹
                    let row_mod = y % 26;
                    let col_seg = ((x / 54 + y / 26 * 3) % 5) != 0;
                    if row_mod >= 10 && row_mod <= 15 && col_seg && nx > 0.18 && nx < 0.82 {
                        let accent_line = ((y / 26) % 4) == 0;
                        if is_dark {
                            if accent_line {
                                r = r * 0.55 + 110.0;
                                g = g * 0.55 + 195.0;
                                b = b * 0.55 + 248.0;
                            } else {
                                r = r * 0.78 + 56.0;
                                g = g * 0.78 + 64.0;
                                b = b * 0.78 + 82.0;
                            }
                        } else if accent_line {
                            r = r * 0.72 + 12.0;
                            g = g * 0.72 + 88.0;
                            b = b * 0.72 + 195.0;
                        } else {
                            r = r * 0.86 + 18.0;
                            g = g * 0.86 + 22.0;
                            b = b * 0.86 + 32.0;
                        }
                    }
                    // 模拟左侧多彩图标色块（强高饱和度透光测试）
                    let bx = (nx - 0.34).abs();
                    let by = (ny - 0.44).abs();
                    if bx < 0.045 && by < 0.045 {
                        r = 248.0;
                        g = 112.0;
                        b = 76.0;
                    }
                    let cx = (nx - 0.65).abs();
                    let cy = (ny - 0.54).abs();
                    if cx < 0.045 && cy < 0.045 {
                        r = 58.0;
                        g = 208.0;
                        b = 176.0;
                    }
                    let ex = (nx - 0.50).abs();
                    let ey = (ny - 0.28).abs();
                    if ex < 0.055 && ey < 0.032 {
                        r = 166.0;
                        g = 104.0;
                        b = 252.0;
                    }
                }

                // 细微背景参考网格
                if x % 44 == 0 || y % 44 == 0 {
                    if is_dark {
                        r += 10.0;
                        g += 12.0;
                        b += 16.0;
                    } else {
                        r -= 8.0;
                        g -= 8.0;
                        b -= 6.0;
                    }
                }

                let o = (y * w + x) * 4;
                out[o] = b.clamp(0.0, 255.0) as u8;
                out[o + 1] = g.clamp(0.0, 255.0) as u8;
                out[o + 2] = r.clamp(0.0, 255.0) as u8;
                out[o + 3] = 255;
            }
        }
        out
    }

    #[test]
    fn render_offscreen_v6_crystal_glass_and_anchor_previews() {
        use crate::config::default_config_path;
        use crate::win32::backdrop::{
            apply_glass_vibrancy_bgra, apply_ring_edge_refraction_bgra, blur_box_separable_bgra,
        };

        let out_guard = tempfile::tempdir().expect("create v6 preview tempdir");
        let out_dir = out_guard.path();

        let real_cfg_path = default_config_path();
        let cfg = load_user_config_readonly_for_preview(&real_cfg_path).unwrap_or_else(|| {
            let mut c = AppConfig::default();
            c.slots = build_realistic_user_slots();
            c
        });
        assert!(cfg.slots.len() >= 7);

        let logical_size = 760.0f32;
        let scale = 1.5f64;
        let px_w = (logical_size as f64 * scale).round() as usize;
        let px_h = px_w;
        // 与 window.rs + backdrop.rs 生产管线完全一致（150% DPI -> 11 -> 清澈压缩为 7px / 2-pass + 边缘凸镜折射）
        let raw_blur_r = (7.0 * scale).round().clamp(5.0, 12.0) as usize;
        let crystal_blur_r = ((raw_blur_r * 2 + 1) / 3).clamp(4, 8);
        let crystal_passes = 2usize;

        let edge_idx = cfg
            .slots
            .iter()
            .position(|s| s.label.contains("Edge"))
            .unwrap_or(1);
        let qqmusic_idx = cfg
            .slots
            .iter()
            .position(|s| s.label.contains("QQ音乐"))
            .unwrap_or(4);

        let mut win_map_workbuddy: HashMap<String, Vec<WindowInfo>> = HashMap::new();
        if let Some(wb) = cfg.slots.first() {
            win_map_workbuddy.insert(
                wb.id.clone(),
                vec![WindowInfo {
                    hwnd: 401,
                    title: "WorkBuddy — 工作台".to_string(),
                    pid: 4,
                    exe_path: String::new(),
                    exe_name: "workbuddy.exe".to_string(),
                    is_minimized: false,
                    is_foreground: true,
                }],
            );
        }
        if let Some(edge) = cfg.slots.get(edge_idx) {
            win_map_workbuddy.insert(
                edge.id.clone(),
                vec![WindowInfo {
                    hwnd: 101,
                    title: "GitHub - OneRing".to_string(),
                    pid: 1,
                    exe_path: String::new(),
                    exe_name: "msedge.exe".to_string(),
                    is_minimized: false,
                    is_foreground: true,
                }],
            );
        }

        // 复现用户实拍图 2：QQ音乐 2 带 1 个最小化窗口 + 2 子应用（Kazumi + Sunshine）
        let mut win_map_qq_bottom = win_map_workbuddy.clone();
        if let Some(qq) = cfg.slots.get(qqmusic_idx) {
            win_map_qq_bottom.insert(
                qq.id.clone(),
                vec![WindowInfo {
                    hwnd: 505,
                    title: "PRX压迫小曲 (DJ燃曲版)".to_string(),
                    pid: 55,
                    exe_path: String::new(),
                    exe_name: "qqmusic.exe".to_string(),
                    is_minimized: true,
                    is_foreground: false,
                }],
            );
        }

        struct V6Case<'a> {
            filename: &'a str,
            is_dark: bool,
            center_y: f32,
            hover_slot: usize,
            hover_outer: Option<usize>,
            use_qq_win_map: bool,
            clear_edge_win: bool,
        }

        let cases = [
            V6Case {
                filename: "v6_dark_crystal_glass_edge.png",
                is_dark: true,
                center_y: logical_size * 0.5,
                hover_slot: edge_idx,
                hover_outer: Some(0),
                use_qq_win_map: false,
                clear_edge_win: true, // 复现用户图 1：Edge 下方直接紧贴弹出 Google Chrome 单项紧凑浮岛
            },
            V6Case {
                filename: "v6_dark_crystal_glass_qqmusic_bottom.png",
                is_dark: true,
                center_y: 588.0, // 贴近屏幕底部，复现用户图 2：QQ音乐 2 被迫停靠右侧
                hover_slot: qqmusic_idx,
                hover_outer: Some(1),
                use_qq_win_map: true,
                clear_edge_win: false,
            },
            V6Case {
                filename: "v6_dark_crystal_glass_workbuddy.png",
                is_dark: true,
                center_y: logical_size * 0.5,
                hover_slot: 0,
                hover_outer: Some(3),
                use_qq_win_map: false,
                clear_edge_win: false,
            },
            V6Case {
                filename: "v6_light_crystal_glass_workbuddy.png",
                is_dark: false,
                center_y: logical_size * 0.5,
                hover_slot: 0,
                hover_outer: Some(2),
                use_qq_win_map: false,
                clear_edge_win: false,
            },
        ];

        for c in cases {
            let bg_sharp = synth_complex_desktop_bgra(px_w, px_h, c.is_dark);
            let mut bg_blur = bg_sharp.clone();
            blur_box_separable_bgra(&mut bg_blur, px_w, px_h, crystal_blur_r, crystal_passes);
            apply_glass_vibrancy_bgra(&mut bg_blur, 1.24);
            apply_ring_edge_refraction_bgra(
                &mut bg_blur,
                px_w,
                px_h,
                (logical_size * 0.5) * scale as f32,
                c.center_y * scale as f32,
                66.0 * scale as f32,
                128.0 * scale as f32,
                4.2 * scale as f32,
            );
            let cap = CapturedBackdrop {
                width: px_w as u32,
                height: px_h as u32,
                premul_bgra: bg_blur,
            };

            let mut renderer = WheelRenderer::new().expect("create WheelRenderer");
            renderer
                .ensure_surface(px_w as i32, px_h as i32, scale)
                .expect("ensure_surface");
            renderer.set_backdrop(Some(&cap));

            let mut run_cfg = cfg.clone();
            run_cfg.appearance.glass_mode = true;
            run_cfg.appearance.center_image_path = None;

            let mut wmap = if c.use_qq_win_map {
                win_map_qq_bottom.clone()
            } else {
                win_map_workbuddy.clone()
            };
            if c.clear_edge_win {
                if let Some(edge) = cfg.slots.get(edge_idx) {
                    wmap.remove(&edge.id);
                }
            }

            let mut st = WheelState::new(&run_cfg);
            let metrics = WheelMetrics::new(
                logical_size * 0.5,
                c.center_y,
                logical_size,
                logical_size,
                run_cfg.appearance.inner_radius,
                run_cfg.appearance.outer_gap,
                run_cfg.appearance.slots_per_page,
            );
            st.open_at(metrics, (0, 0), scale, c.is_dark, wmap);
            st.open_progress = 1.0;
            st.glass_mode = true;
            st.hovered_inner_idx = Some(c.hover_slot);
            if let Some(slot) = st.slots.get(c.hover_slot) {
                st.expanded_parent_id = Some(slot.id.clone());
            }
            st.rebuild_inner_layout();
            st.rebuild_outer_layout();
            st.outer_open_progress = 1.0;
            st.hovered_outer_idx = c.hover_outer;
            st.panel_morph_rect = st
                .outer_arc
                .panel
                .map(|p| (p.left, p.top, p.right - p.left, p.bottom - p.top));
            for (i, s) in st.slot_scales.iter_mut().enumerate() {
                *s = if i == c.hover_slot { 1.13 } else { 0.96 };
            }

            let fg = renderer.render_to_bgra(&st).expect("render_to_bgra");
            let rgba = composite_premul_bgra_over_bg(&fg, &bg_sharp);
            write_rgba_png(&out_dir.join(c.filename), px_w as u32, px_h as u32, &rgba)
                .expect("write v6 preview PNG");
        }
    }

    #[test]
    fn corridor_hit_catch_gap_pixels_have_nonzero_alpha_to_prevent_mouseleave() {
        let mut cfg = crate::config::AppConfig::default();
        let mut wb = crate::config::build_slot_from_path(r"C:\Apps\WorkBuddy.exe");
        for i in 0..6 {
            wb.children
                .push(crate::config::build_slot_from_path(&format!(r"C:\Apps\Child{i}.lnk")));
        }
        cfg.slots = vec![
            wb,
            crate::config::build_slot_from_path(r"C:\Apps\Edge.exe"),
            crate::config::build_slot_from_path(r"C:\Apps\Clash.exe"),
            crate::config::build_slot_from_path(r"C:\Apps\Hub.exe"),
            crate::config::build_slot_from_path(r"C:\Apps\Music.exe"),
            crate::config::build_slot_from_path(r"C:\Apps\Steam.exe"),
            crate::config::build_slot_from_path(r"C:\Apps\QQ.exe"),
            crate::config::build_slot_from_path(r"C:\Apps\Search.exe"),
        ];

        let mut renderer = WheelRenderer::new().expect("create renderer");
        renderer.ensure_surface(780, 780, 1.0).expect("ensure_surface");

        let mut st = WheelState::new(&cfg);
        // 复现用户截图：右上角呼出，12 点 WorkBuddy 面板停靠在左侧翼
        let m = WheelMetrics::new(560.0, 220.0, 780.0, 780.0, 96, 40, 12);
        st.open_at(m, (0, 0), 1.0, true, std::collections::HashMap::new());
        st.open_progress = 1.0;
        st.expanded_parent_id = Some(st.slots[0].id.clone());
        st.rebuild_outer_layout();
        st.outer_open_progress = 1.0;

        let panel = st.outer_arc.panel.expect("panel must exist");
        let wb_slot = st.inner_layout_cache[0];
        let bgra = renderer.render_to_bgra(&st).expect("render_to_bgra");

        // 抽样主槽位中心 -> 面板右上角连线中点（落在圆环外与面板之间的纯透明空隙中）
        let mid_x = ((wb_slot.cx + panel.right) * 0.5).round() as usize;
        let mid_y = ((wb_slot.cy + panel.top + 12.0) * 0.5).round() as usize;
        let alpha = bgra[(mid_y * 780 + mid_x) * 4 + 3];
        assert!(
            alpha >= 1,
            "corridor gap pixel ({mid_x}, {mid_y}) must have alpha >= 1 to prevent Win32 WM_MOUSELEAVE, got {alpha}"
        );
    }

    #[test]
    fn orbital_arc_renders_hit_catch_and_capsules_offscreen() {
        let mut cfg = crate::config::AppConfig::default();
        cfg.appearance.submenu_style = crate::config::SubmenuStyle::OrbitalArc;
        let mut wb = crate::config::build_slot_from_path(r"C:\Apps\WorkBuddy.exe");
        for i in 0..9 {
            wb.children
                .push(crate::config::build_slot_from_path(&format!(r"C:\Apps\Sub{i}.lnk")));
        }
        let edit_child_id = wb.children[0].id.clone();
        cfg.slots = vec![
            wb,
            crate::config::build_slot_from_path(r"C:\Apps\Edge.exe"),
            crate::config::build_slot_from_path(r"C:\Apps\Clash.exe"),
            crate::config::build_slot_from_path(r"C:\Apps\Steam.exe"),
        ];

        let mut renderer = WheelRenderer::new().expect("create renderer");
        renderer.ensure_surface(780, 780, 1.0).expect("ensure_surface");

        let mut st = WheelState::new(&cfg);
        let m = WheelMetrics::new(390.0, 390.0, 780.0, 780.0, 96, 40, 12);
        st.open_at(m, (0, 0), 1.0, true, std::collections::HashMap::new());
        st.open_progress = 1.0;
        st.expanded_parent_id = Some(st.slots[0].id.clone());
        st.rebuild_outer_layout();
        st.outer_open_progress = 1.0;
        st.hovered_outer_idx = Some(1);
        let _ = st.begin_inline_edit(&edit_child_id);
        let _ = st.edit_set_ime_comp("拼".to_string());

        let orb = st.outer_arc.orbital.as_ref().expect("orbital layout must exist");
        let sec1 = orb.sectors[1];
        let cap0 = st.outer_arc.capsules[0].clone();
        let bgra = renderer.render_to_bgra(&st).expect("render_to_bgra");

        // 1. 弯曲扇环切片弧中点（含悬停态与编辑浮条态）必须有不透明渲染像素
        let c0x = cap0.cx.round() as usize;
        let c0y = cap0.cy.round() as usize;
        let cap_alpha = bgra[(c0y * 780 + c0x) * 4 + 3];
        assert!(
            cap_alpha >= 100,
            "orbital editing overlay center ({c0x}, {c0y}) should be visibly rendered, got alpha={cap_alpha}"
        );

        let s1x = (m.center_x + sec1.mid_angle.cos() * orb.orbit_radius).round() as usize;
        let s1y = (m.center_y + sec1.mid_angle.sin() * orb.orbit_radius).round() as usize;
        let sec1_alpha = bgra[(s1y * 780 + s1x) * 4 + 3];
        assert!(
            sec1_alpha >= 100,
            "orbital curved sector 1 midpoint ({s1x}, {s1y}) should be visibly rendered, got alpha={sec1_alpha}"
        );

        // 2. 主圆环外沿与外环扇环内沿之间的 4.5px 缝隙必须有 >= 1 的隐形承接 alpha，防 WM_MOUSELEAVE
        let gap_r = m.ring_outer_radius() + 2.2;
        let gap_x = (m.center_x + sec1.mid_angle.cos() * gap_r).round() as usize;
        let gap_y = (m.center_y + sec1.mid_angle.sin() * gap_r).round() as usize;
        let gap_alpha = bgra[(gap_y * 780 + gap_x) * 4 + 3];
        assert!(
            gap_alpha >= 1,
            "orbital 4.5px gap ({gap_x}, {gap_y}) must have hit-catch alpha >= 1, got {gap_alpha}"
        );
    }

    #[test]
    fn drilldown_arc_inline_edit_renders_offscreen_with_select_all_and_ime() {
        let mut cfg = crate::config::AppConfig::default();
        cfg.appearance.submenu_style = crate::config::SubmenuStyle::DrilldownArc;
        let mut parent = crate::config::build_slot_from_path(r"C:\Apps\Toolbox.exe");
        for i in 0..4 {
            parent
                .children
                .push(crate::config::build_slot_from_path(&format!(r"C:\Apps\Tool{i}.lnk")));
        }
        let edit_child_id = parent.children[0].id.clone();
        cfg.slots = vec![
            parent,
            crate::config::build_slot_from_path(r"C:\Apps\Edge.exe"),
            crate::config::build_slot_from_path(r"C:\Apps\Steam.exe"),
        ];

        let mut renderer = WheelRenderer::new().expect("create renderer");
        renderer.ensure_surface(780, 780, 1.0).expect("ensure_surface");

        let mut st = WheelState::new(&cfg);
        let m = WheelMetrics::new(390.0, 390.0, 780.0, 780.0, 96, 40, 12);
        st.open_at(m, (0, 0), 1.0, true, std::collections::HashMap::new());
        st.open_progress = 1.0;
        st.expanded_parent_id = Some(st.slots[0].id.clone());
        st.rebuild_outer_layout();
        st.outer_open_progress = 1.0;

        let dd = st
            .outer_arc
            .drilldown
            .as_ref()
            .expect("drilldown layout must exist");
        let b0 = dd.bubbles[0].clone();
        let x0 = (b0.label_left - 8.0).max(0.0).floor() as usize;
        let x1 = (b0.label_right + 8.0).min(779.0).ceil() as usize;
        let y0 = (b0.label_top - 4.0).max(0.0).floor() as usize;
        let y1 = (b0.label_bottom + 4.0).min(779.0).ceil() as usize;
        let lx = (0.5 * (b0.label_left + b0.label_right)).round() as usize;
        let ly = (0.5 * (b0.label_top + b0.label_bottom)).round() as usize;

        let diff_pixels = |a: &[u8], b: &[u8]| -> usize {
            let mut changed = 0usize;
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let idx = (y * 780 + x) * 4;
                    if a[idx..idx + 4] != b[idx..idx + 4] {
                        changed += 1;
                    }
                }
            }
            changed
        };

        let bgra_plain = renderer
            .render_to_bgra(&st)
            .expect("render_to_bgra plain");

        let _ = st.begin_inline_edit(&edit_child_id);
        assert!(st.edit.is_some());
        if let Some(ed) = st.edit.as_mut() {
            ed.select_all = true;
            ed.blink_phase = 0.1;
        }

        let bgra_sel = renderer
            .render_to_bgra(&st)
            .expect("render_to_bgra select_all");
        let alpha_sel = bgra_sel[(ly * 780 + lx) * 4 + 3];
        assert!(
            alpha_sel >= 100,
            "drilldown select_all label pill ({lx}, {ly}) should be visibly rendered, got alpha={alpha_sel}"
        );
        let sel_diff = diff_pixels(&bgra_plain, &bgra_sel);
        assert!(
            sel_diff >= 40,
            "drilldown select_all edit state must visually change label pill pixels, got diff={sel_diff}"
        );

        let _ = st.edit_set_ime_comp("拼".to_string());
        if let Some(ed) = st.edit.as_mut() {
            ed.blink_phase = 0.1;
        }
        let bgra_ime = renderer
            .render_to_bgra(&st)
            .expect("render_to_bgra ime_comp");
        let alpha_ime = bgra_ime[(ly * 780 + lx) * 4 + 3];
        assert!(
            alpha_ime >= 100,
            "drilldown ime_comp label pill ({lx}, {ly}) should be visibly rendered, got alpha={alpha_ime}"
        );
        let ime_diff = diff_pixels(&bgra_sel, &bgra_ime);
        assert!(
            ime_diff >= 20,
            "drilldown ime_comp edit state must visually change label pill pixels, got diff={ime_diff}"
        );
    }
}
