//! Chat context only. The editor's text comes from the platform backend.
mod area;
pub use area::ChatArea;

mod mail;
#[cfg(test)]
mod tests;
pub use mail::is_email_window;

use crate::{
    profiles::ProfileSkip, ChatContext, ChatMessage, ConversationKind, OcrBox, Rect, ScreenPoint,
    SenderRole,
};
use regex::Regex;
use std::sync::LazyLock;

#[derive(Debug, Default)]
struct Line {
    text: String,
    rect: Rect,
}

fn pct(value: i32, percent: i32) -> i32 {
    (i64::from(value) * i64::from(percent) / 100) as i32
}

/// Parse precomputed boxes with the conventional IM input boundary.
pub fn parse_layout(
    app_name: &str,
    window_title: &str,
    width: u32,
    height: u32,
    boxes: &[OcrBox],
) -> ChatContext {
    parse_context(app_name, window_title, width, height, boxes, None)
}

/// Use the same panel boundaries for masking and interpreting the OCR boxes.
pub fn parse_context(
    app_name: &str, window_title: &str, width: u32, height: u32, boxes: &[OcrBox],
    area: Option<ChatArea>,
) -> ChatContext {
    let w = i32::try_from(width).unwrap_or(i32::MAX);
    let h = i32::try_from(height).unwrap_or(i32::MAX);
    let top = area.and_then(|a| a.header).unwrap_or_else(|| pct(h, 12));
    let email = is_email_window(app_name, window_title);
    let area = area.unwrap_or_else(|| ChatArea::default_for(h));
    let input = area.bottom.min(h);
    let w = if email { w } else { w.min(area.right) };
    let frame = if email { Rect::new(0, 0, w, h) } else { Rect::new(area.left, 0, w, input) };
    let mut lines = collect_lines(boxes, frame);
    let left = if email {
        mail::panel_left(&lines, w)
    } else if area.left > 0 {
        area.left
    } else {
        main_left(&lines, w, top)
    };
    lines.retain(|line| line.rect.x1 >= left);
    let mut ctx = ChatContext {
        app_name: app_name.to_owned(),
        x_main_left: left,
        x_main_right: w,
        input_anchor: ScreenPoint {
            x: left.saturating_add(24).min(w),
            y: input.saturating_add(36).min(h),
        },
        ..Default::default()
    };
    if email {
        ctx.kind = ConversationKind::Email;
        mail::parse(&mut ctx, &lines, window_title);
        return ctx;
    }

    let mut header = Vec::new();
    let mut history = Vec::new();
    for line in &lines {
        match line.rect.center().y {
            y if y < top && is_contact_label(&line.text) => header.push(line),
            y if y < top => {}
            _ => history.push(line),
        }
    }
    // Larger fonts win. For equal heights prefer the first left/central text.
    ctx.contact_name = header
        .into_iter()
        .filter(|line| line.rect.center().x <= left + pct(w - left, 80))
        .min_by_key(|line| (-line.rect.height(), line.rect.y1, line.rect.x1))
        .map(|line| line.text.clone());
    ctx.messages = messages(&history, left, w);
    ctx
}

/// A plausible display label for the preview is not always a reliable identity.
/// Personalization requires one unambiguous, high-confidence IM header.
pub(crate) fn direct_contact<'a>(
    ctx: &'a ChatContext, area: Option<ChatArea>, boxes: &[OcrBox], app: &str,
) -> Result<&'a str, ProfileSkip> {
    use ProfileSkip::{NoMessages, NotPrivate, UnclearHeader, Unsupported};
    let panel = area.ok_or(Unsupported)?;
    let header = panel.header.ok_or(Unsupported)?;
    let name = ctx.contact_name.as_deref().ok_or(UnclearHeader)?.trim();
    static GROUP: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r"(?i)群|频道|讨论组|聊天室|会议室|文件传输助手|服务通知|订阅号|公众号|成员|[（(\[]\s*\d+\s*人?\s*[）)\]]|\d+\s*人$|\b(group|channel|members?)\b",
    ).unwrap());
    if ctx.kind != ConversationKind::InstantMessage {
        return Err(Unsupported);
    }
    if GROUP.is_match(name)
        || ctx.messages.iter().any(|m| m.speaker.is_some()
            || (m.sender == SenderRole::System && m.text.contains('群')))
    {
        return Err(NotPrivate);
    }
    if !ctx.messages.iter().any(|m| matches!(m.sender, SenderRole::Other | SenderRole::Me)) {
        return Err(NoMessages);
    }
    if name.chars().count() > 64 || name.chars().any(char::is_control) || !is_contact_label(name) {
        return Err(UnclearHeader);
    }
    let labels = boxes.iter().filter(|b| {
        let center = b.rect.center();
        center.y >= 0 && center.y < header && center.x >= panel.left && center.x < panel.right
            && is_contact_label(b.text.trim())
    });
    // WeChat header icons can yield several weak OCR labels. Only trust an
    // exact match to the preview name, and require stronger evidence then.
    let mut confidence = None;
    let mut threshold = 0.85;
    for label in labels {
        let text = label.text.trim();
        if GROUP.is_match(text) {
            return Err(NotPrivate);
        }
        if text == name {
            if confidence.is_some() {
                return Err(UnclearHeader);
            }
            confidence = Some(label.confidence);
        } else if app == "wechat" && (0.0..0.70).contains(&label.confidence) {
            threshold = 0.95;
        } else {
            return Err(UnclearHeader);
        }
    }
    if confidence.is_some_and(|score| (threshold..=1.0).contains(&score)) {
        Ok(name)
    } else {
        Err(UnclearHeader)
    }
}

// Some engines return word boxes and others full lines. Join neighbours only
// within a row and at typographic distances. A gutter must survive this step.
fn collect_lines(boxes: &[OcrBox], frame: Rect) -> Vec<Line> {
    let mut words: Vec<_> = boxes
        .iter()
        .filter_map(|b| {
            let text = b.text.trim();
            if text.is_empty() || !b.confidence.is_finite() || b.confidence < 0.0 {
                return None;
            }
            Some(Line {
                text: text.to_owned(),
                rect: frame.intersection(b.rect)?,
            })
        })
        .collect();
    words.sort_by_key(|line| (line.rect.center().y, line.rect.x1));
    let mut lines: Vec<Line> = Vec::new();
    let mut row = words.as_mut_slice();
    while let Some(first) = row.first() {
        let base = first.rect;
        let len = row
            .iter()
            .take_while(|line| {
                let delta = line.rect.center().y - base.center().y;
                delta <= (base.height().min(line.rect.height()) / 2).max(1)
            })
            .count();
        let (current, rest) = row.split_at_mut(len);
        current.sort_by_key(|line| line.rect.x1);
        let start = lines.len();
        for word in current {
            if let Some(prev) = lines[start..].last_mut() {
                let gap = word.rect.x1 - prev.rect.x2;
                let em = prev.rect.height().max(word.rect.height());
                if gap <= em {
                    // Join CJK fragments without introducing spaces.
                    let latin = |c: Option<char>| {
                        c.is_some_and(|c| c.is_ascii_alphanumeric())
                    };
                    if gap > 0 && latin(prev.text.chars().last())
                        && latin(word.text.chars().next())
                    {
                        prev.text.push(' ');
                    }
                    prev.text.push_str(&word.text);
                    prev.rect = prev.rect.union(word.rect);
                    continue;
                }
            }
            lines.push(std::mem::take(word));
        }
        row = rest;
    }
    lines
}

// Apply only to possible headers. The same text, e.g. "e-", may be a
// perfectly valid message and must survive in the conversation history.
fn is_contact_label(text: &str) -> bool {
    const LABELS: &[&str] = &[
        "搜索", "查找", "通讯录", "会话", "消息", "聊天信息", "微信", "企业微信",
        "QQ", "飞书", "钉钉", "WeChat", "Weixin", "Search", "Chat", "Chats", "Contacts",
    ];
    let text = text.trim();
    if !text.chars().any(char::is_alphanumeric)
        || LABELS.iter().any(|label| text.eq_ignore_ascii_case(label))
        || is_time(text)
    {
        return false;
    }
    // Toolbar icons often OCR as one Latin character next to a line.
    // Keep single-letter names and names with internal separators.
    let stem = text.trim_matches(|c: char| {
        c.is_whitespace() || "-‐‑‒–—−－_|｜·.…".contains(c)
    });
    !(stem != text && stem.len() == 1 && stem.as_bytes()[0].is_ascii_alphanumeric())
}

static DATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?ix)^
        (?:
            今天|昨天|前天|today|yesterday
            |(?:星期|周)[一二三四五六日天]
            |(?:\d{4}[-/.年])?\d{1,2}[-/.月]\d{1,2}日?
        )\s*",
    )
    .unwrap()
});

static TIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?ix)^(?:上午|下午|晚上|凌晨|中午)?\s*
        (?:[01]?\d|2[0-3])\s*[:：]\s*[0-5]\d(?:[:：][0-5]\d)?\s*(?:am|pm)?$",
    )
    .unwrap()
});

fn is_time(text: &str) -> bool {
    let rest = DATE.find(text).map_or(text, |date| &text[date.end()..]);
    rest.is_empty() || TIME.is_match(rest)
}

// A standalone window can contain an entire column of short left messages.
// Require an independent list cue: search UI, a right-aligned time summary,
// or a title that starts where the main panel would begin.
fn main_left(lines: &[Line], w: i32, top: i32) -> i32 {
    let min = pct(w, 20);
    let max = pct(w, 32);
    let mut rows = 0;
    let mut last_y = None;
    let mut search = false;
    let mut time_edge = 0;
    let mut column_edge = 0;
    let mut title_start = None;
    let mut body_start = w;

    for line in lines {
        let r = line.rect;
        let c = r.center();
        if c.y < top {
            if c.x < pct(w, 25)
                && matches!(line.text.as_str(), "搜索" | "查找" | "通讯录" | "Search" | "Contacts")
            {
                search = true;
            }
            if is_contact_label(&line.text) && (min..=pct(w, 40)).contains(&r.x1)
                && (c.x - w / 2).abs() > pct(w, 6)
            {
                title_start.get_or_insert(r.x1);
            }
            continue;
        }

        if r.x2 <= pct(w, 36) {
            if r.x1 < pct(w, 18) {
                if last_y.is_none_or(|y| c.y - y > r.height() / 2) {
                    rows += 1;
                    last_y = Some(c.y);
                }
                column_edge = column_edge.max(r.x2);
            }
            let summary = line
                .text
                .rsplit_once(char::is_whitespace)
                .is_some_and(|(_, end)| is_time(end));
            if r.x2 >= pct(w, 18)
                && (summary || (r.x1 >= pct(w, 12) && is_time(&line.text)))
            {
                time_edge = time_edge.max(r.x2);
                continue;
            }
        }
        if r.x1 >= min {
            body_start = body_start.min(r.x1);
        }
    }

    let list_cue = time_edge > 0 || search;
    let separate_columns = rows >= 2 || (rows == 0 && body_start < w);
    let guess = match title_start {
        Some(x) if list_cue || separate_columns => x - pct(w, 2),
        _ if rows >= 2 && list_cue => time_edge.max(column_edge) + pct(w, 2),
        _ => return 0,
    };

    // A title can have more padding than the first incoming bubble.
    guess
        .min(if time_edge > 0 { time_edge + pct(w, 2) } else { w })
        .max(time_edge)
        .clamp(min, max)
        .min(body_start)
        .min(title_start.unwrap_or(w))
}

fn side(line: &Line, left: i32, right: i32) -> SenderRole {
    let mid = left.midpoint(right);
    let offset = line.rect.center().x - mid;
    let width = right - left;
    if offset.abs() <= pct(width, 8) && line.rect.width() <= pct(width, 60) {
        if is_time(&line.text) {
            return SenderRole::Time;
        }
        const NOTICES: &[&str] = &[
            "撤回了", "以下是新消息", "以下为新消息", "以上是打招呼",
            "加入了群聊", "退出了群聊", "重新编辑", "已开启朋友验证",
            "你们已经是好友", "拍了拍", "消息已撤回", "系统提示",
        ];
        if NOTICES.iter().any(|s| line.text.contains(s)) {
            return SenderRole::System;
        }
    }
    if offset > 0 {
        SenderRole::Me
    } else {
        SenderRole::Other
    }
}

fn nickname(name: &Line, body: &Line) -> bool {
    let h = body.rect.height();
    let gap = body.rect.y1 - name.rect.y2;
    name.rect.height() <= pct(h, 85) && (0..=h).contains(&gap)
        && (name.rect.x1 - body.rect.x1).abs() <= h && name.text.chars().count() <= 24
        && !name.text.ends_with(['。', '？', '！', '?', '!', '，', ','])
}

fn continuation(
    prev: &Line,
    next: &Line,
    role: SenderRole,
    next_role: SenderRole,
) -> bool {
    if !matches!(role, SenderRole::Me | SenderRole::Other)
        || !matches!(next_role, SenderRole::Me | SenderRole::Other)
    {
        return false;
    }
    let a = prev.rect;
    let b = next.rect;
    let h = a.height().min(b.height());
    let gap = b.y1 - a.y2;
    if gap < -(h / 4) || gap > pct(h, 60) || h < pct(a.height().max(b.height()), 72) {
        return false;
    }
    // A short final line in a right-hand bubble can itself be left of centre.
    let align_left = (a.x1 - b.x1).abs() <= h;
    let align_right = role == SenderRole::Me && (a.x2 - b.x2).abs() <= h;
    (align_left || align_right)
        && (role == next_role || (align_left && b.width() < a.width()))
}

fn messages(lines: &[&Line], left: i32, right: i32) -> Vec<ChatMessage> {
    let mut out = Vec::new();
    let roles: Vec<_> = lines.iter().map(|line| side(line, left, right)).collect();
    let is_nickname = |i: usize| {
        roles[i] == SenderRole::Other && roles.get(i + 1) == Some(&SenderRole::Other)
            && nickname(lines[i], lines[i + 1])
    };
    let mut i = 0;
    while i < lines.len() {
        let speaker = if is_nickname(i) {
            i += 1;
            Some(lines[i - 1].text.clone())
        } else {
            None
        };
        let mut msg = ChatMessage {
            sender: roles[i],
            speaker,
            text: lines[i].text.clone(),
            rect: lines[i].rect,
        };
        i += 1;
        while i < lines.len() && !is_nickname(i)
            && continuation(lines[i - 1], lines[i], msg.sender, roles[i])
        {
            msg.text.push('\n');
            msg.text.push_str(&lines[i].text);
            msg.rect = msg.rect.union(lines[i].rect);
            i += 1;
        }
        out.push(msg);
    }
    out
}

fn join_lines(lines: &[&Line]) -> String {
    lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n")
}
