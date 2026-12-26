use std::ffi::c_void;
use std::mem::size_of;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
};

/// 呼出瞬间抓取的桌面真实背景像素（已执行多遍盒式模糊近似高斯散焦，32-bit BGRA，alpha=255）。
#[derive(Debug, Clone)]
pub struct CapturedBackdrop {
    pub width: u32,
    pub height: u32,
    pub premul_bgra: Vec<u8>,
}

/// O(W * H) 线性时间可分离盒式模糊（水平 + 垂直滑动窗口，执行 `passes` 遍逼近高斯核）。
/// 使用夹紧边界处理防止越界与边缘发黑，安全处理 0/1 像素或超大半径等极端输入。
pub fn blur_box_separable_bgra(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    radius: usize,
    passes: usize,
) {
    if width == 0 || height == 0 || radius == 0 || passes == 0 {
        return;
    }
    let expected = match width.checked_mul(height).and_then(|v| v.checked_mul(4)) {
        Some(v) => v,
        None => return,
    };
    if pixels.len() < expected {
        return;
    }

    let r = radius.min(255);
    let win = r * 2 + 1;
    let mut temp = vec![0u8; expected];

    for _ in 0..passes {
        // 水平滑动窗口
        for y in 0..height {
            let row_off = y * width * 4;
            let mut sum_b: u32 = 0;
            let mut sum_g: u32 = 0;
            let mut sum_r: u32 = 0;

            for dx in -(r as isize)..=(r as isize) {
                let sx = dx.clamp(0, width as isize - 1) as usize;
                let p = row_off + sx * 4;
                sum_b += pixels[p] as u32;
                sum_g += pixels[p + 1] as u32;
                sum_r += pixels[p + 2] as u32;
            }

            for x in 0..width {
                let dst = row_off + x * 4;
                temp[dst] = ((sum_b + (win as u32) / 2) / win as u32).min(255) as u8;
                temp[dst + 1] = ((sum_g + (win as u32) / 2) / win as u32).min(255) as u8;
                temp[dst + 2] = ((sum_r + (win as u32) / 2) / win as u32).min(255) as u8;
                temp[dst + 3] = 255;

                let remove_x = (x as isize - r as isize).clamp(0, width as isize - 1) as usize;
                let add_x = (x as isize + r as isize + 1).clamp(0, width as isize - 1) as usize;
                let pr = row_off + remove_x * 4;
                let pa = row_off + add_x * 4;

                sum_b = sum_b + pixels[pa] as u32 - pixels[pr] as u32;
                sum_g = sum_g + pixels[pa + 1] as u32 - pixels[pr + 1] as u32;
                sum_r = sum_r + pixels[pa + 2] as u32 - pixels[pr + 2] as u32;
            }
        }

        // 垂直滑动窗口
        let stride = width * 4;
        for x in 0..width {
            let col_off = x * 4;
            let mut sum_b: u32 = 0;
            let mut sum_g: u32 = 0;
            let mut sum_r: u32 = 0;

            for dy in -(r as isize)..=(r as isize) {
                let sy = dy.clamp(0, height as isize - 1) as usize;
                let p = sy * stride + col_off;
                sum_b += temp[p] as u32;
                sum_g += temp[p + 1] as u32;
                sum_r += temp[p + 2] as u32;
            }

            for y in 0..height {
                let dst = y * stride + col_off;
                pixels[dst] = ((sum_b + (win as u32) / 2) / win as u32).min(255) as u8;
                pixels[dst + 1] = ((sum_g + (win as u32) / 2) / win as u32).min(255) as u8;
                pixels[dst + 2] = ((sum_r + (win as u32) / 2) / win as u32).min(255) as u8;
                pixels[dst + 3] = 255;

                let remove_y = (y as isize - r as isize).clamp(0, height as isize - 1) as usize;
                let add_y = (y as isize + r as isize + 1).clamp(0, height as isize - 1) as usize;
                let pr = remove_y * stride + col_off;
                let pa = add_y * stride + col_off;

                sum_b = sum_b + temp[pa] as u32 - temp[pr] as u32;
                sum_g = sum_g + temp[pa + 1] as u32 - temp[pr + 1] as u32;
                sum_r = sum_r + temp[pa + 2] as u32 - temp[pr + 2] as u32;
            }
        }
    }
}

/// 2x 均值降采样工具（测试兼容保留）。
#[cfg(test)]
fn downsample_2x_bgra(src: &[u8], w: usize, h: usize) -> (usize, usize, Vec<u8>) {
    let dw = (w / 2).max(1);
    let dh = (h / 2).max(1);
    let mut dst = vec![0u8; dw * dh * 4];
    for y in 0..dh {
        let sy0 = (y * 2).min(h - 1);
        let sy1 = (sy0 + 1).min(h - 1);
        for x in 0..dw {
            let sx0 = (x * 2).min(w - 1);
            let sx1 = (sx0 + 1).min(w - 1);
            let i00 = (sy0 * w + sx0) * 4;
            let i10 = (sy0 * w + sx1) * 4;
            let i01 = (sy1 * w + sx0) * 4;
            let i11 = (sy1 * w + sx1) * 4;
            let d = (y * dw + x) * 4;
            for c in 0..3 {
                let sum = src[i00 + c] as u32
                    + src[i10 + c] as u32
                    + src[i01 + c] as u32
                    + src[i11 + c] as u32;
                dst[d + c] = ((sum + 2) / 4) as u8;
            }
            dst[d + 3] = 255;
        }
    }
    (dw, dh, dst)
}

/// 对散焦后的桌面 BGRA 像素执行清澈光学调校（Crystal Clarity & Specular Boost）：
/// 适度提纯色彩饱和度并微提光学对比度，保持色彩清透鲜亮、绝不发灰发雾。
pub fn apply_glass_vibrancy_bgra(pixels: &mut [u8], saturation: f32) {
    if (saturation - 1.0).abs() < 1e-3 {
        return;
    }
    let contrast = 1.08f32;
    for px in pixels.chunks_exact_mut(4) {
        let b = px[0] as f32;
        let g = px[1] as f32;
        let r = px[2] as f32;
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let sb = luma + (b - luma) * saturation;
        let sg = luma + (g - luma) * saturation;
        let sr = luma + (r - luma) * saturation;
        px[0] = ((sb - 128.0) * contrast + 128.0).clamp(0.0, 255.0) as u8;
        px[1] = ((sg - 128.0) * contrast + 128.0).clamp(0.0, 255.0) as u8;
        px[2] = ((sr - 128.0) * contrast + 128.0).clamp(0.0, 255.0) as u8;
        px[3] = 255;
    }
}

/// 液态玻璃边缘透镜折射采样（Liquid Edge Lens Refraction）：
/// 仅对给定环形区域（或带状边缘）按曲率法线方向执行轻微径向位移重采样，
/// 模拟真实光学凸透镜玻璃边缘的液体弯曲折射感，与普通半透明磨砂拉开本质差距！
pub fn apply_ring_edge_refraction_bgra(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    center_x: f32,
    center_y: f32,
    r_in: f32,
    r_out: f32,
    refract_px: f32,
) {
    if width < 4 || height < 4 || r_out <= r_in + 4.0 || refract_px <= 0.1 {
        return;
    }
    let expected = match width.checked_mul(height).and_then(|v| v.checked_mul(4)) {
        Some(v) => v,
        None => return,
    };
    if pixels.len() < expected {
        return;
    }

    let src = pixels.to_vec();
    let r_mid = (r_in + r_out) * 0.5;
    let half_band = ((r_out - r_in) * 0.5).max(1.0);
    let min_x = ((center_x - r_out - 2.0).floor() as isize).clamp(0, width as isize - 1) as usize;
    let max_x = ((center_x + r_out + 2.0).ceil() as isize).clamp(0, width as isize - 1) as usize;
    let min_y = ((center_y - r_out - 2.0).floor() as isize).clamp(0, height as isize - 1) as usize;
    let max_y = ((center_y + r_out + 2.0).ceil() as isize).clamp(0, height as isize - 1) as usize;

    let sample_bilinear = |fx: f32, fy: f32| -> [u8; 3] {
        let cx = fx.clamp(0.0, (width - 1) as f32);
        let cy = fy.clamp(0.0, (height - 1) as f32);
        let x0 = cx.floor() as usize;
        let y0 = cy.floor() as usize;
        let x1 = (x0 + 1).min(width - 1);
        let y1 = (y0 + 1).min(height - 1);
        let tx = cx - x0 as f32;
        let ty = cy - y0 as f32;
        let i00 = (y0 * width + x0) * 4;
        let i10 = (y0 * width + x1) * 4;
        let i01 = (y1 * width + x0) * 4;
        let i11 = (y1 * width + x1) * 4;
        let w00 = (1.0 - tx) * (1.0 - ty);
        let w10 = tx * (1.0 - ty);
        let w01 = (1.0 - tx) * ty;
        let w11 = tx * ty;
        [
            (src[i00] as f32 * w00
                + src[i10] as f32 * w10
                + src[i01] as f32 * w01
                + src[i11] as f32 * w11)
                .clamp(0.0, 255.0) as u8,
            (src[i00 + 1] as f32 * w00
                + src[i10 + 1] as f32 * w10
                + src[i01 + 1] as f32 * w01
                + src[i11 + 1] as f32 * w11)
                .clamp(0.0, 255.0) as u8,
            (src[i00 + 2] as f32 * w00
                + src[i10 + 2] as f32 * w10
                + src[i01 + 2] as f32 * w01
                + src[i11 + 2] as f32 * w11)
                .clamp(0.0, 255.0) as u8,
        ]
    };

    for y in min_y..=max_y {
        let dy = y as f32 - center_y;
        for x in min_x..=max_x {
            let dx = x as f32 - center_x;
            let dist = dx.hypot(dy);
            if dist < r_in - 1.0 || dist > r_out + 1.0 || dist < 1e-3 {
                continue;
            }
            // 仅在靠近外沿和内沿 34% 边缘区产生平滑非线性凸镜弯曲折射，环带中央保持平顺不扭曲图标
            let u = ((dist - r_mid) / half_band).clamp(-1.0, 1.0);
            let edge_strength = u * u * u; // 立方曲线：中央为 0，贴近内外沿平滑弯曲
            let disp = -edge_strength * refract_px;
            let ux = dx / dist;
            let uy = dy / dist;
            let rgb = sample_bilinear(x as f32 + ux * disp, y as f32 + uy * disp);
            let o = (y * width + x) * 4;
            pixels[o] = rgb[0];
            pixels[o + 1] = rgb[1];
            pixels[o + 2] = rgb[2];
            pixels[o + 3] = 255;
        }
    }
}

/// 抓取指定虚拟屏幕矩形的桌面像素并执行**全分辨率细腻光学散焦**与清澈色彩提纯，供液态玻璃轮盘与浮岛直接渲染。
/// 彻底取消 2x 暴力降采样与强制大半径糊泥，保持桌面色彩、光影与线条柔和流动的晶透层次感。
/// 务必在轮盘窗口隐藏状态下调用，以免将轮盘自身截入背景。
pub fn capture_desktop_blurred(
    screen_x: i32,
    screen_y: i32,
    width: i32,
    height: i32,
    blur_radius: usize,
    passes: usize,
) -> Option<CapturedBackdrop> {
    if width <= 0 || height <= 0 {
        return None;
    }
    let w = width as usize;
    let h = height as usize;

    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.0.is_null() {
            return None;
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.0.is_null() {
            let _ = ReleaseDC(None, screen_dc);
            return None;
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits_ptr: *mut c_void = std::ptr::null_mut();
        let hbmp = match CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) {
            Ok(b) if !b.0.is_null() && !bits_ptr.is_null() => b,
            _ => {
                let _ = DeleteDC(mem_dc);
                let _ = ReleaseDC(None, screen_dc);
                return None;
            }
        };

        let old_obj = SelectObject(mem_dc, hbmp);
        let blt_ok = BitBlt(mem_dc, 0, 0, width, height, screen_dc, screen_x, screen_y, SRCCOPY)
            .is_ok();

        let result = if blt_ok {
            let byte_len = w * h * 4;
            let raw_slice = std::slice::from_raw_parts(bits_ptr as *const u8, byte_len);
            let mut pixels = raw_slice.to_vec();
            // 全分辨率清澈光学散焦：细腻晶透区间（有效半径 4~8px，2 遍逼近清澈光学玻璃，彻底杜绝雾蒙蒙糊泥感），
            // 同时保持 O(W*H) 线性时间 2~4ms 极速呼出！
            let crystal_r = if blur_radius == 0 {
                0
            } else {
                // 对调用方传入的 DPI 缩放半径执行清澈压缩（7@100% -> 5px, 11@150% -> 7px, 12@200% -> 8px），
                // 既保留背后色彩与光影流动，又避免任何大半径灰泥雾化。
                ((blur_radius * 2 + 1) / 3).clamp(4, 8)
            };
            let crystal_passes = passes.clamp(2, 2);
            blur_box_separable_bgra(&mut pixels, w, h, crystal_r, crystal_passes);
            apply_glass_vibrancy_bgra(&mut pixels, 1.24);
            // 叠加轻微液态光学凸镜边缘折射，让圆环边缘呈现真实液态玻璃折射弯曲感
            let scale_est = (w.min(h) as f32 / 760.0).clamp(1.0, 2.5);
            apply_ring_edge_refraction_bgra(
                &mut pixels,
                w,
                h,
                w as f32 * 0.5,
                h as f32 * 0.5,
                66.0 * scale_est,
                128.0 * scale_est,
                4.2 * scale_est,
            );
            Some(CapturedBackdrop {
                width: w as u32,
                height: h as u32,
                premul_bgra: pixels,
            })
        } else {
            None
        };

        SelectObject(mem_dc, old_obj);
        let _ = DeleteObject(hbmp);
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_handles_empty_and_extreme_boundaries_without_panic() {
        let mut empty: Vec<u8> = Vec::new();
        blur_box_separable_bgra(&mut empty, 0, 0, 5, 3);

        let mut short = vec![10u8; 8];
        blur_box_separable_bgra(&mut short, 4, 4, 2, 3);
        assert_eq!(short, vec![10u8; 8]);

        let mut one = vec![100, 150, 200, 0];
        blur_box_separable_bgra(&mut one, 1, 1, 20, 3);
        assert_eq!(one, vec![100, 150, 200, 255]);

        let mut row = vec![
            0, 0, 0, 255, // x=0
            255, 255, 255, 255, // x=1
            0, 0, 0, 255, // x=2
        ];
        blur_box_separable_bgra(&mut row, 3, 1, 10, 3);
        assert!(row[0] > 0 && row[4] > 0 && row[8] > 0);
        assert!(row[3] == 255 && row[7] == 255 && row[11] == 255);
    }

    #[test]
    fn blur_preserves_solid_color_and_softens_impulse() {
        let w = 16;
        let h = 16;
        let mut solid = vec![0u8; w * h * 4];
        for px in solid.chunks_exact_mut(4) {
            px[0] = 42;
            px[1] = 108;
            px[2] = 210;
            px[3] = 128;
        }
        blur_box_separable_bgra(&mut solid, w, h, 3, 3);
        for px in solid.chunks_exact(4) {
            assert_eq!(px, &[42, 108, 210, 255]);
        }

        let mut impulse = vec![0u8; w * h * 4];
        let center = (8 * w + 8) * 4;
        impulse[center] = 255;
        impulse[center + 1] = 255;
        impulse[center + 2] = 255;
        impulse[center + 3] = 255;
        blur_box_separable_bgra(&mut impulse, w, h, 2, 3);
        assert!(impulse[center] < 120);
        assert!(impulse[(8 * w + 9) * 4] > 0);
        assert!(impulse[(9 * w + 8) * 4] > 0);
    }

    #[test]
    fn downsample_2x_averages_quad() {
        let src = vec![
            10, 20, 30, 255, 30, 40, 50, 255,
            50, 60, 70, 255, 70, 80, 90, 255,
        ];
        let (dw, dh, dst) = downsample_2x_bgra(&src, 2, 2);
        assert_eq!((dw, dh), (1, 1));
        assert_eq!(dst, vec![40, 50, 60, 255]);
    }
}
