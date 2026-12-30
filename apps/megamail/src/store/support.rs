//! Optional support workspace: a private JSON file written by an external collector.
//!
//! MegaMail only reads `workspace.json`. The one thing it writes is the empty
//! `inbox.changed` marker, and only while that file exists, so a collector can react to new
//! Inbox mail. The marker never carries message content.

use std::cmp::Reverse;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use chrono::{DateTime, Local};
use serde::Deserialize;

const VERSION: u32 = 1;
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const WORKSPACE_FILE: &str = "workspace.json";
const SIGNAL_FILE: &str = "inbox.changed";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CaseStatus {
    New,
    NeedsReply,
    Investigating,
    Waiting,
    FixedUnshipped,
    ReadyToFollowUp,
    Regression,
    Resolved,
}

impl CaseStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::New => "New",
            Self::NeedsReply => "Needs reply",
            Self::Investigating => "Investigating",
            Self::Waiting => "Waiting",
            Self::FixedUnshipped => "Fixed, not shipped",
            Self::ReadyToFollowUp => "Ready to follow up",
            Self::Regression => "Regression",
            Self::Resolved => "Resolved",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseFilter {
    Open,
    NeedsYou,
    InProgress,
    Waiting,
    Resolved,
}

impl CaseFilter {
    pub const ALL: [Self; 5] = [
        Self::Open,
        Self::NeedsYou,
        Self::InProgress,
        Self::Waiting,
        Self::Resolved,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::NeedsYou => "Needs you",
            Self::InProgress => "In progress",
            Self::Waiting => "Waiting",
            Self::Resolved => "Resolved",
        }
    }

    pub fn matches(self, status: CaseStatus) -> bool {
        use CaseStatus as S;
        match self {
            Self::Open => status != S::Resolved,
            Self::NeedsYou => matches!(
                status,
                S::New | S::NeedsReply | S::ReadyToFollowUp | S::Regression
            ),
            Self::InProgress => matches!(status, S::Investigating | S::FixedUnshipped),
            Self::Waiting => status == S::Waiting,
            Self::Resolved => status == S::Resolved,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct TimelineEntry {
    pub at: String,
    pub text: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct SupportCase {
    pub id: String,
    pub title: String,
    pub product: String,
    pub status: CaseStatus,
    pub updated_at: String,
    pub summary: String,
    pub draft: String,
    pub sources: Vec<String>,
    pub timeline: Vec<TimelineEntry>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct SupportWorkspace {
    version: u32,
    pub updated_at: String,
    pub cases: Vec<SupportCase>,
}

impl SupportWorkspace {
    pub fn count(&self, filter: CaseFilter, product: Option<&str>) -> usize {
        self.filtered(filter, product).count()
    }

    pub fn filtered<'a>(
        &'a self,
        filter: CaseFilter,
        product: Option<&'a str>,
    ) -> impl Iterator<Item = &'a SupportCase> {
        self.cases
            .iter()
            .filter(move |c| filter.matches(c.status) && product.is_none_or(|p| c.product == p))
    }

    pub fn products(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .cases
            .iter()
            .filter(|c| !c.product.is_empty())
            .map(|c| c.product.clone())
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// `mail/<account id>/<Inbox UID>`; every other source is shown as a plain label.
pub fn mail_source(source: &str) -> Option<(u32, u32)> {
    let (account, uid) = source.strip_prefix("mail/")?.split_once('/')?;
    Some((account.parse().ok()?, uid.parse().ok()?))
}

fn timestamp(value: &str) -> i64 {
    DateTime::parse_from_rfc3339(value).map_or(i64::MIN, |t| t.timestamp_millis())
}

/// Local, readable time. Text that is not a timestamp is shown as written.
pub fn format_time(value: &str) -> String {
    DateTime::parse_from_rfc3339(value).map_or_else(
        |_| value.to_owned(),
        |t| {
            t.with_timezone(&Local)
                .format("%-d %b %Y, %H:%M")
                .to_string()
        },
    )
}

pub fn default_dir() -> Option<PathBuf> {
    Some(dirs::state_dir()?.join("matari-support"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    inode: u64,
}

impl From<std::fs::Metadata> for FileStamp {
    fn from(meta: std::fs::Metadata) -> Self {
        Self {
            modified: meta.modified().ok(),
            len: meta.len(),
            #[cfg(unix)]
            inode: std::os::unix::fs::MetadataExt::ino(&meta),
        }
    }
}

#[derive(Debug)]
pub enum Refresh {
    Missing,
    Unchanged,
    Loaded(FileStamp, Result<Arc<SupportWorkspace>, String>),
}

/// Blocking: call from a background thread. Parses only when the file has changed.
pub fn refresh(dir: &Path, previous: Option<FileStamp>) -> Refresh {
    let path = dir.join(WORKSPACE_FILE);
    let meta = match std::fs::metadata(&path) {
        Ok(meta) if meta.is_file() => meta,
        _ => return Refresh::Missing,
    };
    let stamp = FileStamp::from(meta);
    if previous == Some(stamp) {
        return Refresh::Unchanged;
    }
    Refresh::Loaded(stamp, read(&path).map(Arc::new))
}

fn read(path: &Path) -> Result<SupportWorkspace, String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("Could not read the support workspace: {e}"))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("The support workspace is larger than 8 MB".into());
    }
    let mut workspace: SupportWorkspace = serde_json::from_slice(&bytes).map_err(|e| {
        // Serde can quote a bad value, so report only where it is.
        format!(
            "The support workspace is not valid (line {}, column {})",
            e.line(),
            e.column()
        )
    })?;
    if workspace.version != VERSION {
        return Err(format!(
            "Support workspace version {} is not supported",
            workspace.version
        ));
    }
    workspace
        .cases
        .sort_by_cached_key(|c| Reverse(timestamp(&c.updated_at)));
    for case in &mut workspace.cases {
        case.timeline
            .sort_by_cached_key(|t| Reverse(timestamp(&t.at)));
    }
    Ok(workspace)
}

/// Touch the empty marker, only while the support workspace exists. Blocking.
pub fn signal_inbox_changed(dir: &Path) -> io::Result<bool> {
    if !dir.join(WORKSPACE_FILE).is_file() {
        return Ok(false);
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(dir.join(SIGNAL_FILE))?
        .set_modified(SystemTime::now())?;
    Ok(true)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(megamail_core::rng::nonce(24).unwrap());
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    fn case(id: &str, status: &str, updated: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id, "title": "Example", "product": "Demo", "status": status,
            "updated_at": updated, "summary": "", "draft": "",
            "sources": ["mail/1/2", "ticket/4"],
            "timeline": [
                { "at": "2026-01-01T00:00:00Z", "text": "first" },
                { "at": "2026-01-02T00:00:00+02:00", "text": "second" }
            ]
        })
    }

    pub(crate) fn write(dir: &Path, cases: &[serde_json::Value]) {
        let doc = serde_json::json!({
            "version": 1, "updated_at": "2026-01-03T00:00:00Z", "cases": cases
        });
        std::fs::write(dir.join(WORKSPACE_FILE), doc.to_string()).unwrap();
    }

    #[test]
    fn reads_every_status_newest_first_and_skips_unchanged_files() {
        let dir = temp_dir();
        assert!(matches!(refresh(&dir, None), Refresh::Missing));
        let statuses = [
            "new",
            "needs_reply",
            "investigating",
            "waiting",
            "fixed_unshipped",
            "ready_to_follow_up",
            "regression",
            "resolved",
        ];
        let cases: Vec<_> = statuses
            .iter()
            .enumerate()
            .map(|(i, s)| case(s, s, &format!("2026-01-0{}T00:00:00Z", i + 1)))
            .collect();
        write(&dir, &cases);
        let Refresh::Loaded(stamp, Ok(ws)) = refresh(&dir, None) else {
            panic!("expected a workspace")
        };
        let ids: Vec<_> = ws.cases.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, statuses.iter().rev().copied().collect::<Vec<_>>());
        assert_eq!(ws.cases[0].timeline[0].text, "second");
        assert!(matches!(refresh(&dir, Some(stamp)), Refresh::Unchanged));
        // Each open case sits in exactly one of the three narrower filters.
        let count = |f| ws.count(f, None);
        assert_eq!(
            count(CaseFilter::Open),
            count(CaseFilter::NeedsYou)
                + count(CaseFilter::InProgress)
                + count(CaseFilter::Waiting)
        );
        assert_eq!(
            count(CaseFilter::Open) + count(CaseFilter::Resolved),
            cases.len()
        );
        assert_eq!(ws.count(CaseFilter::Open, Some("Other")), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_bad_files_without_quoting_them() {
        let dir = temp_dir();
        for body in [
            r#"{"version":1,"updated_at":"x","cases":[{"id":"private-value"}]}"#.to_owned(),
            r#"{"version":2,"updated_at":"x","cases":[]}"#.to_owned(),
            serde_json::json!({ "version": 1, "updated_at": "x",
                "cases": [case("a", "private-value", "x")] })
            .to_string(),
        ] {
            std::fs::write(dir.join(WORKSPACE_FILE), body).unwrap();
            let Refresh::Loaded(_, Err(error)) = refresh(&dir, None) else {
                panic!("expected an error")
            };
            assert!(!error.contains("private-value"), "{error}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_mail_sources_are_links() {
        assert_eq!(mail_source("mail/9/124"), Some((9, 124)));
        for other in ["mail/9", "mail/9/x", "mail/9/1/2", "ticket/4", "triage/159"] {
            assert_eq!(mail_source(other), None, "{other}");
        }
    }

    #[test]
    fn marker_needs_a_workspace_and_stays_empty() {
        let dir = temp_dir();
        assert!(!signal_inbox_changed(&dir).unwrap());
        assert!(!dir.join(SIGNAL_FILE).exists());
        write(&dir, &[]);
        assert!(signal_inbox_changed(&dir).unwrap());
        assert_eq!(std::fs::metadata(dir.join(SIGNAL_FILE)).unwrap().len(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
