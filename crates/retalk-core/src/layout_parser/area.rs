//! IM context excludes the composer before any pixels are sent to OCR.
//! Keep the frame size so recognition coordinates remain window-relative.
use super::pct;
use crate::Rect;
use image::RgbaImage;

// A fixed-width contact list can occupy a small fraction of an ultrawide
// display, or over half of a narrow chat window.
const SIDEBAR_MIN: i32 = 5;
const SIDEBAR_MAX: i32 = 65;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ChatArea {
    pub(super) left: i32,
    pub(super) bottom: i32,
}

impl ChatArea {
    pub(super) fn default_for(height: i32) -> Self {
        Self { left: 0, bottom: pct(height, 75) }
    }

    /// Floating and mail editors may have useful conversation below them.
    pub fn mask_editor(image: &mut RgbaImage, editor: Rect) {
        let (w, h) = image.dimensions();
        let Some(r) = editor.intersection(Rect::new(0, 0, w as i32, h as i32)) else {
            return;
        };
        let stride = w as usize * 4;
        let rows = &mut image.as_mut()[r.y1 as usize * stride..r.y2 as usize * stride];
        for row in rows.chunks_exact_mut(stride) {
            row[r.x1 as usize * 4..r.x2 as usize * 4].fill(255);
        }
    }

    /// Prefer the native editor bounds, then long panel separators, then
    /// conventional IM proportions. No text recognition is used here.
    pub fn mask(image: &mut RgbaImage, editor: Option<Rect>) -> Self {
        let (w, h) = image.dimensions();
        let mut area = Self::default_for(h as i32);
        if w == 0 || h == 0 { return area; }
        let editor = editor.and_then(|r| r.intersection(Rect::new(0, 0, w as i32, h as i32)));
        // Separate a wide WeChat contact list even when text in the sidebar
        // is larger or clearer than the current contact's name.
        // A separate navigation rail can create two full-height dividers.
        // The one nearest the conversation is the rightmost of the two.
        area.left = divider(w, SIDEBAR_MIN, SIDEBAR_MAX, h, |x, y| {
            contrast(image, (x - 1, y), (x, y))
        }).next_back().unwrap_or(0) as i32;
        if let Some(editor) = editor.filter(|r| r.y2 >= pct(h as i32, 60)) {
            area.bottom = editor.y1;
            let side = pct(w as i32, SIDEBAR_MIN).max(64)..=pct(w as i32, SIDEBAR_MAX);
            if area.left == 0 && side.contains(&editor.x1) {
                area.left = editor.x1.saturating_sub(24).max(0);
            }
        } else {
            let left = area.left as u32;
            let panel = w - left;
            let edge = |y, x| contrast(image, (x + left, y - 1), (x + left, y));
            // A wide message may span most of the panel but usually stops
            // short of at least one margin. Check both ends of the separator.
            if let Some(y) = divider(h, 30, 95, panel, edge)
                .find(|&y| edge(y, panel / 12) && edge(y, panel - panel / 12)) {
                area.bottom = y as i32;
            }
            if let Some(editor) = editor {
                Self::mask_editor(image, editor);
            }
        }
        let stride = w as usize * 4;
        let (chat, input) = image.as_mut().split_at_mut(area.bottom as usize * stride);
        input.fill(255);
        if area.left > 0 {
            for row in chat.chunks_exact_mut(stride) {
                row[..area.left as usize * 4].fill(255);
            }
        }
        area
    }
}

fn contrast(image: &RgbaImage, a: (u32, u32), b: (u32, u32)) -> bool {
    let a = image.get_pixel(a.0, a.1);
    let b = image.get_pixel(b.0, b.1);
    (0..3).any(|c| a[c].abs_diff(b[c]) >= 6)
}

fn divider(
    length: u32, from: i32, to: i32, span: u32, edge: impl Fn(u32, u32) -> bool,
) -> impl DoubleEndedIterator<Item = u32> {
    // Sample across the inner 90% of the panel. Short edges of a bubble,
    // glyphs or the send button must not be treated as a panel boundary.
    let start = pct(length as i32, from) as u32;
    let end = if length < 100 || span < 100 { 0 } else { pct(length as i32, to) as u32 };
    (start..end).filter(move |&at| {
        (1..=40).filter(|&i| edge(at, span * (i + 2) / 45)).take(34).count() == 34
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn masks_sidebar_and_resized_editor_without_changing_chat_pixels() {
        let mut frame = RgbaImage::from_fn(1000, 800, |x, y| {
            let v = if x < 160 { 160 } else if x < 421 { 230 } else if y >= 480 { 255 } else { 246 };
            Rgba([v, v, v, 255])
        });
        frame.put_pixel(500, 500, Rgba([0, 0, 0, 255]));
        let area = ChatArea::mask(&mut frame, None);
        assert_eq!(area, ChatArea { left: 421, bottom: 480 });
        assert_eq!(frame.get_pixel(420, 32).0, [255; 4]);
        assert_eq!(frame.get_pixel(421, 479).0, [246, 246, 246, 255]);
        assert_eq!(frame.get_pixel(500, 500).0, [255; 4]);
    }

    #[test]
    fn distinguishes_the_input_border_from_a_large_message_on_wide_and_narrow_windows() {
        for w in [760, 970, 3200] {
            let mut frame = RgbaImage::from_fn(w, 800, |x, y| {
                let v = if x < 452 {
                    238
                } else if (y == 390 || y == 391) && x > 462 {
                    227
                } else if (275..346).contains(&y) && x > 452 + (w - 452) / 8 {
                    160
                } else {
                    250
                };
                Rgba([v, v, v, 255])
            });
            let area = ChatArea::mask(&mut frame, None);
            assert_eq!(area, ChatArea { left: 452, bottom: 390 });
            assert_eq!(frame.get_pixel(w - 65, 300).0[0], 160);
        }
    }

    #[test]
    fn native_editor_can_be_taller_or_shorter_than_the_default() {
        for y in [190, 405, 675] {
            let mut frame = RgbaImage::new(1000, 800);
            let area = ChatArea::mask(&mut frame, Some(Rect::new(24, y, 965, 745)));
            assert_eq!(area.bottom, y);
            assert_eq!(frame.get_pixel(345, y as u32 - 1).0, [0; 4]);
            assert_eq!(frame.get_pixel(345, y as u32).0, [255; 4]);
        }
    }

    #[test]
    fn masks_a_floating_editor_without_erasing_the_history_below_it() {
        let mut frame = RgbaImage::new(1000, 800);
        ChatArea::mask(&mut frame, Some(Rect::new(270, 80, 1010, 340)));
        assert_eq!(frame.get_pixel(269, 80).0, [0; 4]);
        assert_eq!(frame.get_pixel(270, 80).0, [255; 4]);
        assert_eq!(frame.get_pixel(999, 339).0, [255; 4]);
        assert_eq!(frame.get_pixel(270, 340).0, [0; 4]);
    }
}
