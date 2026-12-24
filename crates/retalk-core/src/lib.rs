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
//!     prompt::{build_masked_prompt, build_prompt},
//!     ChatContext, RelationshipRole, ReplyMode,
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
//!     let role = ctx.contact_name.as_deref()
//!         .and_then(|name| roles.lookup(&ctx.app_name, name))
//!         .unwrap_or(&RelationshipRole::Auto);
//!     let mut masker = PiiMasker::new();
//!     let prompt = if config.privacy.pii_masking {
//!         build_masked_prompt(ctx, role, mode, &mut masker)
//!     } else {
//!         build_prompt(ctx, role, mode)
//!     };
//!     let client = OpenAiClient::new(config.active_provider()?).await?;
//!     let text = client.stream_chat_completion(&prompt, cancel, preview).await?;
//!     Ok(masker.unmask(&text))
//! }
//! ```
#![forbid(unsafe_code)]

pub mod config;
pub mod layout_parser;
pub mod llm;
pub mod ocr;
pub mod privacy;
pub mod prompt;
pub mod types;

pub use types::*;
