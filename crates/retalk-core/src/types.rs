//! Coordinates in OCR output and parsed chat contexts are physical pixels
//! relative to the captured window. Only the platform layer adds the desktop
//! origin and converts to logical pixels.

use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt};

/// Half-open bounding box, with the origin at the top left.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
}

impl Rect {
    pub const fn new(x1: i32, y1: i32, x2: i32, y2: i32) -> Self {
        Self { x1, y1, x2, y2 }
    }

    pub fn width(self) -> i32 {
        self.x2.saturating_sub(self.x1).max(0)
    }

    pub fn height(self) -> i32 {
        self.y2.saturating_sub(self.y1).max(0)
    }

    pub fn center(self) -> ScreenPoint {
        ScreenPoint {
            x: self.x1.midpoint(self.x2),
            y: self.y1.midpoint(self.y2),
        }
    }

    pub fn bottom_right(self) -> ScreenPoint {
        ScreenPoint {
            x: self.x2,
            y: self.y2,
        }
    }

    pub fn union(self, other: Self) -> Self {
        Self::new(
            self.x1.min(other.x1),
            self.y1.min(other.y1),
            self.x2.max(other.x2),
            self.y2.max(other.y2),
        )
    }

    pub fn intersection(self, other: Self) -> Option<Self> {
        let r = Self::new(
            self.x1.max(other.x1),
            self.y1.max(other.y1),
            self.x2.min(other.x2),
            self.y2.min(other.y2),
        );
        (r.x1 < r.x2 && r.y1 < r.y2).then_some(r)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ScreenPoint {
    pub x: i32,
    pub y: i32,
}

/// OCR engines may return individual words or full lines. Confidence is 0..=1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OcrBox {
    pub text: String,
    pub rect: Rect,
    pub confidence: f32,
}

impl OcrBox {
    pub fn new(text: impl Into<String>, rect: Rect, confidence: f32) -> Self {
        Self {
            text: text.into(),
            rect,
            confidence,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum SenderRole {
    Other,
    Me,
    System,
    Time,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub sender: SenderRole,
    /// A group nickname or a mail sender, when visible.
    pub speaker: Option<String>,
    pub text: String,
    pub rect: Rect,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum ConversationKind {
    #[default]
    InstantMessage,
    Email,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ChatContext {
    pub app_name: String,
    pub kind: ConversationKind,
    pub contact_name: Option<String>,
    pub subject: Option<String>,
    /// Chronological order. Quoted mail threads are reversed when necessary.
    pub messages: Vec<ChatMessage>,
    pub input_anchor: ScreenPoint,
    pub x_main_left: i32,
    pub x_main_right: i32,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum RelationshipRole {
    #[default]
    Auto,
    Client,
    Leader,
    Vendor,
    Colleague,
    Custom(String),
    Named(String),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ReplyMode {
    DirectReply { intent: Option<String> },
    PolishDraft { raw_draft: String },
}

/// Serializable connection settings. Use an empty reference for a local server
/// without authentication. Secrets are resolved only when creating a client.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderConfig {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub api_key_ref: String,
    pub model: String,
    pub temperature: f32,
    /// Zero leaves the output budget to the model service.
    pub max_tokens: u32,
    /// Zero disables the total request timeout.
    pub timeout_ms: u64,
    pub stream: bool,
    /// Only a successful on/off probe in settings creates a verified choice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking: Option<crate::llm::Thinking>,
    // Older standalone profiles included this key. Never persist or use it.
    #[serde(default, rename = "supports_vision", skip_serializing)]
    pub _legacy_vision: Option<serde::de::IgnoredAny>,
    pub custom_headers: BTreeMap<String, String>,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            id: "local-ollama".into(),
            name: "Ollama".into(),
            base_url: "http://127.0.0.1:11434/v1".into(),
            api_key_ref: String::new(),
            model: "qwen2.5:14b".into(),
            temperature: 0.5,
            max_tokens: 8192,
            timeout_ms: 120_000,
            stream: true,
            thinking: None,
            _legacy_vision: None,
            custom_headers: BTreeMap::new(),
        }
    }
}

// Avoid leaking header values, URL parameters or a mistakenly pasted key.
impl fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("model", &self.model)
            .field("stream", &self.stream)
            .finish_non_exhaustive()
    }
}
