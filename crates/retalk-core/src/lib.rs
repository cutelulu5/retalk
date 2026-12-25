//! Platform-independent ReTalk engine. Screenshots and drafts stay in memory.
//!
//! The caller owns the preview and the cancellation token. Use one masker per
//! request and restore only a completed reply. Deltas may split a placeholder.
//!
//! ```no_run
//! use retalk_core::{
//!     config::{AppConfig, RoleMemory},
//!     llm::{CancellationToken, LlmError, OpenAiClient},
//!     privacy::PiiMasker,
//!     prompt::configured_prompt,
//!     ChatContext, ReplyMode,
//! };
//!
//! async fn generate(
//!     config: &AppConfig,
//!     roles: &RoleMemory,
//!     ctx: &ChatContext,
//!     mode: &ReplyMode,
//!     cancel: &CancellationToken,
//!     preview: impl FnMut(&str),
//! ) -> Result<String, LlmError> {
//!     let app = config.profiles.role_app(&ctx.app_name);
//!     let role = ctx.contact_name.as_deref()
//!         .and_then(|name| roles.lookup(&app, name))
//!         .filter(|r| config.has_role(r))
//!         .unwrap_or(&config.default_role);
//!     let mut masker = config.privacy.pii_masking.then(PiiMasker::new);
//!     let prompt = configured_prompt(config, ctx, role, mode, masker.as_mut());
//!     let client = OpenAiClient::new(config.active_provider()?).await?;
//!     let text = client.stream_chat_completion(&prompt, cancel, preview).await?;
//!     Ok(match masker { Some(m) => m.unmask(&text), None => text })
//! }
//! ```
#![cfg_attr(not(windows), forbid(unsafe_code))]
#![deny(unsafe_code)]

pub mod config;
pub mod layout_parser;
pub mod llm;
pub mod ocr;
pub mod privacy;
pub mod profiles;
pub mod prompt;
pub mod types;

pub use types::*;
