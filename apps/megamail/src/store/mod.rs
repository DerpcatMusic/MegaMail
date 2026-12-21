//! Lean, unified mail store and domain engine backed by `megamail-core`.

pub mod avatars;
pub mod demo;
pub mod mailbox;
pub mod mcp;
pub mod preferences;
pub mod triage;
pub mod types;

pub use mailbox::MailStore;
pub use mcp::run_mcp_stdio;
pub use types::*;
