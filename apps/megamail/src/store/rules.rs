//! Automated server-synced mail rules and smart sender categorization engine.
//!
//! Persisted in `~/.config/megamail/rules.json` and shared across:
//! 1. Live event-driven incoming sync in [`MailStore`](super::MailStore),
//! 2. Full server-wide IMAP sweeps (`organize_account_imap` via Settings → Rules / `Ctrl+K`),
//! 3. Headless CLI (`megamail organize [--apply]`).

use std::io::Read as _;
use std::path::Path;

use megamail_core::worker::{ServerOrganizeRule, ServerRuleAction};
use serde::{Deserialize, Serialize};

const FILE: &str = "rules.json";
const MAX_BYTES: u64 = 512 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum AutoRuleAction {
    /// Mark read and move to the account's real server Trash folder.
    Trash,
    /// Mark read and archive out of Inbox.
    Archive,
    /// Strip Gmail's `\Important` label (`-X-GM-LABELS (\Important)`) without deleting.
    StripGmailImportant,
    /// Non-destructively copy/label into an IMAP category folder (creates it if missing).
    CopyLabel(String),
}

impl AutoRuleAction {
    pub fn badge(&self) -> String {
        match self {
            Self::Trash => "Auto-Trash".to_owned(),
            Self::Archive => "Auto-Archive".to_owned(),
            Self::StripGmailImportant => "Strip Important".to_owned(),
            Self::CopyLabel(lbl) => format!("Label: {lbl}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoRule {
    pub id: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub gmail_only: bool,
    /// Case-insensitive substrings matched against `"From Name <from@addr>"` (OR'd).
    pub sender_patterns: Vec<String>,
    /// Optional case-insensitive substrings matched against Subject (OR'd if non-empty).
    pub subject_patterns: Vec<String>,
    /// Case-insensitive substrings that prevent matching (e.g. `noreply@github.com`).
    pub exclude_patterns: Vec<String>,
    pub action: AutoRuleAction,
}

impl Default for AutoRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            description: String::new(),
            enabled: true,
            gmail_only: false,
            sender_patterns: Vec::new(),
            subject_patterns: Vec::new(),
            exclude_patterns: Vec::new(),
            action: AutoRuleAction::Archive,
        }
    }
}

impl AutoRule {
    /// Test whether a message header matches this rule (used for live incoming mail).
    pub fn matches(&self, from_addr: &str, from_name: &str, subject: &str) -> bool {
        if !self.enabled {
            return false;
        }
        let sender_blob =
            format!("{} <{}>", from_name.trim(), from_addr.trim()).to_ascii_lowercase();
        let subj_low = subject.to_ascii_lowercase();

        if self.exclude_patterns.iter().any(|ex| {
            let ex_low = ex.trim().to_ascii_lowercase();
            !ex_low.is_empty() && (sender_blob.contains(&ex_low) || subj_low.contains(&ex_low))
        }) {
            return false;
        }

        let sender_ok = if self.sender_patterns.is_empty() {
            true
        } else {
            self.sender_patterns.iter().any(|pat| {
                let p = pat.trim().to_ascii_lowercase();
                !p.is_empty() && sender_blob.contains(&p)
            })
        };
        let subj_ok = if self.subject_patterns.is_empty() {
            true
        } else {
            self.subject_patterns.iter().any(|pat| {
                let p = pat.trim().to_ascii_lowercase();
                !p.is_empty() && subj_low.contains(&p)
            })
        };

        (!self.sender_patterns.is_empty() || !self.subject_patterns.is_empty())
            && sender_ok
            && subj_ok
    }

    /// Translate this rule into a server-side IMAP `UID SEARCH` rule for full-mailbox sweeps.
    pub fn to_server_rule(&self) -> Option<ServerOrganizeRule> {
        if !self.enabled {
            return None;
        }
        let action = match &self.action {
            AutoRuleAction::Trash => ServerRuleAction::Trash,
            AutoRuleAction::StripGmailImportant => ServerRuleAction::StripGmailImportant,
            AutoRuleAction::CopyLabel(label) => ServerRuleAction::CopyLabel(label.clone()),
            AutoRuleAction::Archive => return None,
        };

        let mut exclude_clause = String::new();
        for ex in &self.exclude_patterns {
            let clean = ex.trim().replace('"', "");
            if !clean.is_empty() {
                exclude_clause.push_str(&format!(" NOT FROM \"{clean}\""));
            }
        }

        let mut search_queries = Vec::new();
        for pat in &self.sender_patterns {
            let clean = pat.trim().replace('"', "");
            if !clean.is_empty() {
                search_queries.push(format!("FROM \"{clean}\"{exclude_clause}"));
            }
        }
        for pat in &self.subject_patterns {
            let clean = pat.trim().replace('"', "");
            if !clean.is_empty() {
                search_queries.push(format!("SUBJECT \"{clean}\"{exclude_clause}"));
            }
        }
        if search_queries.is_empty() {
            return None;
        }

        Some(ServerOrganizeRule {
            id: self.id.clone(),
            name: self.name.clone(),
            search_queries,
            action,
            gmail_only: self.gmail_only,
        })
    }
}

/// Returns `true` for noisy automated CI / PR bots that should never appear in `Important`.
pub fn is_noisy_ci_bot(from_addr: &str, from_name: &str) -> bool {
    let addr = from_addr.to_ascii_lowercase();
    let name = from_name.to_ascii_lowercase();
    if addr.contains("noreply@github.com") {
        return false;
    }
    name.contains("coderabbitai[bot]")
        || name.contains("github-actions[bot]")
        || name.contains("strix-security[bot]")
        || name.contains("matari-copybara[bot]")
        || name.contains("cloudflare-workers-and-pages[bot]")
        || name.contains("dependabot[bot]")
        || name.contains("vercel[bot]")
        || name.contains("renovate[bot]")
        || (addr.contains("notifications@github.com") && name.contains("[bot]"))
}

/// Returns `true` for security, 2FA, or failed-payment alerts that deserve `Important` visibility.
pub fn is_high_priority_alert(sender_email_lower: &str, subject_lower: &str) -> bool {
    if sender_email_lower.contains("failed-payments@") {
        return true;
    }
    const ALERT_HINTS: &[&str] = &[
        "payment failed",
        "action required",
        "security alert",
        "new sign-in",
        "verification code",
        "two-factor",
        "passkey",
        "suspicious sign",
        "billing failure",
        "card declined",
        "account suspended",
        "domain expir",
    ];
    ALERT_HINTS.iter().any(|h| subject_lower.contains(h))
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RuleStore {
    pub rules: Vec<AutoRule>,
}

impl RuleStore {
    pub fn load_or_seed() -> Self {
        let loaded = megamail_core::config::config_base()
            .map(|dir| Self::load_from(&dir.join(FILE)))
            .unwrap_or_default();
        if !loaded.rules.is_empty() {
            return loaded;
        }
        Self::seeded()
    }

    pub fn seeded() -> Self {
        Self {
            rules: vec![
                AutoRule {
                    id: "rule-ci-bots-trash".into(),
                    name: "Auto-Trash CI & Code Bot Spam".into(),
                    description: "Marks read & trashes CodeRabbit, GitHub Actions, Strix, Copybara, Cloudflare Pages, Dependabot & Vercel bot notifications on the real server. Keeps GitHub security/billing alerts.".into(),
                    enabled: true,
                    gmail_only: false,
                    sender_patterns: vec![
                        "coderabbitai[bot]".into(),
                        "github-actions[bot]".into(),
                        "strix-security[bot]".into(),
                        "matari-copybara[bot]".into(),
                        "cloudflare-workers-and-pages[bot]".into(),
                        "dependabot[bot]".into(),
                        "vercel[bot]".into(),
                    ],
                    subject_patterns: Vec::new(),
                    exclude_patterns: vec!["noreply@github.com".into()],
                    action: AutoRuleAction::Trash,
                },
                AutoRule {
                    id: "rule-gmail-de-important-noise".into(),
                    name: "Keep Gmail Important Strictly Human & Priority".into(),
                    description: "Strips Gmail's auto-applied Important label from automated bots, royalties, digests, social alerts, and bulk notifications without deleting any email.".into(),
                    enabled: true,
                    gmail_only: true,
                    sender_patterns: vec![
                        "notifications@github.com".into(),
                        "curveroyaltysystems.com".into(),
                        "ascap.com".into(),
                        "redditmail.com".into(),
                        "mail.instagram.com".into(),
                        "embark.email".into(),
                        "steampowered.com".into(),
                        "service.tiktok.com".into(),
                        "ads-service.tiktok.com".into(),
                        "mail.loops.so".into(),
                        "notifications.polar.sh".into(),
                        "notice.aliexpress.com".into(),
                        "info.aliexpress.com".into(),
                        "secrettelaviv.com".into(),
                        "applemusicforartists-noreply@".into(),
                        "toolost.com".into(),
                        "substack.com".into(),
                        "bitwarden.com".into(),
                        "doola.com".into(),
                        "anatome.co.il".into(),
                    ],
                    subject_patterns: Vec::new(),
                    exclude_patterns: vec!["noreply@github.com".into()],
                    action: AutoRuleAction::StripGmailImportant,
                },
                AutoRule {
                    id: "rule-cat-finance".into(),
                    name: "Finance, Banking & Tax".into(),
                    description: "Labels banking, invoicing, tax authorities, and payment statements across Gmail & IMAP.".into(),
                    enabled: true,
                    gmail_only: true,
                    sender_patterns: vec![
                        "mercury.com".into(),
                        "stripe.com".into(),
                        "doola.com".into(),
                        "btl.gov.il".into(),
                        "taxes.gov.il".into(),
                        "wise.com".into(),
                        "zohobooks.com".into(),
                        "fourthwall.com".into(),
                        "gumroad.com".into(),
                        "invoice+statements@mail.anthropic.com".into(),
                    ],
                    subject_patterns: Vec::new(),
                    exclude_patterns: Vec::new(),
                    action: AutoRuleAction::CopyLabel("Finance".into()),
                },
                AutoRule {
                    id: "rule-cat-music".into(),
                    name: "Music & Royalties".into(),
                    description: "Labels royalty statements, distributors, PROs, and artist portals.".into(),
                    enabled: true,
                    gmail_only: true,
                    sender_patterns: vec![
                        "curveroyaltysystems.com".into(),
                        "ascap.com".into(),
                        "applemusicforartists-noreply@".into(),
                        "toolost.com".into(),
                        "bandcamp.com".into(),
                        "label-engine.com".into(),
                        "nocopyrightsounds.com".into(),
                        "artists.spotify.com".into(),
                    ],
                    subject_patterns: Vec::new(),
                    exclude_patterns: Vec::new(),
                    action: AutoRuleAction::CopyLabel("Music".into()),
                },
                AutoRule {
                    id: "rule-cat-product-ops".into(),
                    name: "Product & Ops".into(),
                    description: "Labels Polar sales pings, Loops emails, and AnatoMe telemetry.".into(),
                    enabled: true,
                    gmail_only: true,
                    sender_patterns: vec![
                        "notifications.polar.sh".into(),
                        "mail.loops.so".into(),
                        "anatome.co.il".into(),
                    ],
                    subject_patterns: Vec::new(),
                    exclude_patterns: Vec::new(),
                    action: AutoRuleAction::CopyLabel("Product Ops".into()),
                },
                AutoRule {
                    id: "rule-cat-orders".into(),
                    name: "Orders & Delivery".into(),
                    description: "Labels shipping notices, couriers, and delivery receipts.".into(),
                    enabled: true,
                    gmail_only: true,
                    sender_patterns: vec![
                        "aliexpress.com".into(),
                        "postil.co.il".into(),
                        "wolt.com".into(),
                    ],
                    subject_patterns: Vec::new(),
                    exclude_patterns: Vec::new(),
                    action: AutoRuleAction::CopyLabel("Orders".into()),
                },
            ],
        }
    }

    pub fn load_from(path: &Path) -> Self {
        let mut bytes = Vec::new();
        let ok = std::fs::File::open(path)
            .and_then(|f| f.take(MAX_BYTES).read_to_end(&mut bytes))
            .is_ok();
        if !ok {
            return Self::default();
        }
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = megamail_core::config::config_base()
            .ok_or_else(|| "Rules config directory unavailable.".to_owned())?;
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Could not encode rules: {e}"))?;
        megamail_core::config::write_private_file(&dir.join(FILE), &json)
            .map_err(|e| format!("Could not save rules: {e}"))
    }

    pub fn to_server_rules(&self) -> Vec<ServerOrganizeRule> {
        self.rules
            .iter()
            .filter_map(AutoRule::to_server_rule)
            .collect()
    }

    pub fn toggle(&mut self, id: &str) {
        if let Some(r) = self.rules.iter_mut().find(|r| r.id == id) {
            r.enabled = !r.enabled;
        }
    }

    pub fn upsert(&mut self, rule: AutoRule) {
        if let Some(existing) = self.rules.iter_mut().find(|r| r.id == rule.id) {
            *existing = rule;
        } else {
            self.rules.push(rule);
        }
    }

    pub fn delete(&mut self, id: &str) {
        self.rules.retain(|r| r.id != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_ci_bot_rule_matches_bots_and_spares_security_and_humans() {
        let store = RuleStore::seeded();
        let bot_rule = &store.rules[0];
        assert!(bot_rule.matches(
            "notifications@github.com",
            "coderabbitai[bot]",
            "Re: [Matari-Audio/matari] PR #42"
        ));
        assert!(bot_rule.matches(
            "notifications@github.com",
            "github-actions[bot]",
            "[Matari-Audio/matari] Run failed"
        ));
        assert!(!bot_rule.matches(
            "noreply@github.com",
            "GitHub",
            "[GitHub] Please verify your device"
        ));
        assert!(!bot_rule.matches(
            "notifications@github.com",
            "chatgpt-codex-connector[bot]",
            "Re: PR #99 review"
        ));
        assert!(!bot_rule.matches("ariel@gmail.com", "Ariel", "Quick sync tomorrow"));
    }

    #[test]
    fn noisy_bot_and_priority_alert_helpers() {
        assert!(is_noisy_ci_bot(
            "notifications@github.com",
            "coderabbitai[bot]"
        ));
        assert!(!is_noisy_ci_bot("noreply@github.com", "GitHub"));
        assert!(is_high_priority_alert(
            "noreply@github.com",
            "security alert: new passkey"
        ));
        assert!(is_high_priority_alert(
            "failed-payments@mail.anthropic.com",
            "invoice"
        ));
    }
}
