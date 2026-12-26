use std::f32::consts::PI;

/// 三次缓出曲线（用于柔和退场与滑移落位）。
#[inline]
pub fn ease_out_cubic(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    let inv = 1.0 - x;
    1.0 - inv * inv * inv
}

/// 轻微回弹缓出曲线（用于轮盘入场绽放与图标微弹性放大，温和克制不浮躁）。
#[inline]
pub fn ease_out_back(t: f32) -> f32 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let c1 = 1.12;
    let c3 = c1 + 1.0;
    let xm1 = t - 1.0;
    1.0 + c3 * xm1 * xm1 * xm1 + c1 * xm1 * xm1
}

/// 帧率无关指数阻尼平滑。
#[inline]
pub fn exp_smooth(cur: f32, target: f32, speed: f32, dt: f32) -> f32 {
    let clamped_dt = dt.clamp(0.0, 0.1);
    if clamped_dt <= 0.0 || speed <= 0.0 {
        return cur;
    }
    let alpha = 1.0 - (-speed * clamped_dt).exp();
    cur + (target - cur) * alpha
}

/// 计算从 `from` 到 `to` 的最短有符号角差（弧度，区间 `(-PI, PI]`）。
#[inline]
pub fn shortest_angle_diff(from: f32, to: f32) -> f32 {
    let mut diff = (to - from) % (2.0 * PI);
    if diff > PI {
        diff -= 2.0 * PI;
    } else if diff <= -PI {
        diff += 2.0 * PI;
    }
    diff
}

/// 沿最短圆弧方向做帧率无关指数阻尼角度追随。
#[inline]
pub fn exp_smooth_angle(cur: f32, target: f32, speed: f32, dt: f32) -> f32 {
    let clamped_dt = dt.clamp(0.0, 0.1);
    if clamped_dt <= 0.0 || speed <= 0.0 {
        return cur;
    }
    let diff = shortest_angle_diff(cur, target);
    let alpha = 1.0 - (-speed * clamped_dt).exp();
    cur + diff * alpha
}

/// 判断线性值是否收敛到目标阈值内。
#[inline]
pub fn converged(cur: f32, target: f32, eps: f32) -> bool {
    (target - cur).abs() <= eps
}

/// 判断角度值是否沿最短圆弧收敛到目标阈值内。
#[inline]
pub fn converged_angle(cur: f32, target: f32, eps: f32) -> bool {
    shortest_angle_diff(cur, target).abs() <= eps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_curves_hit_endpoints_and_overshoot_cleanly() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        assert!(ease_out_cubic(0.5) > 0.8);

        assert_eq!(ease_out_back(0.0), 0.0);
        assert!((ease_out_back(1.0) - 1.0).abs() < 1e-5);
        assert!(ease_out_back(0.7) > 1.0, "ease_out_back should subtly overshoot");
        assert_eq!(ease_out_back(-1.0), 0.0);
        assert!((ease_out_back(2.0) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn exp_smooth_is_framerate_independent_and_converges() {
        // 1 步 dt=0.05 应等于 5 步 dt=0.01
        let single = exp_smooth(0.0, 100.0, 14.0, 0.05);
        let mut stepped = 0.0;
        for _ in 0..5 {
            stepped = exp_smooth(stepped, 100.0, 14.0, 0.01);
        }
        assert!((single - stepped).abs() < 1e-4);

        let mut v = 0.0;
        for _ in 0..120 {
            v = exp_smooth(v, 1.0, 18.0, 1.0 / 60.0);
        }
        assert!(converged(v, 1.0, 0.001));
    }

    #[test]
    fn shortest_angle_diff_wraps_across_pi_boundary() {
        let from = 3.0;
        let to = -3.0;
        let d = shortest_angle_diff(from, to);
        assert!(d > 0.0 && d < 0.4, "expected short positive wrap, got {d}");

        let next = exp_smooth_angle(from, to, 18.0, 0.05);
        assert!(next > from);
        assert!(converged_angle(0.0, 2.0 * PI, 1e-4));
    }
}
