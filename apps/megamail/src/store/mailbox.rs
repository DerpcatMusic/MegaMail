//! Lean `MailStore` wrapping `megamail-core` workers, cache, config, and demo mode.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use megamail_core::config::{self, AccountConfig, ServerSecurity};
use megamail_core::discovery::{self, AuthMethod, TlsMode, UsernameTemplate};
use megamail_core::models::{
    Folder as CoreFolder, FolderKind as CoreFolderKind, Message as CoreMessage, SenderCheck,
    SenderTrust,
};
use megamail_core::worker::{self, MailRequest, OutgoingMessage, SendOutcome, WorkerEvent};

use crate::store::demo;
use crate::store::preferences;
use crate::store::triage::{
    TriageState, app_password_guide, clean_app_password, domain_of, normalize_email,
    open_external_url, readable_text, send_later_ts, snooze_until_ts, subscriptions_from_cache,
    unix_now, unsubscribe_one_live,
};
use crate::store::types::{
    AccountSummary, AttachmentMeta, ComposeDraft, DmarcStatus, FolderKind, FolderSummary,
    LayoutMode, MessageItem, ReaderMode, SnoozePreset, SplitKind, SubscriptionItem, ThreadDetail,
    ThreadRow, UndoBanner, UserPrefs,
};

const UNDO_SEND_SECS: u8 = 10;
const UNDO_ACTION_SECS: u8 = 6;
const SUBSCRIPTION_WINDOW_DAYS: i64 = 90;

#[derive(Clone, Debug)]
struct StoredThread {
    row: ThreadRow,
    detail: ThreadDetail,
    folder_kind: FolderKind,
    sort_ts: i64,
    has_list_hint: bool,
    account_num: u32,
    folder_path: String,
    is_junk: bool,
}

enum PendingUndo {
    Send {
        draft: ComposeDraft,
        thread_id: String,
        message_uid: u32,
        previous_snippet: String,
        previous_needs_reply: bool,
        previous_count: usize,
        created_thread: bool,
        reminder_tid: Option<String>,
        previous_reminder: Option<i64>,
    },
    Move {
        thread_id: String,
        previous_folder: FolderKind,
        previous_folder_id: String,
        previous_folder_path: String,
        dest_path: String,
        account_num: u32,
        message_ids: Vec<String>,
    },
    Star {
        thread_id: String,
        account_num: u32,
        folder_path: String,
        uids: Vec<u32>,
        previous: bool,
    },
    Read {
        thread_id: String,
        account_num: u32,
        folder_path: String,
        uids: Vec<u32>,
        previous: bool,
    },
    Snooze {
        thread_id: String,
        previous_until: Option<i64>,
    },
    Screener {
        email: String,
        previous_allowed: bool,
        previous_blocked: bool,
        previous_known: bool,
    },
}

struct WorkerHandle {
    account_id: u32,
    account_key: String,
    tx: tokio::sync::mpsc::UnboundedSender<MailRequest>,
    rx: Receiver<WorkerEvent>,
    folders: Vec<CoreFolder>,
    messages: HashMap<(u32, u32), CoreMessage>, // (folder_id, uid)
    bodies: HashMap<(String, u32), String>,     // (folder_path, uid)
    checks: HashMap<(String, u32), SenderCheck>,
    attachments: HashMap<(String, u32), Vec<AttachmentMeta>>,
    syncing: bool,
    connected: bool,
}

impl WorkerHandle {
    fn folder_by_core_kind(&self, kind: CoreFolderKind) -> Option<&CoreFolder> {
        self.folders.iter().find(|f| f.kind == kind)
    }

    fn folder_by_store_kind(&self, kind: &FolderKind) -> Option<&CoreFolder> {
        match kind {
            FolderKind::Inbox => self.folder_by_core_kind(CoreFolderKind::Inbox),
            FolderKind::Starred => self.folder_by_core_kind(CoreFolderKind::Starred),
            FolderKind::Sent => self.folder_by_core_kind(CoreFolderKind::Sent),
            FolderKind::Drafts => self.folder_by_core_kind(CoreFolderKind::Drafts),
            FolderKind::Archive => self.folder_by_core_kind(CoreFolderKind::Archive),
            FolderKind::Spam => self.folder_by_core_kind(CoreFolderKind::Junk),
            FolderKind::Trash => self.folder_by_core_kind(CoreFolderKind::Trash),
            FolderKind::Snoozed => None,
            FolderKind::Custom(name) => self
                .folders
                .iter()
                .find(|f| f.path == *name || f.name.eq_ignore_ascii_case(name)),
        }
    }

    fn send(&self, req: MailRequest) {
        let _ = self.tx.send(req);
    }
}

pub struct MailStore {
    demo: bool,
    prefs: UserPrefs,
    triage: TriageState,
    accounts: Vec<AccountSummary>,
    workers: HashMap<u32, WorkerHandle>,
    folders: Vec<FolderSummary>,
    all_threads: Vec<StoredThread>,
    visible_threads: Vec<ThreadRow>,
    active_account_id: Option<String>,
    active_folder: FolderKind,
    active_split: SplitKind,
    search_query: String,
    selected_thread_id: Option<String>,
    active_detail: Option<ThreadDetail>,
    subscriptions: Vec<SubscriptionItem>,
    known_senders: HashSet<String>,
    undo_banner: Option<UndoBanner>,
    undo_deadline: Option<Instant>,
    pending_undo: Option<(u64, PendingUndo)>,
    next_undo_id: u64,
    next_draft_id: u64,
    next_send_req_id: u64,
    next_local_uid: u32,
    status_line: String,
}

impl MailStore {
    pub fn new(demo: bool) -> Self {
        let prefs = if cfg!(test) {
            UserPrefs::default()
        } else {
            preferences::load()
        };
        let triage = if cfg!(test) || demo {
            TriageState::default()
        } else {
            TriageState::load()
        };

        let mut store = Self {
            demo,
            prefs,
            triage,
            accounts: Vec::new(),
            workers: HashMap::new(),
            folders: Vec::new(),
            all_threads: Vec::new(),
            visible_threads: Vec::new(),
            active_account_id: None,
            active_folder: FolderKind::Inbox,
            active_split: SplitKind::All,
            search_query: String::new(),
            selected_thread_id: None,
            active_detail: None,
            subscriptions: Vec::new(),
            known_senders: HashSet::new(),
            undo_banner: None,
            undo_deadline: None,
            pending_undo: None,
            next_undo_id: 1,
            next_draft_id: 1,
            next_send_req_id: 1,
            next_local_uid: 900_000,
            status_line: if demo {
                "Demo mode — offline sample mailbox".into()
            } else {
                "Ready".into()
            },
        };

        if demo {
            store.load_demo();
        } else {
            store.load_live();
        }

        store.recompute_views();
        if let Some(first_id) = store.visible_threads.first().map(|t| t.id.clone()) {
            store.select_thread(Some(first_id));
        }
        store
    }

    fn load_demo(&mut self) {
        self.accounts = demo::demo_accounts();
        for email in demo::demo_known_senders() {
            self.known_senders.insert(normalize_email(&email));
        }
        self.all_threads = demo::demo_threads()
            .into_iter()
            .map(|dt| StoredThread {
                account_num: if dt.row.account_id == "studio" { 2 } else { 1 },
                folder_path: dt.row.folder_id.clone(),
                is_junk: dt.folder_kind == FolderKind::Spam,
                row: dt.row,
                detail: dt.detail,
                folder_kind: dt.folder_kind,
                sort_ts: dt.sort_ts,
                has_list_hint: dt.has_list_hint,
            })
            .collect();
        self.subscriptions = demo::demo_subscriptions();
        self.reclassify_all_threads();
    }

    fn load_live(&mut self) {
        if let Ok(cache) = megamail_core::cache::Cache::open() {
            for (_, email, _) in cache.address_history() {
                let norm = normalize_email(&email);
                if !norm.is_empty() {
                    self.known_senders.insert(norm);
                }
            }
            let since = unix_now() - SUBSCRIPTION_WINDOW_DAYS * 86_400;
            let rows = cache.subscription_senders(since);
            self.subscriptions = subscriptions_from_cache(rows, &self.triage);
        }

        let profiles = match config::load_profiles_existing() {
            Ok(list) => list,
            Err(err) => {
                self.status_line = format!("Could not load accounts: {err}");
                Vec::new()
            }
        };

        let enabled: Vec<(u32, AccountConfig)> = profiles
            .into_iter()
            .filter(|(_, cfg)| cfg.enabled)
            .collect();

        if enabled.is_empty() {
            self.status_line =
                "No accounts configured — add an account or launch with --demo".into();
            return;
        }

        for (id, cfg) in enabled {
            self.spawn_account_worker(id, cfg);
        }
        self.status_line = format!("Syncing {} account(s)…", self.accounts.len());
    }

    fn spawn_account_worker(&mut self, id: u32, cfg: AccountConfig) {
        let key = id.to_string();
        let label = cfg.display_label();
        let email = cfg.email.clone();
        let (event_tx, event_rx) = channel();
        let tx = worker::spawn(id, Some(cfg.clone()), move |event| {
            let _ = event_tx.send(event);
        });
        self.workers.insert(
            id,
            WorkerHandle {
                account_id: id,
                account_key: key.clone(),
                tx,
                rx: event_rx,
                folders: Vec::new(),
                messages: HashMap::new(),
                bodies: HashMap::new(),
                checks: HashMap::new(),
                attachments: HashMap::new(),
                syncing: true,
                connected: false,
            },
        );
        self.accounts.retain(|a| a.id != key);
        self.accounts.push(AccountSummary {
            id: key,
            label,
            email,
            unread: 0,
            connected: false,
            syncing: true,
        });
    }

    pub fn is_demo(&self) -> bool {
        self.demo
    }

    pub fn poll_events(&mut self) -> bool {
        if self.demo {
            let woke = self.triage.expire_due_snoozes(unix_now());
            if !woke.is_empty() {
                self.recompute_views();
                return true;
            }
            return false;
        }

        let mut changed = false;
        let ids: Vec<u32> = self.workers.keys().copied().collect();
        let mut to_load_messages: Vec<(u32, u32, String)> = Vec::new();
        let mut rebuild_needed = false;
        let mut triage_dirty = false;

        for id in ids {
            let mut drained = Vec::new();
            if let Some(w) = self.workers.get(&id) {
                while let Ok(ev) = w.rx.try_recv() {
                    drained.push(ev);
                }
            }
            if drained.is_empty() {
                continue;
            }
            changed = true;
            for ev in drained {
                if let Some(w) = self.workers.get_mut(&id) {
                    match ev {
                        WorkerEvent::Folders(folders) => {
                            w.connected = true;
                            w.folders = folders;
                            if let Some(inbox) = w.folder_by_core_kind(CoreFolderKind::Inbox) {
                                to_load_messages.push((id, inbox.id, inbox.path.clone()));
                            }
                            rebuild_needed = true;
                        }
                        WorkerEvent::Messages {
                            folder_id,
                            messages,
                        } => {
                            w.connected = true;
                            w.syncing = false;
                            let prev_max_ts = w
                                .messages
                                .iter()
                                .filter(|((fid, _), _)| *fid == folder_id)
                                .map(|(_, m)| m.timestamp)
                                .max()
                                .unwrap_or(0);
                            let is_inbound_folder = w
                                .folders
                                .iter()
                                .find(|f| f.id == folder_id)
                                .is_none_or(|f| {
                                    !matches!(f.kind, CoreFolderKind::Sent | CoreFolderKind::Drafts)
                                });
                            w.messages.retain(|(fid, _), _| *fid != folder_id);
                            for m in messages {
                                if is_inbound_folder && m.timestamp > prev_max_ts {
                                    let tid = thread_key_for_message(id, &m);
                                    if self.triage.on_inbound_reply(&tid) {
                                        triage_dirty = true;
                                    }
                                    if !m.message_id.is_empty()
                                        && self.triage.on_inbound_reply(&m.message_id)
                                    {
                                        triage_dirty = true;
                                    }
                                }
                                w.messages.insert((folder_id, m.uid), m);
                            }
                            rebuild_needed = true;
                        }
                        WorkerEvent::MessagesAppend {
                            folder_id,
                            messages,
                        } => {
                            let is_inbound_folder = w
                                .folders
                                .iter()
                                .find(|f| f.id == folder_id)
                                .is_none_or(|f| {
                                    !matches!(f.kind, CoreFolderKind::Sent | CoreFolderKind::Drafts)
                                });
                            for m in messages {
                                if is_inbound_folder {
                                    let tid = thread_key_for_message(id, &m);
                                    if self.triage.on_inbound_reply(&tid) {
                                        triage_dirty = true;
                                    }
                                    if !m.message_id.is_empty()
                                        && self.triage.on_inbound_reply(&m.message_id)
                                    {
                                        triage_dirty = true;
                                    }
                                }
                                w.messages.insert((folder_id, m.uid), m);
                            }
                            rebuild_needed = true;
                        }
                        WorkerEvent::FolderSynced { .. } => {
                            w.syncing = false;
                            self.status_line = "Up to date".into();
                        }
                        WorkerEvent::FolderUnread { folder_id, unread } => {
                            if let Some(f) = w.folders.iter_mut().find(|f| f.id == folder_id) {
                                f.unread = unread;
                            }
                            rebuild_needed = true;
                        }
                        WorkerEvent::FolderUnreadByPath { path, unread } => {
                            if let Some(f) = w.folders.iter_mut().find(|f| f.path == path) {
                                f.unread = unread;
                            }
                            rebuild_needed = true;
                        }
                        WorkerEvent::Body {
                            message_id,
                            path,
                            body,
                        } => {
                            let uid = w
                                .messages
                                .values()
                                .find(|m| m.id == message_id)
                                .map(|m| m.uid);
                            if let Some(uid) = uid {
                                w.bodies.insert((path, uid), body);
                                rebuild_needed = true;
                            }
                        }
                        WorkerEvent::BodyAtEpoch {
                            path,
                            uid,
                            body,
                            check,
                            ..
                        } => {
                            w.bodies.insert((path.clone(), uid), body);
                            if let Some(check) = check {
                                w.checks.insert((path, uid), check);
                            }
                            rebuild_needed = true;
                        }
                        WorkerEvent::SenderChecked {
                            path,
                            message_id,
                            check,
                        } => {
                            let uid = w
                                .messages
                                .values()
                                .find(|m| m.id == message_id)
                                .map(|m| m.uid);
                            if let Some(uid) = uid {
                                w.checks.insert((path, uid), check);
                                rebuild_needed = true;
                            }
                        }
                        WorkerEvent::Attachments {
                            path,
                            message_id,
                            items,
                        } => {
                            let uid = w
                                .messages
                                .values()
                                .find(|m| m.id == message_id)
                                .map(|m| m.uid);
                            if let Some(uid) = uid {
                                let mapped = items
                                    .into_iter()
                                    .map(|a| AttachmentMeta {
                                        name: a.name,
                                        mime: "application/octet-stream".into(),
                                        size_bytes: a.data.len(),
                                    })
                                    .collect();
                                w.attachments.insert((path, uid), mapped);
                                rebuild_needed = true;
                            }
                        }
                        WorkerEvent::Gone { path, uid, .. } => {
                            let target_fid =
                                w.folders.iter().find(|f| f.path == path).map(|f| f.id);
                            w.messages.retain(|(fid, muid), _| {
                                !(Some(*fid) == target_fid && *muid == uid)
                            });
                            rebuild_needed = true;
                        }
                        WorkerEvent::SendFinished { outcome, .. } => {
                            self.status_line = match outcome {
                                SendOutcome::Sent => "Message sent".into(),
                                SendOutcome::Queued => "Message queued in Outbox".into(),
                                SendOutcome::Failed => "Send failed".into(),
                            };
                        }
                        WorkerEvent::SendUnknown { reason, .. } => {
                            self.status_line = format!("Send unconfirmed: {reason}");
                        }
                        WorkerEvent::Status(text) | WorkerEvent::Notice(text) => {
                            self.status_line = text;
                        }
                        WorkerEvent::Error { text, .. } => {
                            w.syncing = false;
                            self.status_line = text;
                        }
                        _ => {}
                    }
                }
            }
        }

        for (id, folder_id, path) in to_load_messages {
            if let Some(w) = self.workers.get(&id) {
                w.send(MailRequest::LoadMessages { folder_id, path });
            }
        }

        let woke = self.triage.expire_due_snoozes(unix_now());
        if !woke.is_empty() {
            triage_dirty = true;
            rebuild_needed = true;
            changed = true;
        }
        if triage_dirty {
            self.save_triage();
        }

        if rebuild_needed {
            self.rebuild_live_threads();
            self.recompute_views();
            self.refresh_active_detail();
        }
        changed
    }

    fn rebuild_live_threads(&mut self) {
        let mut threads = Vec::new();
        for w in self.workers.values() {
            if let Some(acc) = self.accounts.iter_mut().find(|a| a.id == w.account_key) {
                acc.connected = w.connected;
                acc.syncing = w.syncing;
                acc.unread = w
                    .folders
                    .iter()
                    .filter(|f| f.kind == CoreFolderKind::Inbox)
                    .map(|f| f.unread as usize)
                    .sum();
            }

            let mut groups: HashMap<String, Vec<(FolderKind, String, &CoreMessage)>> =
                HashMap::new();
            for ((fid, _), m) in &w.messages {
                let Some(folder) = w.folders.iter().find(|f| f.id == *fid) else {
                    continue;
                };
                let fkind = map_core_folder_kind(folder.kind, &folder.name);
                let key = thread_key_for_message(w.account_id, m);
                groups
                    .entry(key)
                    .or_default()
                    .push((fkind, folder.path.clone(), m));
            }

            for (key, mut msgs) in groups {
                msgs.sort_by_key(|(_, _, m)| m.timestamp);
                let Some((latest_kind, latest_path, latest)) = msgs.last().cloned() else {
                    continue;
                };
                let is_junk = latest_kind == FolderKind::Spam;
                let latest_check = w.checks.get(&(latest_path.clone(), latest.uid));
                let latest_dmarc = map_trust(latest_check.map(|c| c.trust));
                let has_list_hint = latest_check.is_some_and(|c| c.unsubscribe.is_some());
                let known = self
                    .known_senders
                    .contains(&normalize_email(&latest.from_addr));
                let split = self
                    .triage
                    .classify_split(&latest.from_addr, &latest.from_name, known, has_list_hint)
                    .unwrap_or(SplitKind::All);
                let unread = msgs.iter().any(|(_, _, m)| m.unread);
                let starred = msgs.iter().any(|(_, _, m)| m.starred);
                let has_attachments = msgs.iter().any(|(_, _, m)| m.has_attachment);
                let last_idx = msgs.len().saturating_sub(1);

                let items: Vec<MessageItem> = msgs
                    .iter()
                    .enumerate()
                    .map(|(i, (fk, path, m))| {
                        let raw_body = w
                            .bodies
                            .get(&(path.clone(), m.uid))
                            .map(String::as_str)
                            .unwrap_or(m.body.as_str());
                        let check = w.checks.get(&(path.clone(), m.uid));
                        let unsub = check.and_then(|c| c.unsubscribe.as_ref());
                        let (html, text) = if raw_body.contains('<') {
                            (Some(raw_body.to_owned()), readable_text(raw_body))
                        } else if !raw_body.trim().is_empty() {
                            (None, raw_body.to_owned())
                        } else {
                            (None, m.preview.clone())
                        };
                        let atts = w
                            .attachments
                            .get(&(path.clone(), m.uid))
                            .cloned()
                            .unwrap_or_default();
                        MessageItem {
                            uid: m.uid,
                            message_id: m.message_id.clone(),
                            sender_name: if m.from_name.is_empty() {
                                m.from_addr.clone()
                            } else {
                                m.from_name.clone()
                            },
                            sender_email: m.from_addr.clone(),
                            to: split_addrs(&m.to),
                            cc: split_addrs(&m.cc),
                            subject: m.subject.clone(),
                            date: m.date.clone(),
                            html,
                            text,
                            dmarc: map_trust(check.map(|c| c.trust)),
                            is_junk: *fk == FolderKind::Spam,
                            attachments: atts,
                            unsubscribe_url: unsub
                                .and_then(|u| u.one_click.clone().or_else(|| u.web.clone())),
                            unsubscribe_mailto: unsub.and_then(|u| u.mailto.clone()),
                            one_click_unsubscribe: unsub.is_some_and(|u| u.one_click.is_some()),
                            collapsed: i != last_idx,
                        }
                    })
                    .collect();

                let sender_name = if latest.from_name.is_empty() {
                    latest.from_addr.clone()
                } else {
                    latest.from_name.clone()
                };
                let images_allowed = self.triage.images_allowed(
                    &latest.from_addr,
                    latest_dmarc,
                    is_junk,
                    self.prefs.auto_load_images,
                );
                let row = ThreadRow {
                    id: key.clone(),
                    account_id: w.account_key.clone(),
                    folder_id: latest_path.clone(),
                    uid: latest.uid,
                    sender_name: sender_name.clone(),
                    sender_email: latest.from_addr.clone(),
                    recipients_label: if latest.to.trim().is_empty() {
                        "Me".into()
                    } else {
                        latest.to.clone()
                    },
                    subject: if latest.subject.trim().is_empty() {
                        "(no subject)".into()
                    } else {
                        latest.subject.clone()
                    },
                    snippet: latest.preview.clone(),
                    timestamp: latest.date.clone(),
                    unread,
                    starred,
                    has_attachments,
                    message_count: items.len(),
                    split,
                    dmarc: latest_dmarc,
                    snoozed_until: self.triage.snoozed_label(&key, unix_now()),
                    needs_reply: unread && split == SplitKind::People,
                };
                let detail = ThreadDetail {
                    thread_id: key,
                    subject: row.subject.clone(),
                    sender_name,
                    sender_email: latest.from_addr.clone(),
                    sender_domain: domain_of(&latest.from_addr),
                    dmarc: latest_dmarc,
                    messages: items,
                    recent_from_sender: Vec::new(),
                    images_allowed,
                };
                threads.push(StoredThread {
                    row,
                    detail,
                    folder_kind: latest_kind,
                    sort_ts: latest.timestamp,
                    has_list_hint,
                    account_num: w.account_id,
                    folder_path: latest_path,
                    is_junk,
                });
            }
        }

        // Preserve any optimistic outgoing send still waiting on Undo Send.
        if let Some((
            _,
            PendingUndo::Send {
                draft,
                thread_id,
                message_uid,
                ..
            },
        )) = &self.pending_undo
            && let Some(t) = threads.iter_mut().find(|t| t.row.id == *thread_id)
            && !t.detail.messages.iter().any(|m| m.uid == *message_uid)
        {
            t.detail
                .messages
                .push(optimistic_message(draft, *message_uid));
            t.row.message_count = t.detail.messages.len();
            t.row.snippet = snippet_of(&draft.body);
            t.row.needs_reply = false;
        }

        threads.sort_by(|a, b| b.sort_ts.cmp(&a.sort_ts));
        let mut by_sender: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for t in &threads {
            let key = normalize_email(&t.row.sender_email);
            if !key.is_empty() {
                by_sender
                    .entry(key)
                    .or_default()
                    .push((t.row.id.clone(), t.row.subject.clone()));
            }
        }
        for t in &mut threads {
            let key = normalize_email(&t.row.sender_email);
            if let Some(entries) = by_sender.get(&key) {
                t.detail.recent_from_sender = entries
                    .iter()
                    .filter(|(id, _)| id != &t.row.id)
                    .take(4)
                    .map(|(_, subj)| subj.clone())
                    .collect();
            }
        }
        self.all_threads = threads;
    }

    fn reclassify_all_threads(&mut self) {
        let now = unix_now();
        let due_reminders: HashSet<String> = self.triage.due_reminders(now).into_iter().collect();
        self.reclassify_all_threads_with_due(now, &due_reminders);
    }

    fn reclassify_all_threads_with_due(&mut self, now: i64, due_reminders: &HashSet<String>) {
        for t in &mut self.all_threads {
            let known = self
                .known_senders
                .contains(&normalize_email(&t.row.sender_email));
            let split = self
                .triage
                .classify_split(
                    &t.row.sender_email,
                    &t.row.sender_name,
                    known,
                    t.has_list_hint,
                )
                .unwrap_or(SplitKind::All);
            t.row.split = split;
            t.row.snoozed_until = self.triage.snoozed_label(&t.row.id, now);
            if due_reminders.contains(&t.row.id) {
                t.row.needs_reply = true;
            }
            t.detail.images_allowed = self.triage.images_allowed(
                &t.row.sender_email,
                t.row.dmarc,
                t.is_junk,
                self.prefs.auto_load_images,
            );
        }
    }

    fn matches_account(&self, t: &StoredThread) -> bool {
        match self.active_account_id.as_deref() {
            Some(id) => t.row.account_id == id,
            None => true,
        }
    }

    fn matches_folder(
        &self,
        t: &StoredThread,
        folder: &FolderKind,
        now: i64,
        due_reminders: &HashSet<String>,
    ) -> bool {
        let snoozed = self.triage.is_snoozed(&t.row.id, now);
        let reminded = due_reminders.contains(&t.row.id);
        match folder {
            FolderKind::Inbox => (t.folder_kind == FolderKind::Inbox || reminded) && !snoozed,
            FolderKind::Starred => t.row.starred,
            FolderKind::Snoozed => snoozed,
            other => t.folder_kind == *other,
        }
    }

    fn matches_query(&self, t: &StoredThread) -> bool {
        let q = self.search_query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return true;
        }
        let (from_only, rest) = match q.strip_prefix("from:") {
            Some(r) => (true, r.trim()),
            None => (false, q.as_str()),
        };
        let words: Vec<&str> = rest.split_whitespace().collect();
        if words.is_empty() {
            return true;
        }
        let hay = if from_only {
            format!("{} {}", t.row.sender_name, t.row.sender_email).to_ascii_lowercase()
        } else {
            format!(
                "{} {} {} {} {}",
                t.row.sender_name,
                t.row.sender_email,
                t.row.recipients_label,
                t.row.subject,
                t.row.snippet
            )
            .to_ascii_lowercase()
        };
        words.iter().all(|w| hay.contains(w))
    }

    fn recompute_views(&mut self) {
        let now = unix_now();
        let woke = self.triage.expire_due_snoozes(now);
        if !woke.is_empty() {
            self.save_triage();
        }
        let due_reminders: HashSet<String> = self.triage.due_reminders(now).into_iter().collect();
        self.reclassify_all_threads_with_due(now, &due_reminders);

        // Update account unread counts in demo mode dynamically.
        if self.demo {
            for acc in &mut self.accounts {
                acc.unread = self
                    .all_threads
                    .iter()
                    .filter(|t| {
                        t.row.account_id == acc.id
                            && t.folder_kind == FolderKind::Inbox
                            && !self.triage.is_snoozed(&t.row.id, now)
                            && t.row.unread
                    })
                    .count();
            }
        }

        // Rebuild folder summaries.
        let standard = [
            FolderKind::Inbox,
            FolderKind::Starred,
            FolderKind::Snoozed,
            FolderKind::Sent,
            FolderKind::Drafts,
            FolderKind::Archive,
            FolderKind::Spam,
            FolderKind::Trash,
        ];
        self.folders = standard
            .into_iter()
            .map(|kind| {
                let id = kind.label().to_ascii_lowercase();
                let name = kind.label();
                let matching: Vec<&StoredThread> = self
                    .all_threads
                    .iter()
                    .filter(|t| {
                        self.matches_account(t)
                            && self.matches_folder(t, &kind, now, &due_reminders)
                    })
                    .collect();
                let unread = matching.iter().filter(|t| t.row.unread).count();
                let total = matching.len();
                FolderSummary {
                    id,
                    kind,
                    name,
                    unread,
                    total,
                }
            })
            .collect();

        // Include custom folders from live workers.
        let mut seen_custom = HashSet::new();
        for w in self.workers.values() {
            if let Some(active) = self.active_account_id.as_deref()
                && w.account_key != active
            {
                continue;
            }
            for f in &w.folders {
                if f.kind == CoreFolderKind::Custom && seen_custom.insert(f.path.clone()) {
                    let kind = FolderKind::Custom(f.path.clone());
                    let total = self
                        .all_threads
                        .iter()
                        .filter(|t| self.matches_account(t) && t.folder_kind == kind)
                        .count();
                    self.folders.push(FolderSummary {
                        id: f.path.clone(),
                        kind,
                        name: f.name.clone(),
                        unread: f.unread as usize,
                        total,
                    });
                }
            }
        }

        // Rebuild materialized visible thread list.
        let mut rows: Vec<(i64, ThreadRow)> = self
            .all_threads
            .iter()
            .filter(|t| {
                self.matches_account(t)
                    && self.matches_folder(t, &self.active_folder, now, &due_reminders)
                    && self.matches_query(t)
                    && (self.active_split == SplitKind::All
                        || (self.active_folder == FolderKind::Inbox
                            && t.row.split == self.active_split
                            && !self
                                .triage
                                .blocked
                                .contains(&normalize_email(&t.row.sender_email))))
            })
            .map(|t| (t.sort_ts, t.row.clone()))
            .collect();
        rows.sort_by(|a, b| b.0.cmp(&a.0));
        self.visible_threads = rows.into_iter().map(|(_, r)| r).collect();
    }

    fn refresh_active_detail(&mut self) {
        let Some(id) = self.selected_thread_id.as_deref() else {
            self.active_detail = None;
            return;
        };
        let mut detail = self
            .all_threads
            .iter()
            .find(|t| t.row.id == id)
            .map(|t| t.detail.clone());
        if let Some(d) = detail.as_mut()
            && let Some(t) = self.all_threads.iter().find(|t| t.row.id == id)
        {
            d.images_allowed = self.triage.images_allowed(
                &d.sender_email,
                d.dmarc,
                t.is_junk,
                self.prefs.auto_load_images,
            );
        }
        self.active_detail = detail;
    }

    fn save_triage(&self) {
        if !self.demo && !cfg!(test) {
            let _ = self.triage.save();
        }
    }

    fn save_prefs(&self) {
        if !cfg!(test) {
            let _ = preferences::save(&self.prefs);
        }
    }

    fn flush_pending_send_if_any(&mut self) {
        if matches!(&self.pending_undo, Some((_, PendingUndo::Send { .. }))) {
            let (_, pending) = self.pending_undo.take().unwrap();
            self.undo_banner = None;
            self.undo_deadline = None;
            if let PendingUndo::Send { draft, .. } = pending {
                self.commit_send_now(draft);
            }
        }
    }

    fn set_undo(&mut self, label: impl Into<String>, seconds: u8, action: PendingUndo) {
        self.flush_pending_send_if_any();
        let id = self.next_undo_id;
        self.next_undo_id += 1;
        self.undo_banner = Some(UndoBanner {
            id,
            label: label.into(),
            seconds_left: seconds,
        });
        self.undo_deadline = Some(Instant::now() + Duration::from_secs(u64::from(seconds)));
        self.pending_undo = Some((id, action));
    }

    fn commit_send_now(&mut self, draft: ComposeDraft) {
        if self.demo {
            self.status_line = match draft.send_later {
                Some(preset) => format!("Scheduled for {} (to {})", preset.label(), draft.to),
                None => format!("Sent to {}", draft.to),
            };
            return;
        }
        let target_acc = draft
            .account_id
            .parse::<u32>()
            .ok()
            .or_else(|| self.workers.keys().copied().next());
        let Some(acc_id) = target_acc else {
            self.status_line = "No account available to send".into();
            return;
        };
        let Some(w) = self.workers.get(&acc_id) else {
            self.status_line = "Account worker not running".into();
            return;
        };
        let send_at = draft
            .send_later
            .map(|preset| send_later_ts(preset, unix_now()));
        let req_id = self.next_send_req_id;
        self.next_send_req_id += 1;
        let sent_path = w
            .folder_by_core_kind(CoreFolderKind::Sent)
            .map(|f| f.path.clone());
        let out = OutgoingMessage {
            client_message_id: None,
            from_account_id: acc_id,
            from_alias: None,
            to: draft.to.clone(),
            cc: draft.cc.clone(),
            bcc: draft.bcc.clone(),
            reply_to: String::new(),
            subject: draft.subject.clone(),
            body: draft.body.clone(),
            html: String::new(),
            attachments: Vec::new(),
            in_reply_to: draft.in_reply_to.clone().unwrap_or_default(),
            references: draft.in_reply_to.clone().unwrap_or_default(),
            draft_origin: None,
            outbox_origin: None,
            sign: false,
            encrypt: false,
            send_at,
            calendar: None,
        };
        w.send(MailRequest::Send {
            message: Box::new(out),
            sent_path,
            request_id: Some(req_id),
        });
        self.status_line = match draft.send_later {
            Some(preset) => format!("Scheduled for {} (to {})", preset.label(), draft.to),
            None => format!("Sent to {}", draft.to),
        };
    }

    // --- Public API Contract ---

    pub fn accounts(&self) -> &[AccountSummary] {
        &self.accounts
    }

    pub fn active_account_id(&self) -> Option<&str> {
        self.active_account_id.as_deref()
    }

    pub fn select_account(&mut self, id: Option<String>) {
        self.active_account_id = id;
        self.recompute_views();
        let next = self.visible_threads.first().map(|t| t.id.clone());
        self.select_thread(next);
    }

    pub fn folders(&self) -> &[FolderSummary] {
        &self.folders
    }

    pub fn active_folder(&self) -> &FolderKind {
        &self.active_folder
    }

    pub fn select_folder(&mut self, folder: FolderKind) {
        if !self.demo {
            let targets: Vec<(u32, u32, String)> = self
                .workers
                .values()
                .filter_map(|w| {
                    w.folder_by_store_kind(&folder)
                        .map(|f| (w.account_id, f.id, f.path.clone()))
                })
                .collect();
            for (acc_id, fid, path) in targets {
                if let Some(w) = self.workers.get(&acc_id) {
                    w.send(MailRequest::LoadMessages {
                        folder_id: fid,
                        path,
                    });
                }
            }
        }
        self.active_folder = folder;
        if self.active_folder != FolderKind::Inbox {
            self.active_split = SplitKind::All;
        }
        self.recompute_views();
        let next = self.visible_threads.first().map(|t| t.id.clone());
        self.select_thread(next);
    }

    pub fn active_split(&self) -> SplitKind {
        self.active_split
    }

    pub fn set_split(&mut self, split: SplitKind) {
        self.active_split = split;
        self.recompute_views();
        if self
            .selected_thread_id
            .as_deref()
            .is_some_and(|id| !self.visible_threads.iter().any(|t| t.id == id))
        {
            let next = self.visible_threads.first().map(|t| t.id.clone());
            self.select_thread(next);
        }
    }

    pub fn split_count(&self, split: SplitKind) -> usize {
        let now = unix_now();
        let due_reminders: HashSet<String> = self.triage.due_reminders(now).into_iter().collect();
        self.all_threads
            .iter()
            .filter(|t| {
                self.matches_account(t)
                    && self.matches_folder(t, &self.active_folder, now, &due_reminders)
                    && self.matches_query(t)
                    && (split == SplitKind::All
                        || (t.row.split == split
                            && !self
                                .triage
                                .blocked
                                .contains(&normalize_email(&t.row.sender_email))))
            })
            .count()
    }

    pub fn search_query(&self) -> &str {
        &self.search_query
    }

    pub fn set_search_query(&mut self, q: String) {
        self.search_query = q;
        self.recompute_views();
        if self
            .selected_thread_id
            .as_deref()
            .is_some_and(|id| !self.visible_threads.iter().any(|t| t.id == id))
        {
            let next = self.visible_threads.first().map(|t| t.id.clone());
            self.select_thread(next);
        }
    }

    pub fn visible_threads(&self) -> &[ThreadRow] {
        &self.visible_threads
    }

    pub fn selected_thread_id(&self) -> Option<&str> {
        self.selected_thread_id.as_deref()
    }

    pub fn select_thread(&mut self, id: Option<String>) {
        self.selected_thread_id = id.clone();
        let Some(tid) = id else {
            self.active_detail = None;
            return;
        };

        // Auto-fetch bodies in live mode as soon as a thread is opened.
        if !self.demo
            && let Some(t) = self.all_threads.iter().find(|t| t.row.id == tid)
            && let Some(w) = self.workers.get(&t.account_num)
        {
            let missing: Vec<(u32, u32)> = t
                .detail
                .messages
                .iter()
                .filter(|m| !w.bodies.contains_key(&(t.folder_path.clone(), m.uid)))
                .filter_map(|m| {
                    w.messages
                        .values()
                        .find(|cm| cm.uid == m.uid)
                        .map(|cm| (cm.id, m.uid))
                })
                .collect();
            if !missing.is_empty() {
                w.send(MailRequest::LoadBodies {
                    items: missing,
                    path: t.folder_path.clone(),
                });
            }
        }

        // Mark unread thread as read on open.
        if let Some(t) = self.all_threads.iter_mut().find(|t| t.row.id == tid)
            && t.row.unread
        {
            t.row.unread = false;
            let acc_num = t.account_num;
            let path = t.folder_path.clone();
            let uid = t.row.uid;
            if !self.demo
                && let Some(w) = self.workers.get(&acc_num)
            {
                w.send(MailRequest::SetSeen {
                    path,
                    uid,
                    seen: true,
                });
            }
            self.recompute_views();
        }

        self.refresh_active_detail();
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.visible_threads.is_empty() {
            return;
        }
        let len = self.visible_threads.len() as isize;
        let current = self
            .selected_thread_id
            .as_deref()
            .and_then(|id| self.visible_threads.iter().position(|t| t.id == id))
            .map(|i| i as isize)
            .unwrap_or(0);
        let next = (current + delta).clamp(0, len - 1) as usize;
        let next_id = self.visible_threads[next].id.clone();
        self.select_thread(Some(next_id));
    }

    pub fn active_detail(&self) -> Option<&ThreadDetail> {
        self.active_detail.as_ref()
    }

    pub fn toggle_message_collapse(&mut self, idx: usize) {
        let Some(tid) = self.selected_thread_id.clone() else {
            return;
        };
        if let Some(t) = self.all_threads.iter_mut().find(|t| t.row.id == tid)
            && let Some(msg) = t.detail.messages.get_mut(idx)
        {
            msg.collapsed = !msg.collapsed;
        }
        self.refresh_active_detail();
    }

    pub fn allow_images_for_sender(&mut self, email: &str) {
        self.triage.trust_images_for(email);
        self.save_triage();
        self.reclassify_all_threads();
        self.refresh_active_detail();
        self.status_line = format!("Images allowed for {email}");
    }

    fn move_selected_to(&mut self, dest_kind: FolderKind, label: &str) {
        let Some(tid) = self.selected_thread_id.clone() else {
            return;
        };
        let Some(idx) = self.all_threads.iter().position(|t| t.row.id == tid) else {
            return;
        };
        let prev_kind = self.all_threads[idx].folder_kind.clone();
        let prev_fid = self.all_threads[idx].row.folder_id.clone();
        let prev_path = self.all_threads[idx].folder_path.clone();
        let acc_num = self.all_threads[idx].account_num;
        let uids = thread_uids_in_folder(&self.workers, &self.all_threads[idx]);
        let msg_ids: Vec<String> = self.all_threads[idx]
            .detail
            .messages
            .iter()
            .filter(|m| !m.message_id.is_empty())
            .map(|m| m.message_id.clone())
            .collect();

        let dest_path = if self.demo {
            dest_kind.label().to_ascii_lowercase()
        } else if let Some(w) = self.workers.get(&acc_num) {
            if let Some(f) = w.folder_by_store_kind(&dest_kind) {
                if uids.len() == 1 {
                    w.send(MailRequest::MoveMessage {
                        path: prev_path.clone(),
                        uid: uids[0],
                        dest: f.path.clone(),
                    });
                } else {
                    w.send(MailRequest::MoveMessages {
                        path: prev_path.clone(),
                        uids,
                        dest: f.path.clone(),
                    });
                }
                f.path.clone()
            } else {
                self.status_line = format!("No {} folder found", dest_kind.label());
                return;
            }
        } else {
            dest_kind.label().to_ascii_lowercase()
        };

        self.all_threads[idx].folder_kind = dest_kind;
        self.all_threads[idx].row.folder_id = dest_path.clone();
        self.all_threads[idx].folder_path = dest_path.clone();

        self.set_undo(
            label,
            UNDO_ACTION_SECS,
            PendingUndo::Move {
                thread_id: tid,
                previous_folder: prev_kind,
                previous_folder_id: prev_fid,
                previous_folder_path: prev_path,
                dest_path,
                account_num: acc_num,
                message_ids: msg_ids,
            },
        );
        self.recompute_views();
        let next = self.visible_threads.first().map(|t| t.id.clone());
        self.select_thread(next);
    }

    pub fn archive_selected(&mut self) {
        self.move_selected_to(FolderKind::Archive, "Archived conversation");
    }

    pub fn trash_selected(&mut self) {
        self.move_selected_to(FolderKind::Trash, "Moved to Trash");
    }

    pub fn toggle_star_selected(&mut self) {
        let Some(tid) = self.selected_thread_id.clone() else {
            return;
        };
        let (prev, next, acc_num, path, uids) = {
            let Some(t) = self.all_threads.iter_mut().find(|t| t.row.id == tid) else {
                return;
            };
            let prev = t.row.starred;
            let next = !prev;
            t.row.starred = next;
            let uids = thread_uids_in_folder(&self.workers, t);
            (prev, next, t.account_num, t.folder_path.clone(), uids)
        };
        if !self.demo
            && let Some(w) = self.workers.get(&acc_num)
        {
            for &uid in &uids {
                w.send(MailRequest::SetFlagged {
                    path: path.clone(),
                    uid,
                    flagged: next,
                });
            }
        }
        self.set_undo(
            if next { "Starred" } else { "Removed star" },
            UNDO_ACTION_SECS,
            PendingUndo::Star {
                thread_id: tid,
                account_num: acc_num,
                folder_path: path,
                uids,
                previous: prev,
            },
        );
        self.recompute_views();
    }

    pub fn toggle_read_selected(&mut self) {
        let Some(tid) = self.selected_thread_id.clone() else {
            return;
        };
        let (prev, next, acc_num, path, uids) = {
            let Some(t) = self.all_threads.iter_mut().find(|t| t.row.id == tid) else {
                return;
            };
            let prev = t.row.unread;
            let next = !prev;
            t.row.unread = next;
            let uids = thread_uids_in_folder(&self.workers, t);
            (prev, next, t.account_num, t.folder_path.clone(), uids)
        };
        if !self.demo
            && let Some(w) = self.workers.get(&acc_num)
        {
            for &uid in &uids {
                w.send(MailRequest::SetSeen {
                    path: path.clone(),
                    uid,
                    seen: !next,
                });
            }
        }
        self.set_undo(
            if next { "Marked unread" } else { "Marked read" },
            UNDO_ACTION_SECS,
            PendingUndo::Read {
                thread_id: tid,
                account_num: acc_num,
                folder_path: path,
                uids,
                previous: prev,
            },
        );
        self.recompute_views();
    }

    pub fn snooze_selected(&mut self, preset: SnoozePreset) {
        let Some(tid) = self.selected_thread_id.clone() else {
            return;
        };
        let prev = self.triage.snoozed.get(&tid).copied();
        let until = snooze_until_ts(preset, unix_now());
        self.triage.set_snooze(&tid, until);
        self.save_triage();
        self.set_undo(
            format!("Snoozed until {}", preset.label()),
            UNDO_ACTION_SECS,
            PendingUndo::Snooze {
                thread_id: tid,
                previous_until: prev,
            },
        );
        self.recompute_views();
        let next = self.visible_threads.first().map(|t| t.id.clone());
        self.select_thread(next);
    }

    pub fn screener_decision(&mut self, allow: bool) {
        let Some(tid) = self.selected_thread_id.clone() else {
            return;
        };
        let Some(email) = self
            .all_threads
            .iter()
            .find(|t| t.row.id == tid)
            .map(|t| normalize_email(&t.row.sender_email))
        else {
            return;
        };
        let prev_allowed = self.triage.allowed.contains(&email);
        let prev_blocked = self.triage.blocked.contains(&email);
        let prev_known = self.known_senders.contains(&email);
        self.triage.decide_screener(&email, allow);
        if allow {
            self.known_senders.insert(email.clone());
        }
        self.save_triage();
        self.set_undo(
            if allow {
                format!("Allowed {email} into People")
            } else {
                format!("Blocked {email}")
            },
            UNDO_ACTION_SECS,
            PendingUndo::Screener {
                email,
                previous_allowed: prev_allowed,
                previous_blocked: prev_blocked,
                previous_known: prev_known,
            },
        );
        self.recompute_views();
        self.refresh_active_detail();
    }

    fn account_for_sender(&self, email: &str) -> Option<u32> {
        let norm = normalize_email(email);
        self.all_threads
            .iter()
            .find(|t| normalize_email(&t.row.sender_email) == norm)
            .map(|t| t.account_num)
    }

    fn send_unsubscribe_mailto(
        &mut self,
        uri: &str,
        preferred_account: Option<u32>,
    ) -> Result<&'static str, String> {
        let target = megamail_core::unsubscribe::parse_mailto(uri)
            .ok_or_else(|| "Invalid mailto unsubscribe URI.".to_owned())?;
        let target_acc = preferred_account
            .filter(|id| self.workers.get(id).is_some_and(|w| w.connected))
            .or_else(|| {
                self.active_account_id
                    .as_deref()
                    .and_then(|s| s.parse::<u32>().ok())
                    .filter(|id| self.workers.get(id).is_some_and(|w| w.connected))
            })
            .or_else(|| {
                self.workers
                    .iter()
                    .find(|(_, w)| w.connected)
                    .map(|(id, _)| *id)
            });
        if let Some(acc_id) = target_acc
            && let Some(w) = self.workers.get(&acc_id)
        {
            let req_id = self.next_send_req_id;
            self.next_send_req_id += 1;
            let sent_path = w
                .folder_by_core_kind(CoreFolderKind::Sent)
                .map(|f| f.path.clone());
            let out = OutgoingMessage {
                client_message_id: None,
                from_account_id: acc_id,
                from_alias: None,
                to: target.to,
                cc: String::new(),
                bcc: String::new(),
                reply_to: String::new(),
                subject: target.subject,
                body: target.body,
                html: String::new(),
                attachments: Vec::new(),
                in_reply_to: String::new(),
                references: String::new(),
                draft_origin: None,
                outbox_origin: None,
                sign: false,
                encrypt: false,
                send_at: None,
                calendar: None,
            };
            w.send(MailRequest::Send {
                message: Box::new(out),
                sent_path,
                request_id: Some(req_id),
            });
            return Ok("mailto");
        }
        open_external_url(uri)?;
        Ok("mailto app")
    }

    pub fn unsubscribe_selected(&mut self) -> String {
        let Some(detail) = self.active_detail.as_ref() else {
            return "No conversation selected.".into();
        };
        let Some(msg) = detail
            .messages
            .iter()
            .rev()
            .find(|m| m.unsubscribe_url.is_some() || m.unsubscribe_mailto.is_some())
        else {
            return "No unsubscribe header found in this conversation.".into();
        };
        let sender = msg.sender_email.clone();
        let one_click = msg
            .one_click_unsubscribe
            .then(|| msg.unsubscribe_url.clone())
            .flatten();
        let mailto = msg.unsubscribe_mailto.clone();
        let web = (!msg.one_click_unsubscribe)
            .then(|| msg.unsubscribe_url.clone())
            .flatten();
        let preferred_account = self
            .selected_thread_id
            .as_deref()
            .and_then(|id| self.all_threads.iter().find(|t| t.row.id == id))
            .map(|t| t.account_num)
            .or_else(|| self.account_for_sender(&sender));

        if self.demo {
            self.triage.mark_unsubscribed(&sender, unix_now());
            for sub in &mut self.subscriptions {
                if normalize_email(&sub.sender_email) == normalize_email(&sender) {
                    sub.unsubscribed = true;
                }
            }
            let status = if one_click.is_some() {
                format!("Unsubscribed from {sender} (one-click demo)")
            } else if mailto.is_some() {
                format!("Unsubscribed from {sender} (mailto demo)")
            } else {
                format!("Opened unsubscribe link for {sender} (demo)")
            };
            self.status_line = status.clone();
            return status;
        }

        let mut web_opened = 0;
        let result = unsubscribe_one_live(
            one_click.as_deref(),
            mailto.as_deref(),
            web.as_deref(),
            &mut web_opened,
            |uri| self.send_unsubscribe_mailto(uri, preferred_account),
        );
        match result {
            Ok(method) => {
                self.triage.mark_unsubscribed(&sender, unix_now());
                for sub in &mut self.subscriptions {
                    if normalize_email(&sub.sender_email) == normalize_email(&sender) {
                        sub.unsubscribed = true;
                    }
                }
                self.save_triage();
                let status = format!("Unsubscribed from {sender} via {method}");
                self.status_line = status.clone();
                status
            }
            Err(err) => {
                let status = format!("Unsubscribe failed for {sender}: {err}");
                self.status_line = status.clone();
                status
            }
        }
    }

    pub fn start_compose(
        &mut self,
        reply_to: Option<&MessageItem>,
        reply_all: bool,
        forward: bool,
    ) -> ComposeDraft {
        let draft_id = format!("draft-{}", self.next_draft_id);
        self.next_draft_id += 1;
        let account_id = self
            .selected_thread_id
            .as_deref()
            .and_then(|id| self.all_threads.iter().find(|t| t.row.id == id))
            .map(|t| t.row.account_id.clone())
            .or_else(|| self.active_account_id.clone())
            .or_else(|| self.accounts.first().map(|a| a.id.clone()))
            .unwrap_or_default();

        let Some(orig) = reply_to else {
            return ComposeDraft {
                id: draft_id,
                account_id,
                to: String::new(),
                cc: String::new(),
                bcc: String::new(),
                subject: String::new(),
                body: String::new(),
                in_reply_to: None,
                send_later: None,
                remind_if_no_reply: false,
            };
        };

        if forward {
            let subject = if orig.subject.to_ascii_lowercase().starts_with("fwd:") {
                orig.subject.clone()
            } else {
                format!("Fwd: {}", orig.subject)
            };
            let body = format!(
                "\n\n---------- Forwarded message ----------\nFrom: {} <{}>\nDate: {}\nSubject: {}\n\n{}",
                orig.sender_name, orig.sender_email, orig.date, orig.subject, orig.text
            );
            return ComposeDraft {
                id: draft_id,
                account_id,
                to: String::new(),
                cc: String::new(),
                bcc: String::new(),
                subject,
                body,
                in_reply_to: None,
                send_later: None,
                remind_if_no_reply: false,
            };
        }

        let own_email = self
            .accounts
            .iter()
            .find(|a| a.id == account_id)
            .map(|a| normalize_email(&a.email))
            .unwrap_or_default();
        let to = orig.sender_email.clone();
        let cc = if reply_all {
            orig.to
                .iter()
                .chain(orig.cc.iter())
                .filter(|addr| {
                    let norm = normalize_email(addr);
                    !norm.is_empty() && norm != own_email && norm != normalize_email(&to)
                })
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            String::new()
        };
        let subject = if orig.subject.to_ascii_lowercase().starts_with("re:") {
            orig.subject.clone()
        } else {
            format!("Re: {}", orig.subject)
        };
        let in_reply_to = (!orig.message_id.is_empty()).then(|| orig.message_id.clone());

        ComposeDraft {
            id: draft_id,
            account_id,
            to,
            cc,
            bcc: String::new(),
            subject,
            body: String::new(),
            in_reply_to,
            send_later: None,
            remind_if_no_reply: false,
        }
    }

    /// Optimistically inserts the outgoing reply into `active_detail` immediately
    /// and queues a 10-second Undo Send timer before committing to SMTP.
    pub fn send_draft(&mut self, draft: ComposeDraft) {
        self.flush_pending_send_if_any();
        let msg_uid = self.next_local_uid;
        self.next_local_uid += 1;

        let now = unix_now();
        for addr in split_addrs(&draft.to) {
            self.known_senders.insert(normalize_email(&addr));
        }

        let target_thread_id = draft.in_reply_to.as_deref().and_then(|irt| {
            self.all_threads
                .iter()
                .find(|t| t.detail.messages.iter().any(|m| m.message_id == irt))
                .map(|t| t.row.id.clone())
        });

        let undo_label = match draft.send_later {
            Some(preset) => format!("Scheduled for {}…", preset.label()),
            None => "Sending message…".into(),
        };
        let status_msg = match draft.send_later {
            Some(preset) => format!("Scheduled for {} (10s to undo)…", preset.label()),
            None => "Sending message (10s to undo)…".into(),
        };

        let undo_action = if let Some(tid) = target_thread_id {
            let (reminder_tid, previous_reminder) = if draft.remind_if_no_reply {
                let prev_rem = self.triage.reminders.get(&tid).copied();
                self.triage.set_reminder(&tid, now + 3 * 86_400);
                self.save_triage();
                (Some(tid.clone()), prev_rem)
            } else {
                (None, None)
            };

            let t = self
                .all_threads
                .iter_mut()
                .find(|t| t.row.id == tid)
                .expect("thread exists");
            let previous_snippet = t.row.snippet.clone();
            let previous_needs_reply = t.row.needs_reply;
            let previous_count = t.row.message_count;

            let out_item = optimistic_message(&draft, msg_uid);
            for m in &mut t.detail.messages {
                m.collapsed = true;
            }
            t.detail.messages.push(out_item);
            t.row.message_count = t.detail.messages.len();
            t.row.snippet = snippet_of(&draft.body);
            t.row.needs_reply = false;
            t.row.timestamp = match draft.send_later {
                Some(preset) => format!("Scheduled for {}", preset.label()),
                None => "Just now".into(),
            };
            t.sort_ts = now;

            PendingUndo::Send {
                draft,
                thread_id: tid,
                message_uid: msg_uid,
                previous_snippet,
                previous_needs_reply,
                previous_count,
                created_thread: false,
                reminder_tid,
                previous_reminder,
            }
        } else {
            let new_tid = format!("sent-{msg_uid}");
            let (reminder_tid, previous_reminder) = if draft.remind_if_no_reply {
                let prev_rem = self.triage.reminders.get(&new_tid).copied();
                self.triage.set_reminder(&new_tid, now + 3 * 86_400);
                self.save_triage();
                (Some(new_tid.clone()), prev_rem)
            } else {
                (None, None)
            };
            let sender_email = self
                .accounts
                .iter()
                .find(|a| a.id == draft.account_id)
                .map(|a| a.email.clone())
                .unwrap_or_else(|| "me@localhost".into());
            let out_item = optimistic_message(&draft, msg_uid);
            let row = ThreadRow {
                id: new_tid.clone(),
                account_id: draft.account_id.clone(),
                folder_id: "sent".into(),
                uid: msg_uid,
                sender_name: "Me".into(),
                sender_email: sender_email.clone(),
                recipients_label: draft.to.clone(),
                subject: if draft.subject.trim().is_empty() {
                    "(no subject)".into()
                } else {
                    draft.subject.clone()
                },
                snippet: snippet_of(&draft.body),
                timestamp: match draft.send_later {
                    Some(preset) => format!("Scheduled for {}", preset.label()),
                    None => "Just now".into(),
                },
                unread: false,
                starred: false,
                has_attachments: false,
                message_count: 1,
                split: SplitKind::People,
                dmarc: DmarcStatus::Pass,
                snoozed_until: None,
                needs_reply: false,
            };
            let detail = ThreadDetail {
                thread_id: new_tid.clone(),
                subject: row.subject.clone(),
                sender_name: "Me".into(),
                sender_email: sender_email.clone(),
                sender_domain: domain_of(&sender_email),
                dmarc: DmarcStatus::Pass,
                messages: vec![out_item],
                recent_from_sender: Vec::new(),
                images_allowed: true,
            };
            self.all_threads.insert(
                0,
                StoredThread {
                    row,
                    detail,
                    folder_kind: FolderKind::Sent,
                    sort_ts: now,
                    has_list_hint: false,
                    account_num: draft.account_id.parse::<u32>().unwrap_or(1),
                    folder_path: "sent".into(),
                    is_junk: false,
                },
            );
            PendingUndo::Send {
                draft,
                thread_id: new_tid,
                message_uid: msg_uid,
                previous_snippet: String::new(),
                previous_needs_reply: false,
                previous_count: 0,
                created_thread: true,
                reminder_tid,
                previous_reminder,
            }
        };

        self.set_undo(undo_label, UNDO_SEND_SECS, undo_action);
        self.recompute_views();
        self.refresh_active_detail();
        self.status_line = status_msg;
    }

    pub fn undo_last(&mut self) {
        let Some((_, pending)) = self.pending_undo.take() else {
            return;
        };
        self.undo_banner = None;
        self.undo_deadline = None;
        match pending {
            PendingUndo::Send {
                thread_id,
                message_uid,
                previous_snippet,
                previous_needs_reply,
                previous_count,
                created_thread,
                reminder_tid,
                previous_reminder,
                ..
            } => {
                if created_thread {
                    self.all_threads.retain(|t| t.row.id != thread_id);
                } else if let Some(t) = self.all_threads.iter_mut().find(|t| t.row.id == thread_id)
                {
                    t.detail.messages.retain(|m| m.uid != message_uid);
                    if let Some(last) = t.detail.messages.last_mut() {
                        last.collapsed = false;
                    }
                    t.row.snippet = previous_snippet;
                    t.row.needs_reply = previous_needs_reply;
                    t.row.message_count = previous_count;
                }
                if let Some(rtid) = reminder_tid {
                    match previous_reminder {
                        Some(ts) => self.triage.set_reminder(&rtid, ts),
                        None => {
                            self.triage.clear_reminder(&rtid);
                        }
                    }
                    self.save_triage();
                }
                self.status_line = "Send undone".into();
            }
            PendingUndo::Move {
                thread_id,
                previous_folder,
                previous_folder_id,
                previous_folder_path,
                dest_path,
                account_num,
                message_ids,
            } => {
                if let Some(t) = self.all_threads.iter_mut().find(|t| t.row.id == thread_id) {
                    t.folder_kind = previous_folder.clone();
                    t.row.folder_id = previous_folder_id.clone();
                    t.folder_path = previous_folder_path.clone();
                }
                if !self.demo
                    && let Some(w) = self.workers.get(&account_num)
                {
                    let dest_fid = w
                        .folder_by_store_kind(&previous_folder)
                        .map(|f| f.id)
                        .unwrap_or(0);
                    w.send(MailRequest::UndoMove {
                        path: dest_path,
                        dest: previous_folder_path,
                        dest_folder_id: dest_fid,
                        message_ids,
                    });
                }
                self.status_line = "Move undone".into();
            }
            PendingUndo::Star {
                thread_id,
                account_num,
                folder_path,
                uids,
                previous,
            } => {
                if let Some(t) = self.all_threads.iter_mut().find(|t| t.row.id == thread_id) {
                    t.row.starred = previous;
                }
                if !self.demo
                    && let Some(w) = self.workers.get(&account_num)
                {
                    for uid in uids {
                        w.send(MailRequest::SetFlagged {
                            path: folder_path.clone(),
                            uid,
                            flagged: previous,
                        });
                    }
                }
                self.status_line = "Star change undone".into();
            }
            PendingUndo::Read {
                thread_id,
                account_num,
                folder_path,
                uids,
                previous,
            } => {
                if let Some(t) = self.all_threads.iter_mut().find(|t| t.row.id == thread_id) {
                    t.row.unread = previous;
                }
                if !self.demo
                    && let Some(w) = self.workers.get(&account_num)
                {
                    for uid in uids {
                        w.send(MailRequest::SetSeen {
                            path: folder_path.clone(),
                            uid,
                            seen: !previous,
                        });
                    }
                }
                self.status_line = "Read change undone".into();
            }
            PendingUndo::Snooze {
                thread_id,
                previous_until,
            } => {
                match previous_until {
                    Some(ts) => self.triage.set_snooze(&thread_id, ts),
                    None => {
                        self.triage.clear_snooze(&thread_id);
                    }
                }
                self.save_triage();
                self.status_line = "Snooze undone".into();
            }
            PendingUndo::Screener {
                email,
                previous_allowed,
                previous_blocked,
                previous_known,
            } => {
                self.triage.allowed.remove(&email);
                self.triage.blocked.remove(&email);
                self.known_senders.remove(&email);
                if previous_allowed {
                    self.triage.allowed.insert(email.clone());
                }
                if previous_blocked {
                    self.triage.blocked.insert(email.clone());
                }
                if previous_known {
                    self.known_senders.insert(email);
                }
                self.save_triage();
                self.status_line = "Screener decision undone".into();
            }
        }
        self.recompute_views();
        self.refresh_active_detail();
    }

    pub fn dismiss_undo(&mut self) {
        self.flush_pending_send_if_any();
        self.undo_banner = None;
        self.undo_deadline = None;
        self.pending_undo = None;
    }

    pub fn tick_undo(&mut self) -> bool {
        self.tick_undo_at(Instant::now())
    }

    fn tick_undo_at(&mut self, now: Instant) -> bool {
        let Some(deadline) = self.undo_deadline else {
            return false;
        };
        if self.undo_banner.is_none() {
            self.undo_deadline = None;
            return false;
        }
        if now >= deadline {
            // Timer expired: commit pending send if any, then clear banner.
            self.undo_banner = None;
            self.undo_deadline = None;
            if let Some((_, pending)) = self.pending_undo.take()
                && let PendingUndo::Send { draft, .. } = pending
            {
                self.commit_send_now(draft);
            }
            return true;
        }
        let remaining = deadline.duration_since(now);
        let secs_left = remaining
            .as_secs()
            .saturating_add(u64::from(remaining.subsec_nanos() > 0))
            .clamp(1, u64::from(u8::MAX)) as u8;
        if let Some(banner) = self.undo_banner.as_mut()
            && banner.seconds_left != secs_left
        {
            banner.seconds_left = secs_left;
            return true;
        }
        false
    }

    pub fn undo_banner(&self) -> Option<&UndoBanner> {
        self.undo_banner.as_ref()
    }

    pub fn subscriptions(&self) -> &[SubscriptionItem] {
        &self.subscriptions
    }

    pub fn toggle_subscription_select(&mut self, idx: usize) {
        if let Some(item) = self.subscriptions.get_mut(idx) {
            item.selected = !item.selected;
        }
    }

    pub fn unsubscribe_single_subscription(&mut self, idx: usize) -> String {
        let Some(item) = self.subscriptions.get(idx) else {
            return "Subscription not found.".into();
        };
        if item.unsubscribed {
            let msg = format!("Already unsubscribed from {}.", item.sender_email);
            self.status_line = msg.clone();
            return msg;
        }
        let sender = item.sender_email.clone();
        let one_click = item.one_click_url.clone();
        let mailto = item.mailto.clone();
        let web = item.web_url.clone();
        let preferred_account = self.account_for_sender(&sender);

        if self.demo {
            if let Some(item) = self.subscriptions.get_mut(idx) {
                item.unsubscribed = true;
                item.selected = false;
            }
            self.triage.mark_unsubscribed(&sender, unix_now());
            let msg = if one_click.is_some() {
                format!("Unsubscribed from {sender} (one-click demo)")
            } else if mailto.is_some() {
                format!("Unsubscribed from {sender} (mailto demo)")
            } else {
                format!("Opened unsubscribe link for {sender} (demo)")
            };
            self.status_line = msg.clone();
            return msg;
        }

        let mut web_opened = 0usize;
        let res = unsubscribe_one_live(
            one_click.as_deref(),
            mailto.as_deref(),
            web.as_deref(),
            &mut web_opened,
            |uri| self.send_unsubscribe_mailto(uri, preferred_account),
        );
        match res {
            Ok(method) => {
                if let Some(item) = self.subscriptions.get_mut(idx) {
                    item.unsubscribed = true;
                    item.selected = false;
                }
                self.triage.mark_unsubscribed(&sender, unix_now());
                self.save_triage();
                let msg = format!("Unsubscribed from {sender} via {method}");
                self.status_line = msg.clone();
                msg
            }
            Err(err) => {
                let msg = format!("Unsubscribe failed for {sender}: {err}");
                self.status_line = msg.clone();
                msg
            }
        }
    }

    pub fn unsubscribe_selected_subscriptions(&mut self) -> String {
        let targets: Vec<(
            usize,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
        )> = self
            .subscriptions
            .iter()
            .enumerate()
            .filter(|(_, item)| item.selected && !item.unsubscribed)
            .map(|(idx, item)| {
                (
                    idx,
                    item.sender_email.clone(),
                    item.one_click_url.clone(),
                    item.mailto.clone(),
                    item.web_url.clone(),
                )
            })
            .collect();

        let mut done = 0usize;
        let mut failed = 0usize;
        let mut web_opened = 0usize;
        let mut first_err: Option<String> = None;

        for (idx, sender, one_click, mailto, web) in targets {
            if self.demo {
                if let Some(item) = self.subscriptions.get_mut(idx) {
                    item.unsubscribed = true;
                    item.selected = false;
                }
                self.triage.mark_unsubscribed(&sender, unix_now());
                done += 1;
                continue;
            }
            let preferred_account = self.account_for_sender(&sender);
            let res = unsubscribe_one_live(
                one_click.as_deref(),
                mailto.as_deref(),
                web.as_deref(),
                &mut web_opened,
                |uri| self.send_unsubscribe_mailto(uri, preferred_account),
            );
            match res {
                Ok(_) => {
                    if let Some(item) = self.subscriptions.get_mut(idx) {
                        item.unsubscribed = true;
                        item.selected = false;
                    }
                    self.triage.mark_unsubscribed(&sender, unix_now());
                    done += 1;
                }
                Err(err) => {
                    failed += 1;
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
            }
        }
        self.save_triage();
        let msg = if done == 0 && failed == 0 {
            "Select one or more subscriptions first.".into()
        } else if failed == 0 {
            format!("Unsubscribed from {done} sender(s).")
        } else {
            format!(
                "Unsubscribed from {done} sender(s); {failed} failed ({})",
                first_err.unwrap_or_default()
            )
        };
        self.status_line = msg.clone();
        msg
    }

    pub fn prefs(&self) -> &UserPrefs {
        &self.prefs
    }

    pub fn cycle_layout(&mut self) {
        self.prefs.layout = self.prefs.layout.next();
        self.save_prefs();
    }

    pub fn set_layout(&mut self, m: LayoutMode) {
        self.prefs.layout = m;
        self.save_prefs();
    }

    pub fn set_reader_mode(&mut self, m: ReaderMode) {
        self.prefs.reader_mode = m;
        self.save_prefs();
    }

    pub fn cycle_reader_mode(&mut self) {
        self.prefs.reader_mode = self.prefs.reader_mode.next();
        self.save_prefs();
    }

    pub fn toggle_nav_collapsed(&mut self) {
        self.prefs.nav_collapsed = !self.prefs.nav_collapsed;
        self.save_prefs();
    }

    pub fn toggle_theme(&mut self) {
        self.prefs.dark_mode = match self.prefs.dark_mode {
            None => Some(true),
            Some(true) => Some(false),
            Some(false) => None,
        };
        self.save_prefs();
    }

    pub fn toggle_reduced_motion(&mut self) {
        self.prefs.reduced_motion = !self.prefs.reduced_motion;
        self.save_prefs();
    }

    pub fn toggle_sender_panel(&mut self) {
        self.prefs.show_sender_panel = !self.prefs.show_sender_panel;
        self.save_prefs();
    }

    pub fn toggle_auto_load_images(&mut self) {
        self.prefs.auto_load_images = !self.prefs.auto_load_images;
        self.save_prefs();
        self.reclassify_all_threads();
        self.refresh_active_detail();
    }

    pub fn add_account_app_password(
        &mut self,
        email: String,
        password: String,
        label: Option<String>,
    ) -> Result<String, String> {
        let email = email.trim().to_owned();
        discovery::validate_email_address(&email).map_err(|e| format!("Invalid email: {e:?}"))?;
        if password.trim().is_empty() {
            return Err("Password is required.".into());
        }

        if let Some((_, _, Some(blocked))) = app_password_guide("", &email) {
            return Err(blocked.to_owned());
        }

        let report = discovery::discover(&email)
            .map_err(|e| format!("Server discovery failed for {email}: {e:?}"))?;
        let candidate = report
            .candidates
            .iter()
            .find(|c| {
                c.incoming.tls != TlsMode::Plaintext
                    && c.outgoing.tls != TlsMode::Plaintext
                    && c.incoming.auth == AuthMethod::Password
            })
            .ok_or_else(|| {
                format!("No encrypted password IMAP/SMTP settings found for {email}.")
            })?;

        let imap_host = candidate.incoming.host.clone();
        if let Some((_, _, Some(blocked))) = app_password_guide(&imap_host, &email) {
            return Err(blocked.to_owned());
        }
        let cleaned = clean_app_password(&imap_host, &email, &password);

        let username = match &candidate.incoming.username {
            UsernameTemplate::LocalPart => email
                .split_once('@')
                .map(|(l, _)| l.to_owned())
                .unwrap_or_else(|| email.clone()),
            UsernameTemplate::Literal(s) => s.clone(),
            _ => email.clone(),
        };

        let mut cfg = AccountConfig::new(email.clone());
        cfg.name = label
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| email.clone());
        cfg.label = label.filter(|s| !s.trim().is_empty());
        cfg.imap_host = imap_host;
        cfg.imap_port = candidate.incoming.port;
        cfg.smtp_host = candidate.outgoing.host.clone();
        cfg.smtp_port = candidate.outgoing.port;
        cfg.username = username;
        cfg.password = cleaned.clone();
        cfg.security = Some(ServerSecurity {
            imap_starttls: candidate.incoming.tls == TlsMode::StartTls,
            smtp_starttls: candidate.outgoing.tls == TlsMode::StartTls,
            imap_accept_invalid_certs: false,
            smtp_accept_invalid_certs: false,
            smtp_no_auth: candidate.outgoing.auth == AuthMethod::None,
        });

        let test = worker::test_connection_blocking(cfg.clone());
        if let Err(err) = test.incoming {
            return Err(format!("IMAP login failed: {err}"));
        }
        if let Err(err) = test.smtp {
            return Err(format!("SMTP login failed: {err}"));
        }

        config::store_password(&cfg.email, &cleaned)
            .map_err(|e| format!("Could not store password in keyring: {e}"))?;
        let mut all_accounts = config::load().unwrap_or_default();
        all_accounts.retain(|a| !a.email.eq_ignore_ascii_case(&cfg.email));
        all_accounts.push(cfg.clone());
        config::save(&all_accounts)
            .map_err(|e| format!("Could not save account configuration: {e}"))?;

        if let Ok(profiles) = config::load_profiles_existing()
            && let Some((id, loaded_cfg)) = profiles
                .into_iter()
                .find(|(_, a)| a.email.eq_ignore_ascii_case(&cfg.email))
        {
            self.spawn_account_worker(id, loaded_cfg);
        }
        self.status_line = format!("Added {email}");
        Ok(format!("Connected {email}"))
    }

    pub fn sync_now(&mut self) {
        if self.demo {
            self.status_line = "Demo mailbox is already up to date".into();
            return;
        }
        for w in self.workers.values_mut() {
            w.syncing = true;
            w.send(MailRequest::RefreshUnread);
            if let Some(inbox) = w.folder_by_core_kind(CoreFolderKind::Inbox) {
                w.send(MailRequest::LoadMessages {
                    folder_id: inbox.id,
                    path: inbox.path.clone(),
                });
            }
        }
        self.status_line = "Syncing…".into();
    }

    pub fn status_line(&self) -> &str {
        &self.status_line
    }
}

fn map_core_folder_kind(kind: CoreFolderKind, name: &str) -> FolderKind {
    match kind {
        CoreFolderKind::Inbox => FolderKind::Inbox,
        CoreFolderKind::Starred => FolderKind::Starred,
        CoreFolderKind::Sent => FolderKind::Sent,
        CoreFolderKind::Drafts => FolderKind::Drafts,
        CoreFolderKind::Archive => FolderKind::Archive,
        CoreFolderKind::Junk => FolderKind::Spam,
        CoreFolderKind::Trash => FolderKind::Trash,
        CoreFolderKind::Templates | CoreFolderKind::Custom => FolderKind::Custom(name.to_owned()),
    }
}

fn map_trust(trust: Option<SenderTrust>) -> DmarcStatus {
    match trust {
        Some(SenderTrust::Pass) => DmarcStatus::Pass,
        Some(SenderTrust::Fail) => DmarcStatus::Fail,
        Some(SenderTrust::Suspicious) => DmarcStatus::Suspicious,
        Some(SenderTrust::Unverified) | None => DmarcStatus::Neutral,
    }
}

fn split_addrs(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn thread_key_for_message(account_id: u32, m: &CoreMessage) -> String {
    let root = m
        .references
        .split_whitespace()
        .next()
        .filter(|s| !s.is_empty())
        .or_else(|| (!m.message_id.is_empty()).then_some(m.message_id.as_str()));
    match root {
        Some(id) => format!("{account_id}:{id}"),
        None => format!("{account_id}:uid:{}", m.uid),
    }
}

fn snippet_of(body: &str) -> String {
    let line = body
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let mut out: String = line.chars().take(120).collect();
    if line.chars().count() > 120 {
        out.push('…');
    }
    out
}

fn thread_uids_in_folder(workers: &HashMap<u32, WorkerHandle>, t: &StoredThread) -> Vec<u32> {
    let mut uids = Vec::new();
    if let Some(w) = workers.get(&t.account_num) {
        let target_fid = w
            .folders
            .iter()
            .find(|f| f.path == t.folder_path)
            .map(|f| f.id);
        for m in &t.detail.messages {
            let in_folder = match target_fid {
                Some(fid) => w.messages.contains_key(&(fid, m.uid)),
                None => false,
            };
            if in_folder && !uids.contains(&m.uid) {
                uids.push(m.uid);
            }
        }
    } else {
        for m in &t.detail.messages {
            if !uids.contains(&m.uid) {
                uids.push(m.uid);
            }
        }
    }
    if uids.is_empty() {
        uids.push(t.row.uid);
    }
    uids
}

fn optimistic_message(draft: &ComposeDraft, uid: u32) -> MessageItem {
    let date = match draft.send_later {
        Some(preset) => format!("Scheduled for {}", preset.label()),
        None => "Sending…".into(),
    };
    MessageItem {
        uid,
        message_id: format!("local-{uid}@megamail"),
        sender_name: "Me".into(),
        sender_email: "me@local".into(),
        to: split_addrs(&draft.to),
        cc: split_addrs(&draft.cc),
        subject: draft.subject.clone(),
        date,
        html: None,
        text: draft.body.clone(),
        dmarc: DmarcStatus::Pass,
        is_junk: false,
        attachments: Vec::new(),
        unsubscribe_url: None,
        unsubscribe_mailto: None,
        one_click_unsubscribe: false,
        collapsed: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_mailbox_navigation_and_splits() {
        let mut store = MailStore::new(true);
        assert!(store.is_demo());
        assert_eq!(store.accounts().len(), 2);
        assert!(store.split_count(SplitKind::All) >= 10);
        assert!(store.split_count(SplitKind::People) >= 2);
        assert!(store.split_count(SplitKind::Screener) >= 2);
        assert!(store.split_count(SplitKind::Updates) >= 2);
        assert!(store.split_count(SplitKind::Newsletters) >= 2);

        let first = store.selected_thread_id().unwrap().to_owned();
        store.move_selection(1);
        assert_ne!(store.selected_thread_id(), Some(first.as_str()));

        store.set_split(SplitKind::Newsletters);
        assert!(
            store
                .visible_threads()
                .iter()
                .all(|t| t.split == SplitKind::Newsletters)
        );
    }

    #[test]
    fn optimistic_reply_and_undo_send() {
        let mut store = MailStore::new(true);
        store.select_thread(Some("demo-1".into()));
        let before_count = store.active_detail().unwrap().messages.len();
        let last_msg = store
            .active_detail()
            .unwrap()
            .messages
            .last()
            .unwrap()
            .clone();

        let mut draft = store.start_compose(Some(&last_msg), false, false);
        draft.body = "Friday morning works great!".into();
        draft.remind_if_no_reply = true;
        store.send_draft(draft);

        assert_eq!(
            store.active_detail().unwrap().messages.len(),
            before_count + 1
        );
        assert_eq!(store.undo_banner().unwrap().seconds_left, 10);
        assert!(store.triage.reminders.contains_key("demo-1"));

        let start = store.undo_deadline.unwrap() - Duration::from_secs(10);
        // At +150ms the wall-clock timer has not crossed a whole-second boundary.
        assert!(!store.tick_undo_at(start + Duration::from_millis(150)));
        assert_eq!(store.undo_banner().unwrap().seconds_left, 10);
        // At +1s it decrements cleanly by 1.
        assert!(store.tick_undo_at(start + Duration::from_secs(1)));
        assert_eq!(store.undo_banner().unwrap().seconds_left, 9);

        // Undo cancels the send, removes the optimistic card, and clears the reminder.
        store.undo_last();
        assert_eq!(store.active_detail().unwrap().messages.len(), before_count);
        assert!(store.undo_banner().is_none());
        assert!(store.undo_deadline.is_none());
        assert!(!store.triage.reminders.contains_key("demo-1"));

        // Send Later expires cleanly at +10s with scheduled status in demo mode.
        let mut scheduled = store.start_compose(None, false, false);
        scheduled.to = "friend@example.com".into();
        scheduled.subject = "Tomorrow note".into();
        scheduled.body = "See you soon.".into();
        scheduled.send_later = Some(crate::store::types::SendLaterPreset::TomorrowMorning);
        scheduled.remind_if_no_reply = true;
        store.send_draft(scheduled);
        assert!(
            store
                .undo_banner()
                .unwrap()
                .label
                .starts_with("Scheduled for Tomorrow morning")
        );
        // Brand-new message attaches reminder to the newly created thread, NOT demo-1.
        assert!(!store.triage.reminders.contains_key("demo-1"));
        assert!(
            store
                .triage
                .reminders
                .keys()
                .any(|k| k.starts_with("sent-"))
        );

        let start2 = store.undo_deadline.unwrap() - Duration::from_secs(10);
        assert!(store.tick_undo_at(start2 + Duration::from_secs(10)));
        assert!(store.undo_banner().is_none());
        assert!(
            store
                .status_line()
                .starts_with("Scheduled for Tomorrow morning")
        );
    }

    #[test]
    fn snooze_archive_and_screener_undo() {
        let mut store = MailStore::new(true);
        store.select_thread(Some("demo-4".into())); // Samir in Screener
        store.screener_decision(true);
        assert_eq!(
            store
                .all_threads
                .iter()
                .find(|t| t.row.id == "demo-4")
                .unwrap()
                .row
                .split,
            SplitKind::People
        );
        store.undo_last();
        assert_eq!(
            store
                .all_threads
                .iter()
                .find(|t| t.row.id == "demo-4")
                .unwrap()
                .row
                .split,
            SplitKind::Screener
        );

        store.select_thread(Some("demo-1".into()));
        store.snooze_selected(SnoozePreset::TomorrowMorning);
        assert!(store.visible_threads().iter().all(|t| t.id != "demo-1"));
        store.undo_last();
        assert!(store.visible_threads().iter().any(|t| t.id == "demo-1"));

        store.select_thread(Some("demo-1".into()));
        store.archive_selected();
        assert!(store.visible_threads().iter().all(|t| t.id != "demo-1"));
        store.undo_last();
        assert!(store.visible_threads().iter().any(|t| t.id == "demo-1"));
    }

    #[test]
    fn dmarc_fail_blocks_images_until_trusted() {
        let mut store = MailStore::new(true);
        store.select_thread(Some("demo-5".into()));
        let detail = store.active_detail().unwrap();
        assert_eq!(detail.dmarc, DmarcStatus::Fail);
        assert!(!detail.images_allowed);

        let email = detail.sender_email.clone();
        store.allow_images_for_sender(&email);
        assert!(store.active_detail().unwrap().images_allowed);
    }
}
