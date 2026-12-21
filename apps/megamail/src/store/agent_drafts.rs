//! Shared persisted review-drafts queue (`~/.config/megamail/agent-drafts.json`)
//! linking `megamail mcp` (AI agents) and the live MegaMail desktop composer.
//!
//! When an AI agent drafts an email or mass mail-merge campaign for the user to inspect,
//! it stages an [`AgentDraft`] here. The running MegaMail desktop window notices the
//! file mtime change immediately, shows an `Agent Drafts (N)` badge, and opens the
//! draft directly inside the rich Composer (with alignment, signature, attachments,
//! and Blitz live preview) so the user can review, tweak, and click Send.

use std::io::Read as _;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::store::signatures::{ComposeFont, MassRecipient, TextAlign};

const FILE: &str = "agent-drafts.json";
const MAX_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentDraft {
    pub id: String,
    /// Account email or label (optional; defaults to primary account).
    pub account: String,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub body: String,
    pub align: TextAlign,
    pub font: ComposeFont,
    pub font_size_px: u16,
    pub text_color_hex: Option<String>,
    pub signature_id: Option<String>,
    pub attachments: Vec<String>,
    /// Non-empty when staged as an individualized mass mail-merge campaign.
    pub mass_recipients: Vec<MassRecipient>,
    /// Optional agent explanation shown as a subtle banner above the composer.
    pub note: String,
    pub created_at: i64,
}

impl Default for AgentDraft {
    fn default() -> Self {
        Self {
            id: String::new(),
            account: String::new(),
            to: String::new(),
            cc: String::new(),
            bcc: String::new(),
            subject: String::new(),
            body: String::new(),
            align: TextAlign::Left,
            font: ComposeFont::Sans,
            font_size_px: 15,
            text_color_hex: None,
            signature_id: None,
            attachments: Vec::new(),
            mass_recipients: Vec::new(),
            note: String::new(),
            created_at: 0,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentDraftStore {
    pub drafts: Vec<AgentDraft>,
}

impl AgentDraftStore {
    pub fn file_path() -> std::path::PathBuf {
        megamail_core::config::config_base()
            .unwrap_or_else(|| std::env::temp_dir().join("megamail"))
            .join(FILE)
    }

    /// Cheap mtime fingerprint (nanoseconds since epoch) for live change detection.
    pub fn mtime_token() -> u128 {
        std::fs::metadata(Self::file_path())
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    }

    pub fn load() -> Self {
        Self::load_from(&Self::file_path())
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(file) = std::fs::File::open(path) else {
            return Self::default();
        };
        let mut raw = String::new();
        if file.take(MAX_BYTES).read_to_string(&mut raw).is_err() {
            return Self::default();
        }
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Self::file_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let body = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Could not encode agent drafts: {e}"))?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, body).map_err(|e| format!("Could not write agent drafts: {e}"))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("Could not commit agent drafts: {e}"))
    }

    pub fn stage(&mut self, draft: AgentDraft) {
        if let Some(existing) = self.drafts.iter_mut().find(|d| d.id == draft.id) {
            *existing = draft;
        } else {
            self.drafts.insert(0, draft);
        }
        if self.drafts.len() > 50 {
            self.drafts.truncate(50);
        }
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.drafts.len();
        self.drafts.retain(|d| d.id != id);
        self.drafts.len() != before
    }

    pub fn get(&self, id: &str) -> Option<&AgentDraft> {
        self.drafts.iter().find(|d| d.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_draft_store_roundtrip_and_remove() {
        let dir = std::env::temp_dir().join("megamail_agent_drafts_test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("drafts.json");
        let mut store = AgentDraftStore::default();
        store.stage(AgentDraft {
            id: "ad-1".into(),
            account: "daniel@matari-audio.com".into(),
            to: "alice@example.com".into(),
            subject: "Release Schedule".into(),
            body: "Hi Alice,\n\n[btn: Listen Now](https://example.com)".into(),
            align: TextAlign::Center,
            font: ComposeFont::Serif,
            font_size_px: 15,
            signature_id: Some("sig-accent".into()),
            note: "Drafted follow-up per user request".into(),
            ..Default::default()
        });
        store.save_to(&path).unwrap();

        let reloaded = AgentDraftStore::load_from(&path);
        assert_eq!(reloaded.drafts.len(), 1);
        assert_eq!(reloaded.drafts[0].align, TextAlign::Center);
        assert_eq!(reloaded.drafts[0].font, ComposeFont::Serif);

        let mut store2 = reloaded;
        assert!(store2.remove("ad-1"));
        assert!(store2.drafts.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
