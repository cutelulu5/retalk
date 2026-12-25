use super::{join_lines, ChatContext, ChatMessage, Line, SenderRole};
use regex::Regex;
use std::sync::LazyLock;

static MAIL_TITLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:邮箱|邮件|\b(?:outlook|thunderbird|foxmail|gmail|webmail|mail)\b)")
        .unwrap()
});

pub fn is_email_window(app_name: &str, title: &str) -> bool {
    // A group title can contain “邮件” or “邮箱”. Never let it bypass
    // messenger panel masking on a known chat client.
    if super::ChatArea::known_messenger(app_name) { return false; }
    let process = app_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        process.trim_end_matches(".exe"),
        "outlook" | "olk" | "thunderbird" | "thunderbird-bin" | "foxmail" | "mail"
    ) || MAIL_TITLE.is_match(title)
}

#[derive(Default)]
struct Part<'a> {
    from: Option<String>,
    to: Option<String>,
    subject: Option<String>,
    body: Vec<&'a Line>,
}

impl Part<'_> {
    fn mine(&self) -> bool {
        self.from.as_deref().is_some_and(|sender| {
            let label = sender.split([' ', '<', '(', '（']).next().unwrap_or_default();
            matches!(label.to_ascii_lowercase().as_str(), "我" | "本人" | "me" | "you" | "myself")
        })
    }
}

enum Header {
    From,
    To,
    Subject,
    Other,
}

fn header(text: &str) -> Option<(Header, &str)> {
    let field = text.trim_start_matches(['>', ' ']);
    let (label, value) = field.split_once([':', '：']).unwrap_or((field, ""));
    let header = match label.trim().to_ascii_lowercase().as_str() {
        "from" | "发件人" | "发送人" => Header::From,
        "to" | "收件人" => Header::To,
        "subject" | "主题" => Header::Subject,
        "sent" | "date" | "发送时间" | "日期" | "cc" | "bcc" | "抄送"
        | "密送" => Header::Other,
        _ => return None,
    };
    Some((header, value.trim()))
}

/// Unlike IM, a mail client may display both folders and an inbox list.
/// Locate the message headers and require independent evidence of a left
/// column before suppressing it. Body text is never sorted into bubbles.
pub(super) fn panel_left(lines: &[Line], width: i32) -> i32 {
    let mut headers = lines.iter().filter(|line| header(&line.text).is_some());
    let Some(first) = headers.next() else { return 0 };
    let start = first.rect.x1;
    if start < super::pct(width, 18) || start > super::pct(width, 65) {
        return 0;
    }
    let left = start.saturating_sub(24);
    let mut column = lines.iter().filter(|line| line.rect.x2 <= left);
    let folders = column.clone().any(|line| {
        matches!(
            line.text.as_str(),
            "收件箱" | "草稿箱" | "已发送" | "Inbox" | "Drafts" | "Sent"
        )
    });
    let aligned = headers.any(|line| (line.rect.x1 - start).abs() <= first.rect.height());
    if folders || (aligned && column.nth(2).is_some()) {
        left
    } else {
        0
    }
}

fn separator(text: &str) -> bool {
    let text = text.trim_matches(['-', '—', '_', ' ', '>']).to_ascii_lowercase();
    matches!(
        text.as_str(),
        "原始邮件" | "原邮件" | "转发邮件" | "original message" | "forwarded message"
    ) || (text.starts_with("on ") && text.ends_with("wrote:"))
        || text.ends_with("写道：")
}

fn mail_control(text: &str) -> bool {
    const CONTROLS: &[&str] = &[
        "发送", "转发", "回复", "全部回复", "收件箱", "已发送", "草稿箱", "新邮件",
        "写邮件", "Send", "Reply", "Reply all", "Forward", "Inbox", "Compose",
    ];
    CONTROLS.contains(&text)
}

pub(super) fn parse(ctx: &mut ChatContext, lines: &[Line], title: &str) {
    let mut parts = Vec::new();
    let mut current = Part::default();
    let mut i = 0;
    while i < lines.len() {
        let line = &lines[i];
        i += 1;
        if separator(&line.text) {
            // Preserve even an empty editor before the first quote. Otherwise
            // a quoted To header could make history look like an active draft.
            parts.push(std::mem::take(&mut current));
        } else if let Some((label, mut value)) = header(&line.text) {
            // Mail clients often draw the header label and value in two columns.
            if value.is_empty() {
                if let Some(next) = lines
                    .get(i)
                    .filter(|n| {
                        n.rect.x1 >= line.rect.x2 && n.rect.y1 < line.rect.y2
                            && header(&n.text).is_none()
                    })
                {
                    value = &next.text;
                    i += 1;
                }
            }
            let field = (!value.is_empty()).then(|| value.to_owned());
            match label {
                Header::From => {
                    if !current.body.is_empty() || current.from.is_some() {
                        parts.push(std::mem::take(&mut current));
                    }
                    current.from = field;
                }
                Header::To => current.to = field,
                Header::Subject => current.subject = field,
                // Sent, Date, CC, etc. are metadata, never message text.
                Header::Other => {}
            }
        } else if !mail_control(&line.text) {
            current.body.push(line);
        }
    }
    parts.push(current);

    let first = &parts[0];
    let compose_title = title.to_ascii_lowercase();
    let composing = ["撰写", "写信", "写邮件", "新建邮件", "compose", "new message"]
        .iter()
        .any(|s| compose_title.contains(s));
    // Only an unquoted prefix can be an editor. A message from someone else
    // remains history even if it reaches the bottom edge of the window.
    let has_draft = (first.from.is_none()
        && (first.to.is_some() || parts.len() > 1 || composing))
        || (first.mine() && composing);
    ctx.subject = parts.iter().find_map(|part| part.subject.clone());
    if has_draft {
        ctx.contact_name.clone_from(&first.to);
    }
    if ctx.contact_name.is_none() {
        ctx.contact_name = parts
            .iter()
            .filter(|p| !p.mine())
            .find_map(|p| p.from.clone());
    }

    // Top-posted threads put the latest mail first. Prompts expect oldest first.
    for part in parts.into_iter().skip(usize::from(has_draft)).rev() {
        if let Some(rect) = part.body.iter().map(|l| l.rect).reduce(|a, b| a.union(b)) {
            ctx.messages
                .push(ChatMessage {
                    sender: if part.mine() { SenderRole::Me } else { SenderRole::Other },
                    speaker: part.from,
                    text: join_lines(&part.body),
                    rect,
                });
        }
    }
}
