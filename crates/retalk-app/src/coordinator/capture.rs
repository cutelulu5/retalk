//! Window acquisition, OCR layout and overlay anchoring use the same captured
//! native window. No knowledge or model endpoint is touched here.
use super::{Action, Driver, Phase, Session, OVERLAY_SIZE};
use retalk_core::{
    layout_parser::{is_email_window, parse_context, ChatArea},
    ocr::LocalOcrManager,
    profiles::{Contact, ProfileSettings, ProfileSkip},
    ChatContext, Rect, ReplyMode, ScreenPoint,
};
use retalk_platform::{
    compute_overlay_position, ActiveWindowInfo, PlatformBackend, PlatformResult, ScreenRect,
};

impl Driver {
    pub(super) fn trigger(&mut self) -> PlatformResult<()> {
        self.clear()?;
        let win = self.backend.get_active_window()?;
        if self.config.privacy.is_blocked(&win.app_name) {
            return Ok(());
        }
        self.ui.send_modify(|ui| {
            ui.phase = Phase::Capturing;
            ui.position = fallback_point(win.rect);
        });
        // Keep probing and capture together on this worker. Never start a
        // second clipboard transaction while the first is still in progress.
        let backend = self.backend.clone();
        let ocr = self.ocr.clone();
        let profiles = self.config.profiles.clone();
        self.job = Box::pin(async move {
            let input = backend.probe_input_draft(&win)?;
            let mode = reply_mode(input.text);
            let context =
                capture_context(backend.as_ref(), ocr.as_deref(), &win, input.bounds, &profiles).await;
            let (chat, contact) = match context {
                Ok(chat) => chat,
                // Polishing needs only the editor. Failure to capture or run
                // local OCR must not block rewriting an already known draft.
                Err(_) if matches!(mode, ReplyMode::PolishDraft { .. }) => {
                    let reason = if profiles.enabled {
                        ProfileSkip::OcrUnavailable
                    } else {
                        ProfileSkip::Disabled
                    };
                    (parse_context(&win.app_name, &win.title, 0, 0, &[], None), Err(reason))
                }
                Err(error) => return Err(error),
            };
            Ok(Action::Captured(Box::new(Session {
                window: win,
                chat,
                mode,
                contact,
                observed: false,
                profile_id: None,
                editor_id: input.editor_id,
                caret: input.caret,
            })))
        });
        Ok(())
    }
}

fn reply_mode(text: String) -> ReplyMode {
    // Some rich-text controls leave only a zero-width cursor placeholder.
    if text
        .chars()
        .all(|c| c.is_whitespace() || matches!(c, '\u{200b}' | '\u{feff}' | '\u{2060}' | '\u{2063}'))
    {
        ReplyMode::DirectReply { intent: None }
    } else {
        ReplyMode::PolishDraft { raw_draft: text }
    }
}

async fn capture_context(
    backend: &dyn PlatformBackend,
    ocr: Option<&LocalOcrManager>,
    win: &ActiveWindowInfo,
    editor: Option<ScreenRect>,
    profiles: &ProfileSettings,
) -> PlatformResult<(ChatContext, Result<Contact, ProfileSkip>)> {
    let ocr = ocr.ok_or("预测回复需要本地 OCR，请检查 PP-OCRv6 Small 运行环境")?;
    ocr.ensure_available()?;
    let mut image = backend.capture_window_image(win)?;
    let (width, height) = image.dimensions();
    let editor = editor.map(|r| {
        let px = |v: i32| (f64::from(v) * win.scale_factor).round() as i32;
        let x = r.x.saturating_sub(win.rect.x);
        let y = r.y.saturating_sub(win.rect.y);
        Rect::new(
            px(x),
            px(y),
            px(x.saturating_add_unsigned(r.width)),
            px(y.saturating_add_unsigned(r.height)),
        )
    });
    let area = if is_email_window(&win.app_name, &win.title) {
        if let Some(editor) = editor {
            ChatArea::mask_editor(&mut image, editor);
        }
        None
    } else {
        Some(ChatArea::mask_window(&mut image, editor, &win.app_name, win.scale_factor))
    };
    let boxes = match area {
        Some(panel) if panel.has_chat_profile() => {
            ocr.recognize_chat(image, panel.bounds(width), win.scale_factor).await?
        }
        _ => ocr.recognize_at_scale(image, win.scale_factor).await?,
    };
    let chat = parse_context(&win.app_name, &win.title, width, height, &boxes, area);
    let contact = profiles.identify_with_reason(&chat, area, &boxes);
    Ok((chat, contact))
}

fn fallback_point(rect: ScreenRect) -> ScreenPoint {
    ScreenPoint {
        x: rect.x.saturating_add((f64::from(rect.width) * 0.36) as i32),
        y: rect.y.saturating_add_unsigned(rect.height.saturating_sub(48)),
    }
}

pub(super) fn overlay_position(
    backend: &dyn PlatformBackend,
    win: &ActiveWindowInfo,
    native: Option<ScreenRect>,
    anchor: Option<ScreenPoint>,
) -> ScreenPoint {
    let caret = native.or_else(|| backend.query_native_caret(win)).unwrap_or_else(|| {
        let point = anchor
            .filter(|p| p.x >= 0 && p.y > 0)
            .and_then(|p| win.to_screen(p))
            .unwrap_or_else(|| fallback_point(win.rect));
        ScreenRect { x: point.x, y: point.y, width: 1, height: 0 }
    });
    let area = backend.get_monitor_work_area(ScreenPoint { x: caret.x, y: caret.y }).unwrap_or(win.rect);
    compute_overlay_position(caret, OVERLAY_SIZE, area)
}

#[cfg(test)]
mod tests {
    use super::*;
    use retalk_platform::MockPlatformBackend;

    #[test]
    fn only_the_editor_text_selects_the_mode_without_a_length_cutoff() {
        for text in ["", "  \t\n", "\u{200b} \u{feff}", "\u{2063}"] {
            assert_eq!(reply_mode(text.into()), ReplyMode::DirectReply { intent: None });
        }
        for text in ["明天讨论下方案，".into(), "发送".into(), "  长草稿\n".repeat(10000)] {
            assert_eq!(reply_mode(text.clone()), ReplyMode::PolishDraft { raw_draft: text });
        }
    }

    #[test]
    fn positions_native_ocr_and_fallback_on_a_scaled_negative_monitor() {
        let backend = MockPlatformBackend::new();
        let mut win = backend.get_active_window().unwrap();
        win.rect = ScreenRect { x: -1200, y: 60, width: 800, height: 600 };
        win.scale_factor = 1.5;
        backend.set_monitor_work_area(Some(ScreenRect { x: -1280, y: 0, width: 1280, height: 720 }));
        let anchor = Some(ScreenPoint { x: 150, y: 180 });
        backend.set_native_caret(Some(ScreenRect { x: -900, y: 110, width: 1, height: 18 }));
        assert_eq!(overlay_position(&backend, &win, None, anchor), ScreenPoint { x: -900, y: 136 });
        backend.set_native_caret(None);
        assert_eq!(overlay_position(&backend, &win, None, anchor), ScreenPoint { x: -1100, y: 188 });
        backend.set_monitor_work_area(None);
        assert_eq!(overlay_position(&backend, &win, None, None), ScreenPoint { x: -912, y: 400 });
        win.scale_factor = 0.0;
        assert_eq!(overlay_position(&backend, &win, None, anchor), ScreenPoint { x: -912, y: 400 });
    }
}
