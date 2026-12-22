//! Lean, unified mail store and domain engine backed by `megamail-core`.

pub mod agent_drafts;
pub mod avatars;
pub mod demo;
pub mod mailbox;
pub mod mcp;
pub mod preferences;
pub mod rules;
pub mod signatures;
pub mod triage;
pub mod types;

pub use mailbox::MailStore;
pub use mcp::run_mcp_stdio;
pub use rules::{AutoRule, AutoRuleAction, RuleStore};
pub use signatures::{
    ComposeFont, EmailSignature, MassRecipient, QuickSnippet, RichComposeOptions, SignatureStyle,
    TextAlign, apply_merge_vars, compose_body_to_plain, compose_rich_to_html,
    parse_mass_recipients,
};
pub use types::*;
