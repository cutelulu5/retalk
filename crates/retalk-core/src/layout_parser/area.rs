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
    pub(super) right: i32,
    pub(super) header: Option<i32>,
}

impl ChatArea {
    pub(super) fn default_for(height: i32) -> Self {
        Self { left: 0, bottom: pct(height, 75), right: i32::MAX, header: None }
    }

    /// Only crop to the detected conversation panel for known messengers.
    pub fn has_chat_profile(self) -> bool {
        self.header.is_some()
    }

    /// The crop includes the contact header. Coordinates refer to the original window.
    pub fn bounds(self, width: u32) -> Rect {
        Rect::new(self.left, 0, self.right.min(width as i32), self.bottom)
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
        area.apply(image);
        area
    }

    fn apply(self, image: &mut RgbaImage) {
        let area = self;
        let w = image.width();
        let right = area.right.min(w as i32) as usize * 4;
        let stride = w as usize * 4;
        let (chat, input) = image.as_mut().split_at_mut(area.bottom as usize * stride);
        input.fill(255);
        if area.left > 0 || right < stride {
            for row in chat.chunks_exact_mut(stride) {
                row[..area.left as usize * 4].fill(255);
                row[right..].fill(255);
            }
        }
    }
}

// Logical-pixel search limits, not fixed crops. Detached chats often have
// neither a navigation rail nor a contact list.
struct Profile {
    sidebar_max: i32,
    details_max: i32,
    title_height: i32,
    composer_inset: i32,
}

impl Profile {
    fn for_app(app: &str) -> Option<Self> {
        Some(match ChatArea::messenger_id(app)? {
            "wechat" | "wecom" =>
                Self { sidebar_max: 520, details_max: 360, title_height: 64, composer_inset: 20 },
            "qq" | "tim" =>
                Self { sidebar_max: 480, details_max: 350, title_height: 60, composer_inset: 16 },
            "feishu" | "lark" =>
                Self { sidebar_max: 620, details_max: 540, title_height: 84, composer_inset: 24 },
            "dingtalk" =>
                Self { sidebar_max: 560, details_max: 460, title_height: 72, composer_inset: 20 },
            _ => return None,
        })
    }
}

impl ChatArea {
    /// Map platform aliases to a stable application ID without conflating
    /// products whose layouts happen to be similar.
    pub(crate) fn messenger_id(app: &str) -> Option<&'static str> {
        let name = app.rsplit(['/', '\\']).next()?.trim().to_ascii_lowercase();
        let name = name.strip_suffix(".exe").unwrap_or(&name);
        Some(match name {
            "wechat" | "weixin" | "weixinapp" | "com.tencent.wechat" | "com.tencent.weixin"
            | "微信" => "wechat",
            "企业微信" | "wxwork" | "wecom" => "wecom",
            "qq" | "qqnt" | "linuxqq" | "com.tencent.qq" | "腾讯qq" => "qq",
            "tim" => "tim",
            "feishu" | "飞书" | "bytedance-feishu" | "com.bytedance.feishu" => "feishu",
            "lark" | "larksuite" => "lark",
            "钉钉" | "dingtalk" | "com.alibabainc.dingtalk" => "dingtalk",
            _ => return None,
        })
    }
    pub(super) fn known_messenger(app: &str) -> bool {
        Self::messenger_id(app).is_some()
    }

    pub fn mask_window(image: &mut RgbaImage, editor: Option<Rect>, app: &str, scale: f64) -> Self {
        let Some(profile) = Profile::for_app(app) else { return Self::mask(image, editor) };
        let (w, h) = (image.width() as i32, image.height() as i32);
        if !(0.5..=8.0).contains(&scale) || w < 200 || h < 180 {
            return Self::mask(image, editor);
        }
        let px = |v: i32| (f64::from(v) * scale).round() as i32;
        let editor = editor.and_then(|r| r.intersection(Rect::new(0, 0, w, h)));
        let composer = editor.filter(|r| r.y2 >= pct(h, 60) && r.y1 > 0);
        let inset = px(profile.composer_inset);
        let min_chat = px(220).min(w / 2);
        let mut left = 0;
        let mut right = w;
        // Test persistent boundaries across the window, including the title
        // and composer. A short vertical edge of a bubble is not a panel.
        let left_limit = px(profile.sidebar_max).min(pct(w, 65)).min(w - min_chat)
            .min(composer.map_or(w, |r| r.x1 + inset));
        let right_limit = (w - px(profile.details_max)).max(pct(w, 50))
            .max(composer.map_or(0, |r| r.x2 - inset));
        let edge = |x: i32, y: i32, dx: i32, dy: i32| {
            let a = image.get_pixel(x as u32, y as u32);
            let b = image.get_pixel((x - dx) as u32, (y - dy) as u32);
            (0..3).any(|c| a[c].abs_diff(b[c]) >= 4)
        };
        let columns: Vec<_> = (px(36)..w - px(36)).filter(|&x| {
            (x <= left_limit || x >= right_limit) &&
                (1..=40).filter(|i| edge(x, h * i / 41, 1, 0)).count() >= 31
        }).collect();
        // A native editor gives an independent anchor even for borderless
        // panels. Avoid treating its inner padding as an extra sidebar.
        if let Some(r) = composer.filter(|r| r.width() >= min_chat) {
            if r.x1 >= px(112) && r.x1 - inset <= left_limit { left = r.x1 - inset; }
            if w - r.x2 >= px(112) { right = r.x2 + inset; }
        }
        // In narrow windows one separator can denote either a wide contact
        // list or a details panel. The composer divider ends at the chat edge.
        let panel_rule = |a: i32, b: i32| {
            (pct(h, 38)..pct(h, 95)).any(|y| {
                (1..=10).all(|i| edge(a + (b - a) * i / 11, y, 0, 1))
            })
        };
        for &x in &columns {
            if x > left_limit || x > right - min_chat || x < left - inset { continue; }
            if x >= right_limit && composer.is_none()
                && (left >= px(112) || (panel_rule(left, x) && !panel_rule(x, w))) {
                break;
            }
            left = x;
        }
        if let Some(&x) = columns.iter().find(|&&x| x >= right_limit && x >= left + min_chat) {
            right = x;
        }
        let span = right - left;
        let horizontal = |y: i32| {
            let at = |i| edge(left + span * i / 44, y, 0, 1);
            at(4) && at(40) && (2..=42).filter(|&i| at(i)).count() >= 34
        };
        let header = (px(36)..=px(profile.title_height + 36).min(h / 3))
            .filter(|&y| horizontal(y)).min_by_key(|y| (y - px(profile.title_height)).abs())
            .unwrap_or(px(profile.title_height).min(h / 5));
        let limit = composer.map_or(pct(h, 95), |r| r.y1);
        let start = composer.map_or(pct(h, 38), |r| r.y1 - px(60)).max(header + 1);
        let bottom = (start..=limit).find(|&y| horizontal(y))
            .unwrap_or_else(|| composer.map_or(pct(h, 75), |r| r.y1));
        let area = Self { left, right, header: Some(header), bottom };
        if let Some(r) = editor { Self::mask_editor(image, r); }
        area.apply(image);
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
        assert_eq!(area, ChatArea { left: 421, bottom: 480, ..ChatArea::default_for(800) });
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
            assert_eq!(area, ChatArea { left: 452, bottom: 390, ..ChatArea::default_for(800) });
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

#[cfg(test)]
mod window_tests {
    use super::*;
    use crate::{layout_parser::parse_context, OcrBox, SenderRole};
    use image::Rgba;

    #[test]
    fn masks_both_panels_and_uses_chat_width_for_speaker_and_header() {
        let mut pixels = RgbaImage::from_fn(1280, 820, |x, y| {
            let v = if x < 64 { 22 } else if !(310..940).contains(&x) { 238 }
                else if y == 72 || y >= 608 { 200 } else { 245 };
            Rgba([v, v, v, 255])
        });
        for app in ["C:\\Program Files\\Weixin.exe", "QQNT", "飞书", "Lark", "钉钉"] {
            let mut frame = pixels.clone();
            let panel = ChatArea::mask_window(&mut frame, None, app, 1.0);
            assert_eq!(panel.bounds(1280), Rect::new(310, 0, 940, 608), "{app}");
            for (x, y) in [(12, 60), (309, 230), (940, 200), (400, 608)] {
                assert_eq!(frame.get_pixel(x, y).0, [255; 4]);
            }
            assert_eq!(frame.get_pixel(310, 607), pixels.get_pixel(310, 607));
            let word = |s, x, y| OcrBox::new(s, Rect::new(x, y, x + 70, y + 16), 0.96);
            let boxes = [
                word("搜索", 90, 32), word("其他会话", 110, 144), word("张经理", 332, 28),
                word("明天讨论", 350, 76), word("没问题", 680, 236),
                word("成员列表", 991, 140), word("草稿", 450, 680),
            ];
            let ctx = parse_context(app, "", 1280, 820, &boxes, Some(panel));
            assert_eq!(ctx.contact_name.as_deref(), Some("张经理"));
            assert_eq!(ctx.messages.len(), 2);
            assert_eq!(ctx.messages[0].sender, SenderRole::Other);
            assert_eq!(ctx.messages[1].sender, SenderRole::Me);
        }
        // With a native editor below a toolbar, mask the toolbar as well.
        let editor = Rect::new(332, 650, 925, 800);
        let area = ChatArea::mask_window(&mut pixels, Some(editor), "WeChat", 1.0);
        assert_eq!(area.bounds(1280), Rect::new(310, 0, 940, 608));
    }

    #[test]
    fn detached_chats_keep_left_messages_and_use_native_editor_in_borderless_layouts() {
        let mut small = RgbaImage::new(490, 650);
        let area = ChatArea::mask_window(&mut small, None, "linuxqq", 1.0);
        assert_eq!(area.bounds(490), Rect::new(0, 0, 490, 487));
        let mut wide = RgbaImage::new(1800, 1200);
        let area = ChatArea::mask_window(&mut wide, Some(Rect::new(516, 900, 1404, 1100)), "Feishu", 1.5);
        assert_eq!(area.bounds(1800), Rect::new(480, 0, 1440, 900));
        assert_eq!(wide.get_pixel(479, 799).0, [255; 4]);
        assert_eq!(wide.get_pixel(530, 900).0, [255; 4]);
        assert_eq!(wide.get_pixel(1440, 500).0, [255; 4]);
    }

    #[test]
    fn narrow_windows_disambiguate_the_same_edge_by_composer_location() {
        for details in [false, true] {
            let mut frame = RgbaImage::from_fn(720, 600, |x, y| {
                let chat = (x < 420) == details;
                let v = if !chat { 224 } else if y >= 430 { 255 } else { 245 };
                Rgba([v, v, v, 255])
            });
            let area = ChatArea::mask_window(&mut frame, None, "QQ", 1.0);
            let (left, right) = if details { (0, 420) } else { (420, 720) };
            assert_eq!(area.bounds(720), Rect::new(left, 0, right, 430));
        }
    }

    #[test]
    fn unrelated_apps_use_the_generic_layout() {
        let mut a = RgbaImage::new(900, 700);
        let mut b = a.clone();
        assert_eq!(ChatArea::mask_window(&mut a, None, "NotWeChat", 1.5), ChatArea::mask(&mut b, None));
        assert_eq!(a, b);
    }
}
