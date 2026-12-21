//! Splits, Screener, image trust, snooze/remind-if-no-reply, subscriptions,
//! app-password guides, and HTML-to-readable-text helpers.

use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{Datelike, Duration, Local, TimeZone, Timelike};
use megamail_core::models::Unsubscribe;
use serde::{Deserialize, Serialize};

use crate::store::types::{
    DmarcStatus, SendLaterPreset, SnoozePreset, SplitKind, SubscriptionItem,
};

const FILE: &str = "triage.json";
const MAX_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_WEB_OPEN_BATCH: usize = 3;

const NEWSLETTER_LOCAL: &[&str] = &[
    "news",
    "newsletter",
    "newsletters",
    "digest",
    "weekly",
    "daily",
    "marketing",
    "promo",
    "promotions",
    "offers",
    "deals",
    "hello",
    "editor",
    "editors",
    "letters",
    "mailing",
    "campaign",
    "community",
    "info",
    "updates",
    "update",
    "events",
    "learn",
];
const AUTOMATED_LOCAL: &[&str] = &[
    "noreply",
    "no-reply",
    "no_reply",
    "donotreply",
    "do-not-reply",
    "do_not_reply",
    "notifications",
    "notification",
    "notify",
    "alerts",
    "alert",
    "mailer",
    "mailer-daemon",
    "postmaster",
    "bounce",
    "bounces",
    "automated",
    "robot",
    "bot",
    "system",
    "support",
    "billing",
    "receipts",
    "receipt",
    "invoice",
    "invoices",
    "orders",
    "order",
    "shipping",
    "security",
    "account",
    "accounts",
    "verify",
    "verification",
    "calendar",
    "reminders",
    "reminder",
    "service",
    "services",
    "admin",
    "team",
    "help",
    "status",
    "jobs",
    "careers",
];

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn normalize_email(email: &str) -> String {
    email.trim().to_ascii_lowercase()
}

pub fn domain_of(email: &str) -> String {
    email
        .trim()
        .rsplit_once('@')
        .map(|(_, d)| d.trim_end_matches('>').to_ascii_lowercase())
        .unwrap_or_default()
}

fn local_part(address: &str) -> String {
    address
        .rsplit_once('@')
        .map_or(address, |(local, _)| local)
        .to_ascii_lowercase()
}

fn matches_word(local: &str, words: &[&str]) -> bool {
    let local = local.split('+').next().unwrap_or(local);
    words.iter().any(|word| {
        local == *word
            || local.split(['.', '-', '_']).any(|part| part == *word)
            || local.starts_with(&format!("{word}-"))
            || local.starts_with(&format!("{word}_"))
    })
}

/// Persisted triage state: screener decisions, image trust, snoozes, reminders,
/// and subscription choices.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TriageState {
    pub allowed: HashSet<String>,
    pub blocked: HashSet<String>,
    pub trusted_images: HashSet<String>,
    pub snoozed: HashMap<String, i64>,
    pub reminders: HashMap<String, i64>,
    pub unsubscribed: HashMap<String, i64>,
    pub kept_subscriptions: HashSet<String>,
}

impl TriageState {
    pub fn load() -> Self {
        let Some(path) = megamail_core::config::config_base().map(|dir| dir.join(FILE)) else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = megamail_core::config::config_base()
            .ok_or_else(|| "Triage storage is unavailable.".to_owned())?;
        self.save_to(&dir.join(FILE))
    }

    pub fn load_from(path: &Path) -> Self {
        let mut bytes = Vec::new();
        let ok = std::fs::File::open(path)
            .and_then(|file| file.take(MAX_BYTES).read_to_end(&mut bytes))
            .is_ok();
        if !ok {
            return Self::default();
        }
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Could not encode triage state: {e}"))?;
        megamail_core::config::write_private_file(path, &json)
            .map_err(|e| format!("Could not save triage state: {e}"))
    }

    /// Classify a sender into a split. Returns `None` for blocked senders
    /// (they remain visible in `SplitKind::All` only).
    pub fn classify_split(
        &self,
        address: &str,
        name: &str,
        known: bool,
        has_list_hint: bool,
    ) -> Option<SplitKind> {
        let key = normalize_email(address);
        if self.blocked.contains(&key) {
            return None;
        }
        if known || self.allowed.contains(&key) {
            return Some(SplitKind::People);
        }
        let local = local_part(&key);
        let lower_name = name.to_ascii_lowercase();
        if has_list_hint
            || matches_word(&local, NEWSLETTER_LOCAL)
            || ["newsletter", "digest", "weekly"]
                .iter()
                .any(|w| lower_name.contains(w))
        {
            return Some(SplitKind::Newsletters);
        }
        if matches_word(&local, AUTOMATED_LOCAL)
            || lower_name.contains("no-reply")
            || lower_name.contains("noreply")
        {
            return Some(SplitKind::Updates);
        }
        Some(SplitKind::Screener)
    }

    pub fn decide_screener(&mut self, address: &str, allow: bool) {
        let key = normalize_email(address);
        if key.is_empty() {
            return;
        }
        if allow {
            self.blocked.remove(&key);
            self.allowed.insert(key);
        } else {
            self.allowed.remove(&key);
            self.blocked.insert(key);
        }
    }

    /// Auto-load images/bodies by default EXCEPT DMARC Fail/Suspicious or
    /// Junk/Spam unless the user explicitly clicked Trust Sender.
    /// Junk/Spam never auto-loads remote content even if previously trusted.
    pub fn images_allowed(
        &self,
        sender_email: &str,
        dmarc: DmarcStatus,
        is_junk: bool,
        auto_load_pref: bool,
    ) -> bool {
        if is_junk {
            return false;
        }
        let key = normalize_email(sender_email);
        if self.trusted_images.contains(&key) {
            return true;
        }
        if matches!(dmarc, DmarcStatus::Fail | DmarcStatus::Suspicious) {
            return false;
        }
        auto_load_pref
    }

    pub fn trust_images_for(&mut self, sender_email: &str) {
        let key = normalize_email(sender_email);
        if !key.is_empty() {
            self.trusted_images.insert(key);
        }
    }

    pub fn set_snooze(&mut self, thread_id: &str, until_ts: i64) {
        self.snoozed.insert(thread_id.to_owned(), until_ts);
    }

    pub fn clear_snooze(&mut self, thread_id: &str) -> bool {
        self.snoozed.remove(thread_id).is_some()
    }

    pub fn is_snoozed(&self, thread_id: &str, now_ts: i64) -> bool {
        self.snoozed
            .get(thread_id)
            .is_some_and(|until| *until > now_ts)
    }

    pub fn snoozed_label(&self, thread_id: &str, now_ts: i64) -> Option<String> {
        let until = *self.snoozed.get(thread_id)?;
        if until <= now_ts {
            return None;
        }
        Some(megamail_core::datefmt::date_time(until))
    }

    /// Drops elapsed snoozes and returns the thread IDs that woke up.
    pub fn expire_due_snoozes(&mut self, now_ts: i64) -> Vec<String> {
        let due: Vec<String> = self
            .snoozed
            .iter()
            .filter_map(|(id, until)| (*until <= now_ts).then(|| id.clone()))
            .collect();
        for id in &due {
            self.snoozed.remove(id);
        }
        due
    }

    pub fn set_reminder(&mut self, thread_id: &str, remind_at_ts: i64) {
        self.reminders.insert(thread_id.to_owned(), remind_at_ts);
    }

    pub fn clear_reminder(&mut self, thread_id: &str) -> bool {
        self.reminders.remove(thread_id).is_some()
    }

    /// Cancels snooze and remind-if-no-reply state when a new inbound reply
    /// arrives on a thread. Returns `true` if either entry was cleared.
    pub fn on_inbound_reply(&mut self, thread_id: &str) -> bool {
        let cleared_snooze = self.snoozed.remove(thread_id).is_some();
        let cleared_reminder = self.reminders.remove(thread_id).is_some();
        cleared_snooze || cleared_reminder
    }

    pub fn due_reminders(&self, now_ts: i64) -> Vec<String> {
        self.reminders
            .iter()
            .filter_map(|(id, at)| (*at <= now_ts).then(|| id.clone()))
            .collect()
    }

    pub fn mark_unsubscribed(&mut self, sender_email: &str, at_ts: i64) {
        let key = normalize_email(sender_email);
        if !key.is_empty() {
            self.unsubscribed.insert(key, at_ts);
        }
    }

    pub fn is_unsubscribed(&self, sender_email: &str) -> bool {
        self.unsubscribed
            .contains_key(&normalize_email(sender_email))
    }
}

pub fn snooze_until_ts(preset: SnoozePreset, now_ts: i64) -> i64 {
    let Some(now) = Local.timestamp_opt(now_ts, 0).single() else {
        return now_ts + 3 * 3600;
    };
    let at_hour = |days: i64, hour: u32| {
        let day = now.date_naive() + Duration::days(days);
        day.and_hms_opt(hour, 0, 0)
            .and_then(|t| Local.from_local_datetime(&t).earliest())
            .map(|t| t.timestamp())
            .unwrap_or(now_ts + days * 86_400)
    };
    match preset {
        SnoozePreset::LaterToday => {
            if now.hour() < 17 {
                at_hour(0, 18)
            } else {
                now_ts + 3 * 3600
            }
        }
        SnoozePreset::TomorrowMorning => at_hour(1, 8),
        SnoozePreset::NextWeek => {
            let to_monday = (7 - now.weekday().num_days_from_monday() as i64) % 7;
            at_hour(if to_monday == 0 { 7 } else { to_monday }, 8)
        }
        SnoozePreset::ThreeDays => now_ts + 3 * 86_400,
    }
}

pub fn send_later_ts(preset: SendLaterPreset, now_ts: i64) -> i64 {
    let Some(now) = Local.timestamp_opt(now_ts, 0).single() else {
        return now_ts + 3600;
    };
    let at_hour = |days: i64, hour: u32| {
        let day = now.date_naive() + Duration::days(days);
        day.and_hms_opt(hour, 0, 0)
            .and_then(|t| Local.from_local_datetime(&t).earliest())
            .map(|t| t.timestamp())
            .unwrap_or(now_ts + days * 86_400)
    };
    match preset {
        SendLaterPreset::InOneHour => now_ts + 3600,
        SendLaterPreset::TomorrowMorning => at_hour(1, 8),
        SendLaterPreset::NextMonday => {
            let to_monday = (7 - now.weekday().num_days_from_monday() as i64) % 7;
            at_hour(if to_monday == 0 { 7 } else { to_monday }, 8)
        }
    }
}

/// Convert a `megamail_core::cache::SubscriptionSender` list into sorted
/// `SubscriptionItem` entries (unsubscribable first, then loudest).
pub fn subscriptions_from_cache(
    rows: Vec<megamail_core::cache::SubscriptionSender>,
    triage: &TriageState,
) -> Vec<SubscriptionItem> {
    let mut items: Vec<SubscriptionItem> = rows
        .into_iter()
        .filter(|row| {
            !triage
                .kept_subscriptions
                .contains(&normalize_email(&row.address))
        })
        .map(|row| {
            let route: Option<Unsubscribe> = row
                .unsubscribe
                .as_deref()
                .and_then(|json| serde_json::from_str(json).ok());
            let one_click_url = route
                .as_ref()
                .and_then(|r| {
                    r.one_click
                        .as_deref()
                        .filter(|u| r.in_headers && u.starts_with("https://") && safe_web_url(u))
                })
                .map(str::to_owned);
            let mailto = route.as_ref().and_then(|r| r.mailto.clone());
            let web_url = route
                .as_ref()
                .and_then(|r| r.web.as_deref().filter(|u| safe_web_url(u)))
                .map(str::to_owned);
            let unsubscribed = triage.is_unsubscribed(&row.address);
            SubscriptionItem {
                domain: domain_of(&row.address),
                sender_name: if row.name.trim().is_empty() {
                    row.address.clone()
                } else {
                    row.name
                },
                sender_email: row.address,
                count: row.count as usize,
                one_click_url,
                mailto,
                web_url,
                selected: false,
                unsubscribed,
            }
        })
        .collect();
    items.sort_by(|a, b| {
        let a_has = a.one_click_url.is_some() || a.mailto.is_some() || a.web_url.is_some();
        let b_has = b.one_click_url.is_some() || b.mailto.is_some() || b.web_url.is_some();
        b_has.cmp(&a_has).then(b.count.cmp(&a.count))
    });
    items
}

pub fn safe_web_url(url: &str) -> bool {
    megamail_core::mail_text::safe_browser_url(url)
}

pub fn safe_mailto_url(url: &str) -> bool {
    url.len() <= 4096
        && !url.chars().any(char::is_control)
        && megamail_core::unsubscribe::parse_mailto(url).is_some()
}

/// Execute unsubscribe for a single item in live mode:
/// RFC 8058 one-click HTTPS POST -> real mailto callback -> safe web fallback.
pub fn unsubscribe_one_live(
    one_click_url: Option<&str>,
    mailto: Option<&str>,
    web_url: Option<&str>,
    web_opened: &mut usize,
    mut send_mailto: impl FnMut(&str) -> Result<&'static str, String>,
) -> Result<&'static str, String> {
    if let Some(url) = one_click_url.filter(|u| u.starts_with("https://") && safe_web_url(u)) {
        megamail_core::unsubscribe::one_click_post(url)?;
        return Ok("one-click");
    }
    if let Some(uri) = mailto
        && megamail_core::unsubscribe::parse_mailto(uri).is_some()
    {
        return send_mailto(uri);
    }
    if let Some(url) = web_url.filter(|u| safe_web_url(u)) {
        if *web_opened >= MAX_WEB_OPEN_BATCH {
            return Err(format!(
                "Stopped after {MAX_WEB_OPEN_BATCH} browser tabs; unsubscribe the remaining web senders next."
            ));
        }
        open_external_url(url)?;
        *web_opened += 1;
        return Ok("web");
    }
    Err("No supported unsubscribe method found for this sender.".into())
}

pub fn open_external_url(url: &str) -> Result<(), String> {
    if !safe_web_url(url) && !safe_mailto_url(url) {
        return Err("Refused unsafe unsubscribe URL.".into());
    }
    std::process::Command::new("xdg-open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not open browser: {e}"))
}

/// Convert HTML mail to readable plain text (used by Text/Clean modes and MCP).
pub fn readable_text(html: &str) -> String {
    if !html.contains('<') {
        return html.trim().to_owned();
    }
    html2text::config::plain_no_decorate()
        .use_doc_css()
        .no_table_borders()
        .no_link_wrapping()
        .allow_width_overflow()
        .link_footnotes(true)
        .string_from_read(html.as_bytes(), 400)
        .map(|text| {
            let mut out = String::with_capacity(text.len());
            let mut blank = 0;
            for line in text.lines().map(str::trim_end) {
                blank = if line.is_empty() { blank + 1 } else { 0 };
                if blank <= 1 {
                    out.push_str(line);
                    out.push('\n');
                }
            }
            out.trim().to_owned()
        })
        .unwrap_or_else(|_| html.trim().to_owned())
}

/// App-password provider metadata: `(provider_name, help_url, blocked_reason)`.
pub fn app_password_guide(
    imap_host: &str,
    email: &str,
) -> Option<(&'static str, &'static str, Option<&'static str>)> {
    let host_matches = |suffixes: &[&str]| {
        let host = imap_host.trim().trim_end_matches('.').to_ascii_lowercase();
        suffixes
            .iter()
            .any(|s| host == *s || host.ends_with(&format!(".{s}")))
    };
    let domain = domain_of(email);
    let either = |hosts: &[&str], domains: &[&str]| {
        host_matches(hosts) || domains.contains(&domain.as_str())
    };

    if either(
        &["gmail.com", "googlemail.com"],
        &["gmail.com", "googlemail.com"],
    ) {
        return Some(("Google", "https://myaccount.google.com/apppasswords", None));
    }
    if either(
        &["mail.yahoo.com", "yahoo.com"],
        &["yahoo.com", "ymail.com", "rocketmail.com"],
    ) {
        return Some((
            "Yahoo",
            "https://login.yahoo.com/account/security/app-passwords",
            None,
        ));
    }
    if either(&["aol.com"], &["aol.com"]) {
        return Some((
            "AOL",
            "https://login.aol.com/account/security/app-passwords",
            None,
        ));
    }
    if either(&["mail.me.com"], &["icloud.com", "me.com", "mac.com"]) {
        return Some(("iCloud", "https://account.apple.com/account/manage", None));
    }
    if either(&["fastmail.com"], &["fastmail.com", "fastmail.fm"]) {
        return Some((
            "Fastmail",
            "https://app.fastmail.com/settings/security/tokens",
            None,
        ));
    }
    if either(
        &["zoho.com", "zoho.eu", "zoho.in"],
        &["zoho.com", "zohomail.com"],
    ) {
        return Some((
            "Zoho",
            "https://accounts.zoho.com/home#security/app_password",
            None,
        ));
    }
    if either(
        &[
            "outlook.office365.com",
            "imap-mail.outlook.com",
            "outlook.com",
        ],
        &["outlook.com", "hotmail.com", "live.com", "msn.com"],
    ) {
        return Some((
            "Microsoft",
            "https://account.live.com/proofs/AppPassword",
            Some(
                "Microsoft no longer accepts app passwords for Outlook.com/Hotmail IMAP; OAuth2 browser sign-in is required.",
            ),
        ));
    }
    None
}

/// Strip grouping spaces pasted from providers that display passwords in groups.
pub fn clean_app_password(imap_host: &str, email: &str, password: &str) -> String {
    match app_password_guide(imap_host, email).map(|g| g.0) {
        Some("Google" | "Yahoo" | "AOL" | "Fastmail" | "Zoho") => {
            password.chars().filter(|c| !c.is_whitespace()).collect()
        }
        _ => password.trim_matches(['\n', '\r']).to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_screener_decisions() {
        let mut triage = TriageState::default();
        assert_eq!(
            triage.classify_split("noreply@github.com", "GitHub", false, false),
            Some(SplitKind::Updates)
        );
        assert_eq!(
            triage.classify_split("notifications+abc@svc.test", "", false, false),
            Some(SplitKind::Updates)
        );
        assert_eq!(
            triage.classify_split("news@brand.test", "Brand", false, false),
            Some(SplitKind::Newsletters)
        );
        assert_eq!(
            triage.classify_split("hello@startup.test", "Startup Weekly", false, false),
            Some(SplitKind::Newsletters)
        );
        assert_eq!(
            triage.classify_split("someone@example.com", "Someone", false, true),
            Some(SplitKind::Newsletters)
        );
        assert_eq!(
            triage.classify_split("dana@company.test", "Dana", false, false),
            Some(SplitKind::Screener)
        );
        assert_eq!(
            triage.classify_split("teamwork-lead@company.test", "Lead", false, false),
            Some(SplitKind::Screener)
        );
        assert_eq!(
            triage.classify_split("dana@company.test", "Dana", true, false),
            Some(SplitKind::People)
        );

        triage.decide_screener("Dana@Company.test", true);
        assert_eq!(
            triage.classify_split("dana@company.test", "Dana", false, false),
            Some(SplitKind::People)
        );
        triage.decide_screener("dana@company.test", false);
        assert_eq!(
            triage.classify_split("dana@company.test", "Dana", true, false),
            None
        );
    }

    #[test]
    fn image_trust_policy_blocks_dmarc_fail_and_junk() {
        let mut triage = TriageState::default();
        assert!(triage.images_allowed("alice@good.test", DmarcStatus::Pass, false, true));
        assert!(triage.images_allowed("alice@good.test", DmarcStatus::Neutral, false, true));
        assert!(!triage.images_allowed("spoof@bad.test", DmarcStatus::Fail, false, true));
        assert!(!triage.images_allowed("odd@warn.test", DmarcStatus::Suspicious, false, true));
        assert!(!triage.images_allowed("spam@junk.test", DmarcStatus::Pass, true, true));

        triage.trust_images_for("spoof@bad.test");
        assert!(triage.images_allowed("spoof@bad.test", DmarcStatus::Fail, false, true));
        triage.trust_images_for("spam@junk.test");
        assert!(!triage.images_allowed("spam@junk.test", DmarcStatus::Pass, true, true));
    }

    #[test]
    fn snooze_and_reminder_cancel_on_inbound_reply() {
        let mut triage = TriageState::default();
        let now = 1_700_000_000;
        triage.set_snooze("t1", now + 3600);
        triage.set_reminder("t1", now + 7200);
        assert!(triage.is_snoozed("t1", now));
        assert!(triage.snoozed_label("t1", now).is_some());
        assert!(triage.on_inbound_reply("t1"));
        assert!(!triage.is_snoozed("t1", now));
        assert!(triage.due_reminders(now + 10_000).is_empty());

        triage.set_snooze("t2", now - 10);
        let woke = triage.expire_due_snoozes(now);
        assert_eq!(woke, vec!["t2".to_owned()]);
        assert!(!triage.is_snoozed("t2", now));
    }

    #[test]
    fn app_password_cleaning() {
        assert_eq!(
            clean_app_password("imap.gmail.com", "a@gmail.com", " abcd efgh ijkl mnop\n"),
            "abcdefghijklmnop"
        );
        assert_eq!(
            clean_app_password("mail.example.org", "a@example.org", "pass word\n"),
            "pass word"
        );
        assert!(
            app_password_guide("outlook.office365.com", "a@hotmail.com")
                .unwrap()
                .2
                .is_some()
        );
    }

    #[test]
    fn triage_persists_cleanly() {
        let dir = std::env::temp_dir().join(format!("megamail-triage-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(FILE);
        let mut t = TriageState::default();
        t.decide_screener("friend@example.com", true);
        t.trust_images_for("shop@example.com");
        t.set_snooze("thread-9", 1_900_000_000);
        t.save_to(&path).expect("save triage");
        let loaded = TriageState::load_from(&path);
        assert!(loaded.allowed.contains("friend@example.com"));
        assert!(loaded.trusted_images.contains("shop@example.com"));
        assert_eq!(loaded.snoozed.get("thread-9"), Some(&1_900_000_000));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
