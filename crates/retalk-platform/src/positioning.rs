use crate::{ScreenPoint, ScreenRect};

/// Align with the caret in logical screen pixels. Keep an eight-pixel gap
/// on either side of the line. Oversized overlays start at the work area origin.
pub fn compute_overlay_position(
    caret: ScreenRect,
    overlay_size: (u32, u32),
    work_area: ScreenRect,
) -> ScreenPoint {
    const GAP: i64 = 8;
    let (width, height) = overlay_size;
    let left = i64::from(work_area.x);
    let top = i64::from(work_area.y);
    let right = left + i64::from(work_area.width);
    let bottom = top + i64::from(work_area.height);
    let below = i64::from(caret.y) + i64::from(caret.height) + GAP;
    let y = if below + i64::from(height) <= bottom {
        below
    } else {
        i64::from(caret.y) - GAP - i64::from(height)
    };
    let fit = |value: i64, start: i64, end: i64, size: u32| {
        let last = (end - i64::from(size)).clamp(start, i64::from(i32::MAX));
        value.clamp(start, last) as i32
    };
    ScreenPoint {
        x: fit(i64::from(caret.x), left, right, width),
        y: fit(y, top, bottom, height),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: ScreenRect = ScreenRect { x: -900, y: -40, width: 900, height: 600 };

    #[test]
    fn fits_exactly_below_then_flips_and_clamps_right() {
        let mut caret = ScreenRect { x: -500, y: 432, width: 1, height: 20 };
        let place = |c| compute_overlay_position(c, (300, 100), AREA);
        assert_eq!(place(caret), ScreenPoint { x: -500, y: 460 });
        caret.y += 1;
        caret.x = -10;
        assert_eq!(place(caret), ScreenPoint { x: -300, y: 325 });
        caret.x = -901;
        assert_eq!(place(caret).x, -900);
    }

    #[test]
    fn clamps_both_axes_even_when_nothing_fits() {
        let caret = ScreenRect { x: i32::MAX, y: i32::MAX, width: 0, height: u32::MAX };
        assert_eq!(
            compute_overlay_position(caret, (u32::MAX, u32::MAX), AREA),
            ScreenPoint { x: -900, y: -40 }
        );
        assert_eq!(
            compute_overlay_position(caret, (10, 20), ScreenRect::default()),
            ScreenPoint::default()
        );
        assert_eq!(compute_overlay_position(caret, (10, 20), AREA).y, 540);
    }
}
