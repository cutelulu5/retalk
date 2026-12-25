//! Local-only observations.
use crate::{ChatMessage, SenderRole};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::VecDeque;

const WINDOW: usize = 64;
const MIN_SAMPLES: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Length {
    Short,
    Medium,
    Long,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Natural,
    Polite,
    Casual,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Style {
    pub length: Length,
    pub tone: Tone,
    pub commas: bool,
    pub emoji: bool,
    pub questions: bool,
    #[serde(default, rename = "omit_period", skip_serializing, deserialize_with = "crate::config::ignore_period")]
    pub _legacy_period: (),
}

impl Style {
    /// Never quote OCR text in a style description.
    pub fn summary(&self) -> String {
        let mut items = vec![match self.length {
            Length::Short => "常用短句",
            Length::Medium => "通常一两句话",
            Length::Long => "常写较详细的消息",
        }];
        match self.tone {
            Tone::Polite => items.push("常用礼貌用语"),
            Tone::Casual => items.push("常用口语语气词"),
            Tone::Natural => (),
        }
        if self.commas {
            items.push("常用逗号衔接");
        }
        if self.questions {
            items.push("常用问句");
        }
        if self.emoji {
            items.push("常用表情");
        }
        items.join("，")
    }
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Traits {
    pub me: Option<Style>,
    pub peer: Option<Style>,
}

// Ignore terminal stops consistently for deduplication and length thresholds.
// This normalization is local to observations and never changes the message.
fn sample_chars(text: &str) -> impl Iterator<Item = char> + '_ {
    text.trim().trim_end_matches(['。', '.']).chars().filter(|c| !c.is_whitespace())
}

// Persist only a keyed deduplication tag and small feature flags per message.
// The per-contact key is local, never a contact ID or a credential.
fn tag(key: &[u8], text: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts arbitrary key lengths");
    for c in sample_chars(text) {
        let c = match c {
            ',' => '，',
            '?' => '？',
            '!' => '！',
            _ => c,
        };
        mac.update(c.encode_utf8(&mut [0; 4]).as_bytes());
    }
    format!("{:x}", mac.finalize().into_bytes())[..32].to_owned()
}

const SHORT: u16 = 1;
const LONG: u16 = 2;
const POLITE: u16 = 4;
const CASUAL: u16 = 8;
const COMMA: u16 = 16;
const EMOJI: u16 = 32;
const QUESTION: u16 = 64;

fn flags(text: &str) -> u16 {
    let mut bits = match sample_chars(text).count() {
        0..=12 => SHORT,
        35.. => LONG,
        _ => 0,
    };
    let has = |terms: &[&str]| terms.iter().any(|s| text.contains(s));
    if has(&["您", "请问", "请您", "麻烦", "劳烦", "辛苦", "感谢", "多谢", "烦请"]) {
        bits |= POLITE;
    }
    if has(&["哈哈", "好嘞", "嘿嘿", "收到啦", "嗯嗯", "好哒", "呀", "哇", "啦", "～", "~"])
    {
        bits |= CASUAL;
    }
    if text.contains(['，', ',']) {
        bits |= COMMA;
    }
    if text.chars().any(|c| matches!(c, '\u{1f300}'..='\u{1faff}' | '\u{2600}'..='\u{27bf}'))
        || has(&["[微笑]", "[捂脸]", "[呲牙]", "[抱拳]", "[愉快]", "[笑哭]", "[强]"])
    {
        bits |= EMOJI;
    }
    if text.contains(['？', '?']) {
        bits |= QUESTION;
    }
    bits
}

#[derive(Default, Serialize, Deserialize)]
struct History {
    rounds: u8,
    samples: VecDeque<(String, u16)>,
}

impl History {
    fn add(&mut self, id: String, text: &str) -> bool {
        if self.samples.iter().any(|s| s.0 == id) {
            return false;
        }
        if self.samples.len() == WINDOW {
            self.samples.pop_front();
        }
        self.samples.push_back((id, flags(text)));
        true
    }

    fn style(&self) -> Option<Style> {
        let n = self.samples.len();
        if n < MIN_SAMPLES || self.rounds < 2 {
            return None;
        }
        let count = |flag| self.samples.iter().filter(|(_, bits)| bits & flag != 0).count();
        let (polite, casual) = (count(POLITE), count(CASUAL));
        Some(Style {
            length: if count(SHORT) * 2 > n {
                Length::Short
            } else if count(LONG) * 2 > n {
                Length::Long
            } else {
                Length::Medium
            },
            tone: if polite > casual && polite * 3 >= n {
                Tone::Polite
            } else if casual > polite && casual * 3 >= n {
                Tone::Casual
            } else {
                Tone::Natural
            },
            commas: count(COMMA) * 3 >= n,
            emoji: count(EMOJI) * 3 >= n,
            questions: count(QUESTION) * 2 >= n,
            _legacy_period: (),
        })
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Observations {
    me: History,
    peer: History,
    inserted: VecDeque<String>,
}

impl Observations {
    pub(super) fn observe(&mut self, key: &[u8], messages: &[ChatMessage]) -> bool {
        let (mut me, mut peer) = (false, false);
        // Bound each capture below the retention window so repeatedly seeing the
        // same long history cannot continuously evict and re-add old messages.
        for msg in messages.iter().rev().take(32).rev() {
            let text = msg.text.trim();
            if text.is_empty()
                || msg.speaker.is_some()
                || text.starts_with(['>', '「'])
                || text.contains("://")
                || matches!(text, "[图片]" | "[动画表情]" | "[语音]" | "[文件]" | "[视频]")
            {
                continue;
            }
            match msg.sender {
                SenderRole::Me => {
                    let id = tag(key, text);
                    if !self.inserted.contains(&id) {
                        me |= self.me.add(id, text);
                    }
                }
                SenderRole::Other => peer |= self.peer.add(tag(key, text), text),
                SenderRole::System | SenderRole::Time => (),
            }
        }
        if me {
            self.me.rounds = self.me.rounds.saturating_add(1);
        }
        if peer {
            self.peer.rounds = self.peer.rounds.saturating_add(1);
        }
        me || peer
    }

    pub(super) fn exclude_inserted(&mut self, key: &[u8], text: &str) {
        let id = tag(key, text);
        self.inserted.retain(|old| old != &id);
        self.inserted.push_back(id);
        if self.inserted.len() > WINDOW {
            self.inserted.pop_front();
        }
    }

    pub(super) fn counts(&self) -> [usize; 2] {
        [self.me.samples.len(), self.peer.samples.len()]
    }

    pub(super) fn traits(&self) -> Traits {
        Traits { me: self.me.style(), peer: self.peer.style() }
    }
}
