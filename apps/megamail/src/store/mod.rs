//! Lean, unified mail store and domain engine backed by `megamail-core`.

pub mod avatars;
pub mod demo;
pub mod mailbox;
pub mod mcp;
pub mod preferences;
pub mod signatures;
pub mod triage;
pub mod types;

pub use mailbox::MailStore;
pub use mcp::run_mcp_stdio;
pub use signatures::{EmailSignature, SignatureStyle, compose_body_to_html, compose_body_to_plain};
pub use types::*;
