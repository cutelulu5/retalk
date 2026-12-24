use crate::{ScreenPoint, ScreenRect};

pub(super) fn scale_factor(resources: &[u8]) -> f64 {
    let resources = String::from_utf8_lossy(resources);
    resources.lines().rev().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        if !key.trim().eq_ignore_ascii_case("Xft.dpi") {
            return None;
        }
        let dpi: f64 = value.trim_end_matches('\0').trim().parse().ok()?;
        (dpi.is_finite() && dpi > 0.0).then_some(dpi / 96.0)
    }).unwrap_or(1.0)
}

pub(super) fn app_name(class: &[u8]) -> String {
    // ICCCM WM_CLASS is instance NUL class NUL.
    let mut parts = class.split(|&byte| byte == 0);
    let instance = parts.next().unwrap_or_default();
    String::from_utf8_lossy(parts.next().filter(|s| !s.is_empty()).unwrap_or(instance)).into_owned()
}

pub(super) fn distance(point: ScreenPoint, area: ScreenRect) -> i64 {
    let axis = |n: i32, start: i32, size: u32| {
        let delta = i64::from(n) - i64::from(start);
        (-delta).max(delta - i64::from(size) + 1).max(0)
    };
    axis(point.x, area.x, area.width) + axis(point.y, area.y, area.height)
}

pub(super) fn intersection(a: ScreenRect, b: ScreenRect) -> Option<ScreenRect> {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = a.x.saturating_add_unsigned(a.width).min(b.x.saturating_add_unsigned(b.width));
    let bottom = a.y.saturating_add_unsigned(a.height).min(b.y.saturating_add_unsigned(b.height));
    (x < right && y < bottom).then_some(ScreenRect {
        x, y, width: x.abs_diff(right), height: y.abs_diff(bottom),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ukui_fractional_scales_and_class_fallback() {
        for (dpi, scale) in [(120, 1.25), (144, 1.5), (168, 1.75)] {
            assert_eq!(scale_factor(format!("Xft.antialias: 1\nXft.dpi:\t{dpi}.0\n").as_bytes()), scale);
        }
        for bad in ["", "Xft.dpi: -1", "Xft.dpi: NaN", "Xft.dpi: 0", "Xft.dpi: inf"] {
            assert_eq!(scale_factor(bad.as_bytes()), 1.0);
        }
        assert_eq!(app_name(b"wechat\0WeChat\0"), "WeChat");
        assert_eq!(app_name(b"QQ\0\0"), "QQ");
    }

    #[test]
    fn clips_desktop_work_area_to_monitor_and_excludes_right_edge() {
        let left = ScreenRect { x: -900, y: 0, width: 900, height: 700 };
        let desk = ScreenRect { x: -900, y: 30, width: 2000, height: 600 };
        assert_eq!(intersection(left, desk), Some(ScreenRect { y: 30, height: 600, ..left }));
        assert_eq!(distance(ScreenPoint { x: -1, y: 0 }, left), 0);
        assert_eq!(distance(ScreenPoint { x: 0, y: 0 }, left), 1);
        assert_eq!(intersection(left, ScreenRect { x: 0, ..left }), None);
    }
}
