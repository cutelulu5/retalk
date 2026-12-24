//! Shared keyboard fallback for editors without a usable native text interface.
//! The selection anchor stays at the original caret while its active end moves.
use crate::PlatformResult;
use std::{thread, time::Duration};

pub(crate) const CLIPBOARD_DELAY: Duration = Duration::from_millis(80);

#[derive(Clone, Copy)]
pub(crate) enum Edit<'a> {
    Probe,
    Paste { text: &'a str, original: Option<&'a str> },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Chord {
    Start,
    SelectToStart,
    SelectToEnd,
    Left,
    Right,
    Copy,
    Paste,
}

/// One foreground-checked, clipboard-preserving transaction. A copy must
/// return only the new selection, never the previous clipboard contents.
pub(crate) trait Keyboard {
    fn send(&self, keys: &[Chord]) -> PlatformResult<()>;
    fn copy(&mut self, keys: &[Chord]) -> PlatformResult<Option<String>>;
    fn paste(&mut self, text: &str) -> PlatformResult<()>;
}

// A failed copy or paste can leave a range selected. Collapse it so the
// user's next keystroke won't replace the draft. send() checks foreground
// again and must not redirect these keys to a different window.
fn copy_selection(
    keys: &mut impl Keyboard, chords: &[Chord], collapse: Chord,
) -> PlatformResult<Option<String>> {
    keys.copy(chords).inspect_err(|_| {
        let _ = keys.send(&[collapse]);
    })
}

pub(crate) fn run(edit: Edit<'_>, keys: &mut impl Keyboard) -> PlatformResult<Option<String>> {
    use Chord::*;
    let result = match edit {
        Edit::Probe => {
            let before = copy_selection(keys, &[SelectToStart, Copy], Right)?;
            let after = copy_selection(keys, &[SelectToEnd, Copy], Left)?;
            // Left collapses a forward selection back to its anchor. If the
            // caret was at the end there is no selection and Left would move it.
            if after.is_some() {
                keys.send(&[Left])?;
            }
            let mut text = before.unwrap_or_default();
            text.push_str(after.as_deref().unwrap_or_default());
            return Ok((!text.is_empty()).then_some(text));
        }
        Edit::Paste { original: Some(original), text } => {
            // Verify the exact range that will receive the paste. Never send
            // Backspace: a failed paste must leave the original text intact.
            let selected = copy_selection(keys, &[Start, SelectToEnd, Copy], Right)?;
            if !selected.as_deref().is_some_and(|s| same_text(s, original)) {
                keys.send(&[Right])?;
                return Err("草稿已修改或无法选中，请重新触发".into());
            }
            keys.paste(text).inspect_err(|_| {
                let _ = keys.send(&[Right]);
            })
        }
        Edit::Paste { original: None, text } => keys.paste(text),
    };
    result.map(|_| None)
}

fn same_text(selected: &str, original: &str) -> bool {
    selected == original || selected.replace("\r\n", "\n") == original.replace("\r\n", "\n")
}

pub(crate) fn copied_stamp(
    before: u32,
    mut read: impl FnMut() -> PlatformResult<u32>,
) -> PlatformResult<Option<u32>> {
    // A busy editor can finish its first Copy after the usual delay. Give
    // it time before selecting the other half, without issuing a second Copy.
    for delay in [CLIPBOARD_DELAY, CLIPBOARD_DELAY / 2, CLIPBOARD_DELAY / 2] {
        thread::sleep(delay);
        let after = read()?;
        if after != before {
            return Ok(Some(after));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::VecDeque};
    use Chord::*;

    #[derive(Default)]
    struct Editor {
        copies: VecDeque<Option<String>>,
        chords: RefCell<Vec<Chord>>,
        pasted: Option<String>,
        reject_paste: bool,
    }

    impl Keyboard for Editor {
        fn send(&self, keys: &[Chord]) -> PlatformResult<()> {
            self.chords.borrow_mut().extend(keys);
            Ok(())
        }
        fn copy(&mut self, keys: &[Chord]) -> PlatformResult<Option<String>> {
            self.send(keys)?;
            self.copies.pop_front().ok_or_else(|| "copy failed".into())
        }
        fn paste(&mut self, text: &str) -> PlatformResult<()> {
            if self.reject_paste { return Err("paste failed".into()); }
            self.pasted = Some(text.to_owned());
            self.send(&[Paste])
        }
    }

    #[test]
    fn copy_and_paste_failures_collapse_selection_without_deleting_the_draft() {
        let replace = Edit::Paste { text: "建议", original: Some("原稿") };
        for (edit, copied, collapse) in [
            (Edit::Probe, None, Right),
            (Edit::Probe, Some("前半段"), Left),
            (replace, None, Right),
            (replace, Some("原稿"), Right),
        ] {
            let mut editor = Editor { reject_paste: true, ..Default::default() };
            if let Some(text) = copied {
                editor.copies.push_back(Some(text.into()));
            }
            assert!(run(edit, &mut editor).is_err());
            assert_eq!(editor.chords.borrow().last(), Some(&collapse));
            assert!(editor.pasted.is_none());
        }
    }

    #[test]
    fn reads_both_sides_without_reusing_the_first_copy_at_the_end() {
        for (left, right) in [("", ""), ("", "后"), ("前", ""), (" 你今天\n", "干的啥活，🙂 ")] {
            let mut editor = Editor::default();
            for side in [left, right] {
                editor.copies.push_back((!side.is_empty()).then(|| side.to_owned()));
            }
            let draft = run(Edit::Probe, &mut editor).unwrap();
            assert_eq!(draft.unwrap_or_default(), format!("{left}{right}"));
            let mut expected = vec![SelectToStart, Copy, SelectToEnd, Copy];
            if !right.is_empty() { expected.push(Left); }
            assert_eq!(editor.chords.into_inner(), expected);
            assert!(editor.pasted.is_none());
        }
    }

    #[test]
    fn only_pastes_over_the_verified_range() {
        for selected in [None, Some("已变更"), Some("原稿\r\n第二行")] {
            let mut editor = Editor::default();
            editor.copies.push_back(selected.map(str::to_owned));
            let edit = Edit::Paste { text: "润色后", original: Some("原稿\n第二行") };
            let matched = selected == Some("原稿\r\n第二行");
            assert_eq!(run(edit, &mut editor).is_ok(), matched);
            assert_eq!(editor.pasted.as_deref(), matched.then_some("润色后"));
            assert!(editor.chords.borrow().starts_with(&[Start, SelectToEnd, Copy]));
        }
        let mut editor = Editor::default();
        run(Edit::Paste { text: " 回复\n", original: None }, &mut editor).unwrap();
        assert_eq!(editor.chords.into_inner(), [Paste]);
    }

    #[test]
    fn detects_a_late_copy_and_rejects_stale_clipboard_data() {
        let mut reads = 0;
        let changed = copied_stamp(3, || {
            reads += 1;
            Ok(if reads == 2 { 4 } else { 3 })
        }).unwrap();
        assert_eq!(changed, Some(4));
        assert_eq!(reads, 2);
        assert_eq!(copied_stamp(3, || Ok(3)).unwrap(), None);
    }
}
