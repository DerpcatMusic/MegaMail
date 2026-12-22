//! Lean `MailStore` wrapping `megamail-core` workers, cache, config, and demo mode.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use megamail_core::cache::{Cache, SubscriptionSender};
use megamail_core::config::{self, AccountConfig, ServerSecurity};
use megamail_core::discovery::{self, AuthMethod, TlsMode, UsernameTemplate};
use megamail_core::models::{
    Folder as CoreFolder, FolderKind as CoreFolderKind, Message as CoreMessage, Rsvp, SenderCheck,
    SenderTrust,
};
use megamail_core::worker::{
    self, CalendarPart, MailRequest, OutgoingMessage, SendOutcome, WorkerEvent,
};

use crate::store::agent_drafts::{AgentDraft, AgentDraftStore};
use crate::store::avatars;
use crate::store::demo;
use crate::store::preferences;
use crate::store::signatures::{
    ComposeFont, EmailSignature, QuickSnippet, RichComposeOptions, SignatureStore, SnippetStore,
    TextAlign, apply_merge_vars, compose_body_to_plain, compose_rich_to_html,
};
use crate::store::triage::{
    DateGroupCutoffs, TriageState, app_password_guide, clean_app_password,
    clean_markdown_from_html, date_group_label, domain_of, is_paper_trail_email, normalize_email,
    open_external_url, parse_natural_datetime, plain_reader_text, send_later_ts, snooze_until_ts,
    subscriptions_from_cache, unix_now, unsubscribe_one_live,
};
use crate::store::types::{
    AccountSummary, AttachmentMeta, ComposeDraft, Density, DmarcStatus, FileCategory,
    FileGalleryItem, FilterMode, FolderKind, FolderSummary, LayoutMode, MessageItem, ReaderMode,
    SnoozePreset, SortMode, SplitKind, SubscriptionItem, ThemePreset, ThreadDetail, ThreadRow,
    UiScale, UndoBanner, UserPrefs,
};

const UNDO_SEND_SECS: u8 = 10;
const UNDO_ACTION_SECS: u8 = 6;
const SUBSCRIPTION_WINDOW_DAYS: i64 = 90;
const INITIAL_CACHE_LIMIT: usize = 2500;

enum CacheBootstrap {
    Reader(Cache),
    AccountInbox {
        account_id: u32,
        folders: Vec<CoreFolder>,
        inbox_folder_id: Option<u32>,
        messages: Vec<CoreMessage>,
        checks: HashMap<(String, u32), SenderCheck>,
    },
    FolderMessages {
        account_id: u32,
        folder_id: u32,
        messages: Vec<CoreMessage>,
        checks: HashMap<(String, u32), SenderCheck>,
    },
    Enrichment {
        known_senders: HashSet<String>,
        subscriptions: Vec<SubscriptionSender>,
    },
}

#[derive(Clone, Debug)]
struct StoredThread {
    row: ThreadRow,
    /// Populated in demo mode (and standalone local drafts); `None` in live mode
    /// so `rebuild_live_threads()` never runs `html2text` across the whole mailbox.
    detail: Option<ThreadDetail>,
    /// Chronological (oldest -> newest) member references `(folder_id, folder_path, uid)`.
    members: Vec<(u32, String, u32)>,
    /// Per-thread collapsed overrides in live mode keyed by message UID.
    collapsed_overrides: HashMap<u32, bool>,
    folder_kind: FolderKind,
    sort_ts: i64,
    has_list_hint: bool,
    account_num: u32,
    folder_path: String,
    is_junk: bool,
    /// Precomputed lowercase `"sender_name sender_email"` for zero-allocation search & sweep.
    sender_lower: String,
    /// Precomputed lowercase `"sender_name sender_email recipients subject snippet"` for instant search.
    search_haystack: String,
    /// Precomputed Hey-style Paper Trail flag (receipts, invoices, orders, shipping, billing).
    is_paper_trail: bool,
}

impl StoredThread {
    fn compute_indices(&mut self) {
        let sender_email_l = self.row.sender_email.to_ascii_lowercase();
        let sender_name_l = self.row.sender_name.to_ascii_lowercase();
        let subject_l = self.row.subject.to_ascii_lowercase();
        let snippet_l = self.row.snippet.to_ascii_lowercase();
        self.is_paper_trail = is_paper_trail_email(&sender_email_l, &subject_l, &snippet_l);
        self.sender_lower = format!("{sender_name_l} {sender_email_l}");
        self.search_haystack = format!(
            "{} {} {} {} {}",
            sender_name_l,
            sender_email_l,
            self.row.recipients_label.to_ascii_lowercase(),
            subject_l,
            snippet_l
        );
    }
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
    BulkMove {
        items: Vec<(String, FolderKind, String, String, String, u32, Vec<String>)>,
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
            FolderKind::Important => self.folders.iter().find(|f| is_important_folder(f)),
            FolderKind::Starred => self.folder_by_core_kind(CoreFolderKind::Starred),
            FolderKind::Sent => self.folder_by_core_kind(CoreFolderKind::Sent),
            FolderKind::Drafts => self.folder_by_core_kind(CoreFolderKind::Drafts),
            FolderKind::AllMail => self
                .folders
                .iter()
                .find(|f| is_all_mail_folder(f))
                .or_else(|| self.folder_by_core_kind(CoreFolderKind::Archive)),
            FolderKind::Archive => self
                .folders
                .iter()
                .find(|f| f.kind == CoreFolderKind::Archive && !is_all_mail_folder(f))
                .or_else(|| self.folder_by_core_kind(CoreFolderKind::Archive)),
            FolderKind::Spam => self.folder_by_core_kind(CoreFolderKind::Junk),
            FolderKind::Trash => self.folder_by_core_kind(CoreFolderKind::Trash),
            FolderKind::Snoozed | FolderKind::PaperTrail => None,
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
    signatures: SignatureStore,
    snippets: SnippetStore,
    agent_drafts: AgentDraftStore,
    agent_drafts_mtime: u128,
    wakeup_tx: futures::channel::mpsc::UnboundedSender<()>,
    wakeup_rx: Option<futures::channel::mpsc::UnboundedReceiver<()>>,
    accounts: Vec<AccountSummary>,
    workers: HashMap<u32, WorkerHandle>,
    folders: Vec<FolderSummary>,
    all_threads: Vec<StoredThread>,
    /// O(1) index from `thread_id` -> slot in `all_threads`.
    thread_index: HashMap<String, usize>,
    visible_threads: Vec<ThreadRow>,
    active_account_id: Option<String>,
    active_folder: FolderKind,
    active_split: SplitKind,
    filter_mode: FilterMode,
    sort_mode: SortMode,
    search_query: String,
    selected_thread_id: Option<String>,
    checked_threads: HashSet<String>,
    last_checked_thread: Option<String>,
    active_detail: Option<ThreadDetail>,
    subscriptions: Vec<SubscriptionItem>,
    known_senders: HashSet<String>,
    read_cache: Option<Cache>,
    cache_tx: Option<Sender<CacheBootstrap>>,
    cache_rx: Option<Receiver<CacheBootstrap>>,
    avatar_cache: HashMap<String, Option<PathBuf>>,
    logo_fetch_queued: HashSet<String>,
    logo_fetch_tx: Option<Sender<String>>,
    logo_fetch_rx: Option<Receiver<(String, Option<PathBuf>)>>,
    undo_banner: Option<UndoBanner>,
    undo_deadline: Option<Instant>,
    pending_undo: Option<(u64, PendingUndo)>,
    next_undo_id: u64,
    next_draft_id: u64,
    next_send_req_id: u64,
    next_local_uid: u32,
    list_version: u64,
    detail_version: u64,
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
        let (wakeup_tx, wakeup_rx) = futures::channel::mpsc::unbounded();

        let mut store = Self {
            demo,
            prefs,
            triage,
            signatures: SignatureStore::default(),
            snippets: SnippetStore::default(),
            agent_drafts: AgentDraftStore::default(),
            agent_drafts_mtime: 0,
            wakeup_tx,
            wakeup_rx: Some(wakeup_rx),
            accounts: Vec::new(),
            workers: HashMap::new(),
            folders: Vec::new(),
            all_threads: Vec::new(),
            thread_index: HashMap::new(),
            visible_threads: Vec::new(),
            active_account_id: None,
            active_folder: FolderKind::Inbox,
            active_split: SplitKind::All,
            filter_mode: FilterMode::All,
            sort_mode: SortMode::Newest,
            search_query: String::new(),
            selected_thread_id: None,
            checked_threads: HashSet::new(),
            last_checked_thread: None,
            active_detail: None,
            subscriptions: Vec::new(),
            known_senders: HashSet::new(),
            read_cache: None,
            cache_tx: None,
            cache_rx: None,
            avatar_cache: HashMap::new(),
            logo_fetch_queued: HashSet::new(),
            logo_fetch_tx: None,
            logo_fetch_rx: None,
            undo_banner: None,
            undo_deadline: None,
            pending_undo: None,
            next_undo_id: 1,
            next_draft_id: 1,
            next_send_req_id: 1,
            next_local_uid: 900_000,
            list_version: 0,
            detail_version: 0,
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

        let (sig_name, sig_domain) = store
            .accounts
            .first()
            .map(|a| (a.label.clone(), domain_of(&a.email)))
            .unwrap_or_default();
        store.signatures = if cfg!(test) || demo {
            SignatureStore::seeded(&sig_name, &sig_domain)
        } else {
            SignatureStore::load_or_seed(&sig_name, &sig_domain)
        };
        store.snippets = SnippetStore::load_or_seed();
        if !cfg!(test) && !demo {
            store.agent_drafts_mtime = AgentDraftStore::mtime_token();
            store.agent_drafts = AgentDraftStore::load();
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
            .map(|dt| {
                let mut st = StoredThread {
                    account_num: if dt.row.account_id == "studio" { 2 } else { 1 },
                    folder_path: dt.row.folder_id.clone(),
                    is_junk: dt.folder_kind == FolderKind::Spam,
                    members: Vec::new(),
                    collapsed_overrides: HashMap::new(),
                    row: dt.row,
                    detail: Some(dt.detail),
                    folder_kind: dt.folder_kind,
                    sort_ts: dt.sort_ts,
                    has_list_hint: dt.has_list_hint,
                    sender_lower: String::new(),
                    search_haystack: String::new(),
                    is_paper_trail: false,
                };
                st.compute_indices();
                st
            })
            .collect();
        self.rebuild_thread_index();
        self.subscriptions = demo::demo_subscriptions();
        self.reclassify_all_threads();
    }

    fn load_live(&mut self) {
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

        // Background single-thread logo fetcher for DMARC-Pass non-shared domains.
        let (logo_req_tx, logo_req_rx) = channel::<String>();
        let (logo_res_tx, logo_res_rx) = channel::<(String, Option<PathBuf>)>();
        let logo_wake = self.wakeup_tx.clone();
        let _ = std::thread::Builder::new()
            .name("megamail-logos".into())
            .spawn(move || {
                while let Ok(email) = logo_req_rx.recv() {
                    let Some(org) = avatars::organization_domain(&email) else {
                        continue;
                    };
                    if avatars::is_shared_domain(&org) {
                        continue;
                    }
                    let path = avatars::fetch_brand_logo_if_missing(&email);
                    if logo_res_tx.send((org, path)).is_err() {
                        break;
                    }
                    let _ = logo_wake.unbounded_send(());
                }
            });
        self.logo_fetch_tx = Some(logo_req_tx);
        self.logo_fetch_rx = Some(logo_res_rx);

        // Fast non-blocking SQLite cache hydrator thread (Step A: Inboxes, Step B: enrichment).
        let (cache_tx, cache_rx) = channel::<CacheBootstrap>();
        let hydrator_tx = cache_tx.clone();
        let cache_wake = self.wakeup_tx.clone();
        let enabled_ids: Vec<u32> = enabled.iter().map(|(id, _)| *id).collect();
        let _ = std::thread::Builder::new()
            .name("megamail-hydrate".into())
            .spawn(move || {
                let Ok(cache) = Cache::open() else {
                    return;
                };
                if let Ok(reader) = cache.read_connection() {
                    let _ = hydrator_tx.send(CacheBootstrap::Reader(reader));
                    let _ = cache_wake.unbounded_send(());
                }
                // Step A: hydrate each account's folders + latest Inbox slice immediately.
                for id in enabled_ids {
                    let folders = cache.load_folders(id);
                    let inbox = folders.iter().find(|f| f.kind == CoreFolderKind::Inbox);
                    let (inbox_folder_id, messages, checks) = if let Some(inbox) = inbox {
                        let (msgs, checks) =
                            load_cached_folder_slice(&cache, id, &inbox.path, inbox.id);
                        (Some(inbox.id), msgs, checks)
                    } else {
                        (None, Vec::new(), HashMap::new())
                    };
                    if hydrator_tx
                        .send(CacheBootstrap::AccountInbox {
                            account_id: id,
                            folders,
                            inbox_folder_id,
                            messages,
                            checks,
                        })
                        .is_err()
                    {
                        return;
                    }
                    let _ = cache_wake.unbounded_send(());
                }
                // Step B: run heavier scans strictly AFTER all Inboxes have been sent.
                let mut known_senders = HashSet::new();
                for (_, email, _) in cache.address_history() {
                    let norm = normalize_email(&email);
                    if !norm.is_empty() {
                        known_senders.insert(norm);
                    }
                }
                let since = unix_now() - SUBSCRIPTION_WINDOW_DAYS * 86_400;
                let subscriptions = cache.subscription_senders(since);
                let _ = hydrator_tx.send(CacheBootstrap::Enrichment {
                    known_senders,
                    subscriptions,
                });
                let _ = cache_wake.unbounded_send(());
            });
        self.cache_tx = Some(cache_tx);
        self.cache_rx = Some(cache_rx);

        // Spawn mail workers AFTER kicking off the cache hydrator so cached rows paint first.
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
        let wake_tx = self.wakeup_tx.clone();
        let tx = worker::spawn(id, Some(cfg.clone()), move |event| {
            let _ = event_tx.send(event);
            let _ = wake_tx.unbounded_send(());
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

    /// Take the instant event-driven wakeup receiver fired by IMAP IDLE push workers,
    /// SQLite hydrators, and logo fetchers so `WorkspaceView` wakes in <1ms on new mail.
    pub fn take_event_wakeup(&mut self) -> Option<futures::channel::mpsc::UnboundedReceiver<()>> {
        self.wakeup_rx.take()
    }

    pub fn is_syncing(&self) -> bool {
        if self.demo {
            return false;
        }
        self.workers.values().any(|w| {
            self.active_account_id
                .as_deref()
                .is_none_or(|a| w.account_key == a)
                && w.syncing
        })
    }

    pub fn signatures(&self) -> &[EmailSignature] {
        &self.signatures.signatures
    }

    pub fn default_signature_for(&self, account_id: &str) -> Option<&EmailSignature> {
        self.signatures.default_for(account_id)
    }

    pub fn save_signature(&mut self, sig: EmailSignature) {
        self.signatures.upsert(sig);
        if !self.demo && !cfg!(test) {
            let _ = self.signatures.save();
        }
    }

    pub fn delete_signature(&mut self, id: &str) {
        self.signatures.delete(id);
        if !self.demo && !cfg!(test) {
            let _ = self.signatures.save();
        }
    }

    pub fn set_default_signature(&mut self, account_id: &str, sig_id: Option<String>) {
        self.signatures
            .default_for_account
            .insert(account_id.to_owned(), sig_id.unwrap_or_default());
        if !self.demo && !cfg!(test) {
            let _ = self.signatures.save();
        }
    }

    pub fn default_snippet_for(&self, account_id: &str) -> Option<&QuickSnippet> {
        self.snippets.default_for(account_id)
    }

    pub fn save_snippet(&mut self, snippet: QuickSnippet) {
        self.snippets.upsert(snippet);
        if !self.demo && !cfg!(test) {
            let _ = self.snippets.save();
        }
    }

    pub fn delete_snippet(&mut self, id: &str) {
        self.snippets.delete(id);
        if !self.demo && !cfg!(test) {
            let _ = self.snippets.save();
        }
    }

    pub fn set_default_snippet(&mut self, account_id: &str, snippet_id: Option<String>) {
        self.snippets
            .default_for_account
            .insert(account_id.to_owned(), snippet_id.unwrap_or_default());
        if !self.demo && !cfg!(test) {
            let _ = self.snippets.save();
        }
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
        // Detect any new review drafts staged by AI agents via `megamail mcp`.
        let mtime = AgentDraftStore::mtime_token();
        if mtime != self.agent_drafts_mtime {
            self.agent_drafts_mtime = mtime;
            self.agent_drafts = AgentDraftStore::load();
            changed = true;
        }
        let ids: Vec<u32> = self.workers.keys().copied().collect();
        let mut to_load_messages: Vec<(u32, u32, String)> = Vec::new();
        let mut rebuild_needed = false;
        let mut view_dirty = false;
        let mut detail_dirty = false;
        let mut triage_dirty = false;
        let mut dirty_body_keys: Vec<(u32, String, u32)> = Vec::new();
        let mut dirty_checks: Vec<(u32, String, u32, DmarcStatus)> = Vec::new();

        // 1. Drain instant SQLite cache hydrator messages.
        let mut cache_events = Vec::new();
        if let Some(rx) = &self.cache_rx {
            while let Ok(ev) = rx.try_recv() {
                cache_events.push(ev);
            }
        }
        for ev in cache_events {
            changed = true;
            match ev {
                CacheBootstrap::Reader(reader) => {
                    self.read_cache = Some(reader);
                }
                CacheBootstrap::AccountInbox {
                    account_id,
                    folders,
                    inbox_folder_id,
                    messages,
                    checks,
                } => {
                    if let Some(w) = self.workers.get_mut(&account_id) {
                        if w.folders.is_empty() {
                            w.folders = folders;
                        }
                        if let Some(fid) = inbox_folder_id {
                            let has_live = w.messages.keys().any(|(f, _)| *f == fid);
                            if !has_live {
                                for m in messages {
                                    w.messages.entry((fid, m.uid)).or_insert(m);
                                }
                            }
                        }
                        for (k, check) in checks {
                            w.checks.entry(k).or_insert(check);
                        }
                        rebuild_needed = true;
                    }
                }
                CacheBootstrap::FolderMessages {
                    account_id,
                    folder_id,
                    messages,
                    checks,
                } => {
                    if let Some(w) = self.workers.get_mut(&account_id) {
                        for m in messages {
                            w.messages.entry((folder_id, m.uid)).or_insert(m);
                        }
                        for (k, check) in checks {
                            w.checks.entry(k).or_insert(check);
                        }
                        rebuild_needed = true;
                    }
                }
                CacheBootstrap::Enrichment {
                    known_senders,
                    subscriptions,
                } => {
                    self.known_senders.extend(known_senders);
                    self.subscriptions = subscriptions_from_cache(subscriptions, &self.triage);
                    rebuild_needed = true;
                }
            }
        }

        // 2. Drain background brand-logo fetches.
        let mut logo_events = Vec::new();
        if let Some(rx) = &self.logo_fetch_rx {
            while let Ok(ev) = rx.try_recv() {
                logo_events.push(ev);
            }
        }
        for (org_domain, maybe_path) in logo_events {
            if let Some(path) = maybe_path {
                for (email, cached) in &mut self.avatar_cache {
                    if avatars::organization_domain(email).as_deref() == Some(org_domain.as_str()) {
                        *cached = Some(path.clone());
                    }
                }
                for t in &mut self.all_threads {
                    if avatars::organization_domain(&t.row.sender_email).as_deref()
                        == Some(org_domain.as_str())
                    {
                        t.row.avatar_path = Some(path.clone());
                    }
                }
                view_dirty = true;
                changed = true;
            }
        }

        // 3. Drain live IMAP/JMAP/Graph worker events.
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
                            if w.syncing || self.status_line != "Up to date" {
                                w.syncing = false;
                                self.status_line = "Up to date".into();
                                changed = true;
                            }
                        }
                        WorkerEvent::FolderUnread { folder_id, unread } => {
                            let active_f = self.active_folder.clone();
                            if let Some(f) = w.folders.iter_mut().find(|f| f.id == folder_id)
                                && f.unread != unread
                            {
                                let grew = unread > f.unread;
                                let is_live_watch = f.kind == CoreFolderKind::Inbox
                                    || map_core_folder_kind(f.kind, &f.name, &f.path) == active_f;
                                f.unread = unread;
                                if grew && is_live_watch {
                                    to_load_messages.push((id, f.id, f.path.clone()));
                                }
                                view_dirty = true;
                            }
                        }
                        WorkerEvent::FolderUnreadByPath { path, unread } => {
                            let active_f = self.active_folder.clone();
                            if let Some(f) = w.folders.iter_mut().find(|f| f.path == path)
                                && f.unread != unread
                            {
                                let grew = unread > f.unread;
                                let is_live_watch = f.kind == CoreFolderKind::Inbox
                                    || map_core_folder_kind(f.kind, &f.name, &f.path) == active_f;
                                f.unread = unread;
                                if grew && is_live_watch {
                                    to_load_messages.push((id, f.id, f.path.clone()));
                                }
                                view_dirty = true;
                            }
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
                                w.bodies.insert((path.clone(), uid), body);
                                dirty_body_keys.push((id, path, uid));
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
                                let dmarc = map_trust(Some(check.trust));
                                w.checks.insert((path.clone(), uid), check);
                                dirty_checks.push((id, path.clone(), uid, dmarc));
                            }
                            dirty_body_keys.push((id, path, uid));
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
                                let dmarc = map_trust(Some(check.trust));
                                w.checks.insert((path.clone(), uid), check);
                                dirty_checks.push((id, path, uid, dmarc));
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
                                w.attachments.insert((path.clone(), uid), mapped);
                                dirty_body_keys.push((id, path, uid));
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
                            if self.status_line != text {
                                self.status_line = text;
                                changed = true;
                            }
                        }
                        WorkerEvent::Error { text, .. } => {
                            w.syncing = false;
                            self.status_line = text;
                            changed = true;
                        }
                        _ => {}
                    }
                }
            }
        }

        // Apply O(1) in-place DMARC updates without triggering full mailbox rebuilds.
        if !dirty_checks.is_empty() {
            for (acc_id, path, uid, dmarc) in &dirty_checks {
                for t in &mut self.all_threads {
                    if t.account_num == *acc_id
                        && t.members.iter().any(|(_, p, u)| p == path && *u == *uid)
                    {
                        if t.row.dmarc != *dmarc {
                            t.row.dmarc = *dmarc;
                            view_dirty = true;
                        }
                        if self.selected_thread_id.as_deref() == Some(t.row.id.as_str()) {
                            detail_dirty = true;
                        }
                    }
                }
            }
        }

        // Only refresh the active reader detail when an arrived body/attachment matches it.
        if !dirty_body_keys.is_empty()
            && let Some(sel_id) = self.selected_thread_id.as_deref()
            && let Some(&idx) = self.thread_index.get(sel_id)
            && let Some(t) = self.all_threads.get(idx)
            && dirty_body_keys.iter().any(|(acc_id, path, uid)| {
                t.account_num == *acc_id
                    && t.members.iter().any(|(_, p, u)| p == path && *u == *uid)
            })
        {
            detail_dirty = true;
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
            if self.selected_thread_id.is_none()
                && let Some(first_id) = self.visible_threads.first().map(|t| t.id.clone())
            {
                self.select_thread(Some(first_id));
            } else if detail_dirty || self.active_detail.is_none() {
                self.refresh_active_detail();
            }
            changed = true;
        } else {
            if view_dirty {
                self.recompute_views();
                changed = true;
            }
            if detail_dirty {
                self.refresh_active_detail();
                changed = true;
            }
        }
        changed
    }

    fn rebuild_live_threads(&mut self) {
        let now = unix_now();
        let cutoffs = DateGroupCutoffs::from_now(now);
        let mut threads = Vec::new();
        let mut logo_candidates: Vec<String> = Vec::new();

        // Snapshot existing collapsed overrides so worker refreshes don't fold open messages.
        let prev_collapsed: HashMap<String, HashMap<u32, bool>> = self
            .all_threads
            .iter()
            .filter(|t| !t.collapsed_overrides.is_empty())
            .map(|t| (t.row.id.clone(), t.collapsed_overrides.clone()))
            .collect();

        // Resolve worker account data and build lightweight thread rows (ZERO html2text!).
        let worker_ids: Vec<u32> = self.workers.keys().copied().collect();
        for wid in worker_ids {
            let (account_key, connected, syncing, inbox_unread, grouped) = {
                let Some(w) = self.workers.get(&wid) else {
                    continue;
                };
                let inbox_unread: usize = w
                    .folders
                    .iter()
                    .filter(|f| f.kind == CoreFolderKind::Inbox)
                    .map(|f| f.unread as usize)
                    .sum();
                let mut groups: HashMap<String, Vec<(u32, FolderKind, String, &CoreMessage)>> =
                    HashMap::new();
                for ((fid, _), m) in &w.messages {
                    let Some(folder) = w.folders.iter().find(|f| f.id == *fid) else {
                        continue;
                    };
                    let fkind = map_core_folder_kind(folder.kind, &folder.name, &folder.path);
                    let key = thread_key_for_message(w.account_id, m);
                    groups
                        .entry(key)
                        .or_default()
                        .push((*fid, fkind, folder.path.clone(), m));
                }
                let mut built = Vec::with_capacity(groups.len());
                for (key, mut msgs) in groups {
                    msgs.sort_by_key(|(_, _, _, m)| m.timestamp);
                    let Some((_, latest_kind, latest_path, latest)) = msgs.last().cloned() else {
                        continue;
                    };
                    let latest_check = w.checks.get(&(latest_path.clone(), latest.uid));
                    let latest_dmarc = map_trust(latest_check.map(|c| c.trust));
                    let has_list_hint = latest_check.is_some_and(|c| c.unsubscribe.is_some());
                    let unread = msgs.iter().any(|(_, _, _, m)| m.unread);
                    let starred = msgs.iter().any(|(_, _, _, m)| m.starred);
                    let has_attachments = msgs.iter().any(|(_, _, _, m)| m.has_attachment);
                    let members: Vec<(u32, String, u32)> = msgs
                        .iter()
                        .map(|(fid, _, path, m)| (*fid, path.clone(), m.uid))
                        .collect();
                    built.push((
                        key,
                        latest_kind,
                        latest_path,
                        latest.uid,
                        latest.from_name.clone(),
                        latest.from_addr.clone(),
                        latest.to.clone(),
                        latest.subject.clone(),
                        latest.preview.clone(),
                        latest.date.clone(),
                        latest.timestamp,
                        unread,
                        starred,
                        has_attachments,
                        latest_dmarc,
                        has_list_hint,
                        members,
                    ));
                }
                (
                    w.account_key.clone(),
                    w.connected,
                    w.syncing,
                    inbox_unread,
                    built,
                )
            };

            if let Some(acc) = self.accounts.iter_mut().find(|a| a.id == account_key) {
                acc.connected = connected;
                acc.syncing = syncing;
                acc.unread = inbox_unread;
            }

            for (
                key,
                latest_kind,
                latest_path,
                latest_uid,
                from_name,
                from_addr,
                to_raw,
                subject_raw,
                preview,
                date,
                timestamp,
                unread,
                starred,
                has_attachments,
                latest_dmarc,
                has_list_hint,
                members,
            ) in grouped
            {
                let is_junk = latest_kind == FolderKind::Spam;
                let known = self.known_senders.contains(&normalize_email(&from_addr));
                let split = self
                    .triage
                    .classify_split(&from_addr, &from_name, known, has_list_hint)
                    .unwrap_or(SplitKind::All);
                let avatar_path = self.avatar_path_for(&from_addr);
                if latest_dmarc == DmarcStatus::Pass && avatar_path.is_none() {
                    logo_candidates.push(from_addr.clone());
                }
                let sender_name = if from_name.is_empty() {
                    from_addr.clone()
                } else {
                    from_name
                };
                let row = ThreadRow {
                    id: key.clone(),
                    account_id: account_key.clone(),
                    folder_id: latest_path.clone(),
                    uid: latest_uid,
                    sender_name,
                    sender_email: from_addr,
                    recipients_label: if to_raw.trim().is_empty() {
                        "Me".into()
                    } else {
                        to_raw
                    },
                    subject: if subject_raw.trim().is_empty() {
                        "(no subject)".into()
                    } else {
                        subject_raw
                    },
                    snippet: preview,
                    timestamp: date,
                    unread,
                    starred,
                    has_attachments,
                    message_count: members.len(),
                    split,
                    dmarc: latest_dmarc,
                    snoozed_until: self.triage.snoozed_label(&key, now),
                    needs_reply: unread && split == SplitKind::People,
                    avatar_path,
                    date_group: cutoffs.label(timestamp).to_owned(),
                    timestamp_secs: timestamp,
                };
                let collapsed_overrides = prev_collapsed.get(&key).cloned().unwrap_or_default();
                let mut st = StoredThread {
                    row,
                    detail: None,
                    members,
                    collapsed_overrides,
                    folder_kind: latest_kind,
                    sort_ts: timestamp,
                    has_list_hint,
                    account_num: wid,
                    folder_path: latest_path,
                    is_junk,
                    sender_lower: String::new(),
                    search_haystack: String::new(),
                    is_paper_trail: false,
                };
                st.compute_indices();
                threads.push(st);
            }
        }

        for email in logo_candidates {
            self.queue_logo_fetch_if_needed(&email);
        }

        // Preserve any optimistic outgoing send metadata still waiting on Undo Send.
        if let Some((
            _,
            PendingUndo::Send {
                draft,
                thread_id,
                created_thread,
                ..
            },
        )) = &self.pending_undo
        {
            if !*created_thread
                && let Some(t) = threads.iter_mut().find(|t| t.row.id == *thread_id)
            {
                t.row.message_count = t.members.len() + 1;
                t.row.snippet = snippet_of(&draft.body);
                t.row.needs_reply = false;
            }
        }

        threads.sort_by(|a, b| b.sort_ts.cmp(&a.sort_ts));
        self.all_threads = threads;
        self.rebuild_thread_index();
    }

    fn rebuild_thread_index(&mut self) {
        self.thread_index.clear();
        self.thread_index.reserve(self.all_threads.len());
        for (idx, t) in self.all_threads.iter().enumerate() {
            self.thread_index.insert(t.row.id.clone(), idx);
        }
    }

    pub fn avatar_path_for(&mut self, email: &str) -> Option<PathBuf> {
        let key = normalize_email(email);
        if key.is_empty() {
            return None;
        }
        if let Some(cached) = self.avatar_cache.get(&key) {
            return cached.clone();
        }
        let found = avatars::cached_avatar_path(&key);
        self.avatar_cache.insert(key, found.clone());
        found
    }

    fn queue_logo_fetch_if_needed(&mut self, email: &str) {
        let Some(tx) = &self.logo_fetch_tx else {
            return;
        };
        let Some(org) = avatars::organization_domain(email) else {
            return;
        };
        if avatars::is_shared_domain(&org) || !self.logo_fetch_queued.insert(org) {
            return;
        }
        let _ = tx.send(email.to_owned());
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
            if let Some(detail) = t.detail.as_mut() {
                detail.images_allowed = self.triage.images_allowed(
                    &t.row.sender_email,
                    t.row.dmarc,
                    t.is_junk,
                    self.prefs.auto_load_images,
                );
            }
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
            FolderKind::PaperTrail => {
                t.is_paper_trail && !matches!(t.folder_kind, FolderKind::Trash | FolderKind::Spam)
            }
            FolderKind::Starred => t.row.starred,
            FolderKind::Snoozed => snoozed,
            FolderKind::AllMail => {
                if t.folder_kind == FolderKind::AllMail {
                    true
                } else {
                    let worker_has_all_mail = !self.demo
                        && self
                            .workers
                            .get(&t.account_num)
                            .is_some_and(|w| w.folders.iter().any(is_all_mail_folder));
                    !worker_has_all_mail
                        && !matches!(t.folder_kind, FolderKind::Trash | FolderKind::Spam)
                }
            }
            other => t.folder_kind == *other,
        }
    }

    /// Pre-parsed lowercase search terms computed ONCE per query (zero per-thread heap allocations).
    fn parse_search_terms(&self) -> (bool, Vec<String>) {
        let q = self.search_query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return (false, Vec::new());
        }
        let (from_only, rest) = match q.strip_prefix("from:") {
            Some(r) => (true, r.trim()),
            None => (false, q.as_str()),
        };
        let words: Vec<String> = rest.split_whitespace().map(str::to_owned).collect();
        (from_only, words)
    }

    #[inline]
    fn matches_query_terms(t: &StoredThread, from_only: bool, words: &[String]) -> bool {
        if words.is_empty() {
            return true;
        }
        let hay = if from_only {
            t.sender_lower.as_str()
        } else {
            t.search_haystack.as_str()
        };
        words.iter().all(|w| hay.contains(w.as_str()))
    }

    fn recompute_views(&mut self) {
        let now = unix_now();
        let woke = self.triage.expire_due_snoozes(now);
        if !woke.is_empty() {
            self.save_triage();
        }
        let due_reminders: HashSet<String> = self.triage.due_reminders(now).into_iter().collect();
        self.reclassify_all_threads_with_due(now, &due_reminders);

        // Single-pass O(N) folder & demo-account unread counters (zero intermediate Vecs!).
        let standard = [
            FolderKind::Inbox,
            FolderKind::Important,
            FolderKind::PaperTrail,
            FolderKind::Starred,
            FolderKind::Snoozed,
            FolderKind::Sent,
            FolderKind::Drafts,
            FolderKind::AllMail,
            FolderKind::Archive,
            FolderKind::Spam,
            FolderKind::Trash,
        ];
        let mut std_total = [0usize; 11];
        let mut std_unread = [0usize; 11];
        let mut custom_counts: HashMap<String, usize> = HashMap::new();
        let mut demo_unread: HashMap<&str, usize> = HashMap::new();

        // Precompute which workers have a dedicated All Mail IMAP folder (O(accounts) once!).
        let all_mail_workers: HashSet<u32> = if self.demo {
            HashSet::new()
        } else {
            self.workers
                .iter()
                .filter(|(_, w)| w.folders.iter().any(is_all_mail_folder))
                .map(|(id, _)| *id)
                .collect()
        };

        for t in &self.all_threads {
            let snoozed = self.triage.is_snoozed(&t.row.id, now);
            let reminded = due_reminders.contains(&t.row.id);
            if self.demo && t.folder_kind == FolderKind::Inbox && !snoozed && t.row.unread {
                *demo_unread.entry(t.row.account_id.as_str()).or_insert(0) += 1;
            }
            if !self.matches_account(t) {
                continue;
            }
            let u = usize::from(t.row.unread);
            if (t.folder_kind == FolderKind::Inbox || reminded) && !snoozed {
                std_total[0] += 1;
                std_unread[0] += u;
            }
            if t.folder_kind == FolderKind::Important {
                std_total[1] += 1;
                std_unread[1] += u;
            }
            if t.is_paper_trail && !matches!(t.folder_kind, FolderKind::Trash | FolderKind::Spam) {
                std_total[2] += 1;
                std_unread[2] += u;
            }
            if t.row.starred {
                std_total[3] += 1;
                std_unread[3] += u;
            }
            if snoozed {
                std_total[4] += 1;
                std_unread[4] += u;
            }
            match &t.folder_kind {
                FolderKind::Sent => {
                    std_total[5] += 1;
                    std_unread[5] += u;
                }
                FolderKind::Drafts => {
                    std_total[6] += 1;
                    std_unread[6] += u;
                }
                FolderKind::Archive => {
                    std_total[8] += 1;
                    std_unread[8] += u;
                }
                FolderKind::Spam => {
                    std_total[9] += 1;
                    std_unread[9] += u;
                }
                FolderKind::Trash => {
                    std_total[10] += 1;
                    std_unread[10] += u;
                }
                FolderKind::Custom(path) => {
                    *custom_counts.entry(path.clone()).or_insert(0) += 1;
                }
                _ => {}
            }
            let in_all_mail = t.folder_kind == FolderKind::AllMail
                || (!all_mail_workers.contains(&t.account_num)
                    && !matches!(t.folder_kind, FolderKind::Trash | FolderKind::Spam));
            if in_all_mail {
                std_total[7] += 1;
                std_unread[7] += u;
            }
        }

        if self.demo {
            for acc in &mut self.accounts {
                acc.unread = demo_unread.get(acc.id.as_str()).copied().unwrap_or(0);
            }
        }

        self.folders = standard
            .into_iter()
            .enumerate()
            .map(|(i, kind)| {
                let id = kind.label().to_ascii_lowercase();
                let name = kind.label();
                let total = std_total[i];
                let mut unread = std_unread[i];
                if total == 0 && !self.demo {
                    let server_unread: usize = self
                        .workers
                        .values()
                        .filter(|w| {
                            self.active_account_id
                                .as_deref()
                                .is_none_or(|a| w.account_key == a)
                        })
                        .filter_map(|w| w.folder_by_store_kind(&kind))
                        .map(|f| f.unread as usize)
                        .sum();
                    if server_unread > 0 {
                        unread = server_unread;
                    }
                }
                FolderSummary {
                    id,
                    kind,
                    name,
                    unread,
                    total,
                }
            })
            .collect();

        // Include custom folders from live workers (excluding Important / All Mail, which are first-class).
        let mut seen_custom = HashSet::new();
        for w in self.workers.values() {
            if let Some(active) = self.active_account_id.as_deref()
                && w.account_key != active
            {
                continue;
            }
            for f in &w.folders {
                if f.kind == CoreFolderKind::Custom
                    && !is_important_folder(f)
                    && !is_all_mail_folder(f)
                    && seen_custom.insert(f.path.clone())
                {
                    let total = custom_counts.get(&f.path).copied().unwrap_or(0);
                    let kind = FolderKind::Custom(f.path.clone());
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

        self.rebuild_visible_threads(now, &due_reminders);
    }

    /// Ultra-fast search / filter / split / sort path: skips redundant folder summary scans
    /// and triage re-classification (`< 0.5ms` on 5,000 threads!).
    fn recompute_visible_only(&mut self) {
        let now = unix_now();
        let due_reminders: HashSet<String> = self.triage.due_reminders(now).into_iter().collect();
        self.rebuild_visible_threads(now, &due_reminders);
    }

    fn rebuild_visible_threads(&mut self, now: i64, due_reminders: &HashSet<String>) {
        let cutoffs = DateGroupCutoffs::from_now(now);
        let (from_only, words) = self.parse_search_terms();

        // For GroupBySender: precompute each sender's latest sort_ts so active senders float first.
        let sender_latest_ts: HashMap<String, i64> = if self.sort_mode == SortMode::GroupBySender {
            let mut m: HashMap<String, i64> = HashMap::new();
            for t in &self.all_threads {
                if self.matches_account(t)
                    && self.matches_folder(t, &self.active_folder, now, due_reminders)
                    && Self::matches_query_terms(t, from_only, &words)
                    && self.matches_filter(t)
                {
                    let k = normalize_email(&t.row.sender_email);
                    let entry = m.entry(k).or_insert(i64::MIN);
                    if t.sort_ts > *entry {
                        *entry = t.sort_ts;
                    }
                }
            }
            m
        } else {
            HashMap::new()
        };

        let mut rows: Vec<(bool, bool, i64, i64, String, ThreadRow)> = self
            .all_threads
            .iter()
            .filter(|t| {
                self.matches_account(t)
                    && self.matches_folder(t, &self.active_folder, now, due_reminders)
                    && Self::matches_query_terms(t, from_only, &words)
                    && self.matches_filter(t)
                    && (self.active_split == SplitKind::All
                        || (self.active_folder == FolderKind::Inbox
                            && t.row.split == self.active_split
                            && !self
                                .triage
                                .blocked
                                .contains(&normalize_email(&t.row.sender_email))))
            })
            .map(|t| {
                let mut row = t.row.clone();
                let pinned = self.triage.is_pinned(&row.id);
                let sender_key = if self.sort_mode == SortMode::GroupBySender {
                    normalize_email(&row.sender_email)
                } else {
                    String::new()
                };
                let group_ts = if self.sort_mode == SortMode::GroupBySender {
                    sender_latest_ts.get(&sender_key).copied().unwrap_or(t.sort_ts)
                } else {
                    t.sort_ts
                };
                row.date_group = if pinned {
                    "Pinned".into()
                } else if self.sort_mode == SortMode::GroupBySender {
                    if row.sender_name.is_empty()
                        || row.sender_name.eq_ignore_ascii_case(&row.sender_email)
                    {
                        row.sender_email.clone()
                    } else {
                        format!("{} · {}", row.sender_name, row.sender_email)
                    }
                } else {
                    cutoffs.label(row.timestamp_secs).to_owned()
                };
                (pinned, t.row.unread, t.sort_ts, group_ts, sender_key, row)
            })
            .collect();

        match self.sort_mode {
            SortMode::Newest => rows.sort_by(|a, b| b.0.cmp(&a.0).then(b.2.cmp(&a.2))),
            SortMode::UnreadFirst => {
                rows.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(b.2.cmp(&a.2)))
            }
            SortMode::GroupBySender => rows.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then(b.3.cmp(&a.3))
                    .then(a.4.cmp(&b.4))
                    .then(b.2.cmp(&a.2))
            }),
        }
        self.visible_threads = rows.into_iter().map(|(_, _, _, _, _, r)| r).collect();
        self.list_version = self.list_version.wrapping_add(1);
    }

    fn matches_filter(&self, t: &StoredThread) -> bool {
        match self.filter_mode {
            FilterMode::All => true,
            FilterMode::Unread => t.row.unread,
            FilterMode::Starred => t.row.starred,
            FilterMode::Attachments => t.row.has_attachments,
        }
    }

    fn refresh_active_detail(&mut self) {
        self.detail_version = self.detail_version.wrapping_add(1);
        let Some(id) = self.selected_thread_id.clone() else {
            self.active_detail = None;
            return;
        };

        let Some(&idx) = self.thread_index.get(&id) else {
            self.active_detail = None;
            return;
        };

        // Demo / pre-built threads keep `detail: Some(...)`.
        if let Some(mut detail) = self.all_threads[idx].detail.clone() {
            let is_junk = self.all_threads[idx].is_junk;
            detail.images_allowed = self.triage.images_allowed(
                &detail.sender_email,
                detail.dmarc,
                is_junk,
                self.prefs.auto_load_images,
            );
            detail.avatar_path = self.avatar_path_for(&detail.sender_email);
            for msg in &mut detail.messages {
                msg.avatar_path = self.avatar_path_for(&msg.sender_email);
                if let Some(inv) = &msg.invite {
                    msg.rsvp_status = self
                        .triage
                        .get_rsvp(&inv.key())
                        .and_then(Rsvp::from_partstat)
                        .or(msg.rsvp_status);
                }
            }
            self.active_detail = Some(detail);
            return;
        }

        // Live mode: lazily build ThreadDetail ONLY for this single open thread.
        let (acc_num, subject, sender_name, sender_email, dmarc, is_junk, members, collapsed_ov) = {
            let t = &self.all_threads[idx];
            (
                t.account_num,
                t.row.subject.clone(),
                t.row.sender_name.clone(),
                t.row.sender_email.clone(),
                t.row.dmarc,
                t.is_junk,
                t.members.clone(),
                t.collapsed_overrides.clone(),
            )
        };

        let last_idx = members.len().saturating_sub(1);
        let mut raw_items: Vec<(MessageItem, String)> = Vec::with_capacity(members.len());

        for (i, (fid, path, uid)) in members.iter().enumerate() {
            // Pull body/check from worker memory or fall back to fast indexed SQLite lookup.
            let (msg_opt, cached_body, cached_check, atts) = {
                let Some(w) = self.workers.get(&acc_num) else {
                    continue;
                };
                let msg_opt = w.messages.get(&(*fid, *uid)).cloned();
                let cached_body = w.bodies.get(&(path.clone(), *uid)).cloned();
                let cached_check = w.checks.get(&(path.clone(), *uid)).cloned();
                let atts = w
                    .attachments
                    .get(&(path.clone(), *uid))
                    .cloned()
                    .unwrap_or_default();
                (msg_opt, cached_body, cached_check, atts)
            };
            let Some(m) = msg_opt else {
                continue;
            };
            let body_str = if let Some(b) = cached_body {
                b
            } else if let Some(b) = self
                .read_cache
                .as_ref()
                .and_then(|c| c.load_body(acc_num, path, *uid))
            {
                if let Some(w) = self.workers.get_mut(&acc_num) {
                    w.bodies.insert((path.clone(), *uid), b.clone());
                }
                b
            } else {
                m.body.clone()
            };
            let check = if let Some(c) = cached_check {
                Some(c)
            } else if let Some(c) = self
                .read_cache
                .as_ref()
                .and_then(|c| c.load_sender_check(acc_num, path, *uid))
            {
                if let Some(w) = self.workers.get_mut(&acc_num) {
                    w.checks.insert((path.clone(), *uid), c.clone());
                }
                Some(c)
            } else {
                None
            };
            let unsub = check.as_ref().and_then(|c| c.unsubscribe.as_ref());
            let invite = check.as_ref().and_then(|c| c.invite.as_deref().cloned());
            let rsvp_status = invite.as_ref().and_then(|inv| {
                self.triage
                    .get_rsvp(&inv.key())
                    .and_then(Rsvp::from_partstat)
                    .or_else(|| {
                        let own: Vec<String> =
                            self.accounts.iter().map(|a| a.email.clone()).collect();
                        inv.me(&own).and_then(|me| Rsvp::from_partstat(&me.status))
                    })
            });
            // Lazy HTML-to-text/markdown: skip both expensive `html2text` passes when
            // viewing in Original (Blitz) mode! Saves 5-40ms per email switch.
            let need_text = self.prefs.reader_mode == ReaderMode::Text;
            let need_clean = self.prefs.reader_mode == ReaderMode::Clean;
            let (html, text, clean_markdown) = if body_str.contains('<') {
                (
                    Some(body_str.clone()),
                    if need_text {
                        plain_reader_text(&body_str)
                    } else {
                        m.preview.clone()
                    },
                    if need_clean {
                        clean_markdown_from_html(&body_str)
                    } else {
                        m.preview.clone()
                    },
                )
            } else if !body_str.trim().is_empty() {
                (None, body_str.clone(), body_str)
            } else {
                (None, m.preview.clone(), m.preview.clone())
            };
            let msg_sender = m.from_addr.clone();
            let collapsed = collapsed_ov.get(uid).copied().unwrap_or(i != last_idx);
            let item = MessageItem {
                uid: m.uid,
                message_id: m.message_id,
                sender_name: if m.from_name.is_empty() {
                    m.from_addr.clone()
                } else {
                    m.from_name
                },
                sender_email: m.from_addr,
                to: split_addrs(&m.to),
                cc: split_addrs(&m.cc),
                subject: m.subject,
                date: m.date,
                html,
                text,
                clean_markdown,
                dmarc: map_trust(check.as_ref().map(|c| c.trust)),
                is_junk,
                attachments: atts,
                unsubscribe_url: unsub
                    .and_then(|u| u.one_click.clone().or_else(|| u.web.clone())),
                unsubscribe_mailto: unsub.and_then(|u| u.mailto.clone()),
                one_click_unsubscribe: unsub.is_some_and(|u| u.one_click.is_some()),
                collapsed,
                avatar_path: None,
                invite,
                rsvp_status,
            };
            raw_items.push((item, msg_sender));
        }

        let mut items: Vec<MessageItem> = Vec::with_capacity(raw_items.len());
        for (mut item, msg_sender) in raw_items {
            item.avatar_path = self.avatar_path_for(&msg_sender);
            items.push(item);
        }

        // Include any optimistic outgoing reply waiting on Undo Send.
        if let Some((
            _,
            PendingUndo::Send {
                draft,
                thread_id,
                message_uid,
                ..
            },
        )) = &self.pending_undo
            && *thread_id == id
            && !items.iter().any(|m| m.uid == *message_uid)
        {
            for m in &mut items {
                m.collapsed = true;
            }
            items.push(optimistic_message(draft, *message_uid));
        }

        let norm_sender = normalize_email(&sender_email);
        let recent_from_sender: Vec<String> = if norm_sender.is_empty() {
            Vec::new()
        } else {
            self.all_threads
                .iter()
                .filter(|t| t.row.id != id && normalize_email(&t.row.sender_email) == norm_sender)
                .take(4)
                .map(|t| t.row.subject.clone())
                .collect()
        };

        let images_allowed =
            self.triage
                .images_allowed(&sender_email, dmarc, is_junk, self.prefs.auto_load_images);
        let avatar_path = self.avatar_path_for(&sender_email);
        self.active_detail = Some(ThreadDetail {
            thread_id: id,
            subject,
            sender_name,
            sender_email: sender_email.clone(),
            sender_domain: domain_of(&sender_email),
            dmarc,
            messages: items,
            recent_from_sender,
            images_allowed,
            avatar_path,
        });
    }

    fn save_triage(&self) {
        if !self.demo && !cfg!(test) {
            let _ = self.triage.save();
        }
    }

    fn save_prefs(&self) {
        if !cfg!(test) && !self.demo {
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
        if let Some(ad_id) = draft.agent_draft_id.as_deref() {
            self.discard_agent_draft(ad_id);
        }

        // Individualized mass mail-merge send (private 1:1 emails per recipient, zero BCC leak).
        if !draft.mass_recipients.is_empty() {
            let count = draft.mass_recipients.len();
            if self.demo {
                self.status_line = format!("Sent individualized mass email to {count} recipients");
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
            let sent_path = w
                .folder_by_core_kind(CoreFolderKind::Sent)
                .map(|f| f.path.clone());
            let sig = draft
                .signature_id
                .as_deref()
                .and_then(|id| self.signatures.get(id))
                .cloned();
            let opts = RichComposeOptions {
                align: draft.align,
                font: draft.font,
                font_size_px: draft.font_size_px,
                text_color_hex: draft.text_color_hex.clone(),
            };
            for rec in &draft.mass_recipients {
                let merged_subject = apply_merge_vars(&draft.subject, rec);
                let merged_raw_body = apply_merge_vars(&draft.body, rec);
                let merged_plain = compose_body_to_plain(&merged_raw_body, sig.as_ref());
                let merged_html = compose_rich_to_html(&merged_raw_body, &opts, sig.as_ref());
                let req_id = self.next_send_req_id;
                self.next_send_req_id += 1;
                let out = OutgoingMessage {
                    client_message_id: None,
                    from_account_id: acc_id,
                    from_alias: None,
                    to: if rec.name.trim().is_empty() {
                        rec.email.clone()
                    } else {
                        format!("{} <{}>", rec.name.trim(), rec.email.trim())
                    },
                    cc: draft.cc.clone(),
                    bcc: draft.bcc.clone(),
                    reply_to: String::new(),
                    subject: merged_subject,
                    body: merged_plain,
                    html: merged_html,
                    attachments: draft.attachments.clone(),
                    in_reply_to: String::new(),
                    references: String::new(),
                    draft_origin: None,
                    outbox_origin: None,
                    sign: false,
                    encrypt: false,
                    send_at,
                    calendar: None,
                };
                w.send(MailRequest::Send {
                    message: Box::new(out),
                    sent_path: sent_path.clone(),
                    request_id: Some(req_id),
                });
            }
            self.status_line = format!("Queued individualized mass email to {count} recipients");
            return;
        }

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
            html: draft.html_body.clone(),
            attachments: draft.attachments.clone(),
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
        self.clear_checked();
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
            let targets: Vec<(u32, u32, String, bool)> = self
                .workers
                .values()
                .filter_map(|w| {
                    w.folder_by_store_kind(&folder).map(|f| {
                        let has_cached = w.messages.keys().any(|(fid, _)| *fid == f.id);
                        (w.account_id, f.id, f.path.clone(), has_cached)
                    })
                })
                .collect();
            for (acc_id, fid, path, has_cached) in targets {
                // Hydrate cached SQLite rows off-thread immediately if not loaded yet.
                if !has_cached
                    && let Some(cache_tx) = self.cache_tx.clone()
                    && let Some(reader) = self
                        .read_cache
                        .as_ref()
                        .and_then(|c| c.read_connection().ok())
                {
                    let path_bg = path.clone();
                    let wake_bg = self.wakeup_tx.clone();
                    let _ = std::thread::Builder::new()
                        .name(format!("megamail-folder-{acc_id}"))
                        .spawn(move || {
                            let (messages, checks) =
                                load_cached_folder_slice(&reader, acc_id, &path_bg, fid);
                            let _ = cache_tx.send(CacheBootstrap::FolderMessages {
                                account_id: acc_id,
                                folder_id: fid,
                                messages,
                                checks,
                            });
                            let _ = wake_bg.unbounded_send(());
                        });
                }
                if let Some(w) = self.workers.get(&acc_id) {
                    w.send(MailRequest::LoadMessages {
                        folder_id: fid,
                        path,
                    });
                }
            }
        }
        self.active_folder = folder;
        self.clear_checked();
        if self.active_folder != FolderKind::Inbox {
            self.active_split = SplitKind::All;
        }
        self.recompute_views();
        let next = self.visible_threads.first().map(|t| t.id.clone());
        self.select_thread(next);
    }

    pub fn filter_mode(&self) -> FilterMode {
        self.filter_mode
    }

    pub fn set_filter_mode(&mut self, mode: FilterMode) {
        if self.filter_mode == mode {
            return;
        }
        self.filter_mode = mode;
        self.recompute_visible_only();
        if self
            .selected_thread_id
            .as_deref()
            .is_some_and(|id| !self.visible_threads.iter().any(|t| t.id == id))
        {
            let next = self.visible_threads.first().map(|t| t.id.clone());
            self.select_thread(next);
        }
    }

    pub fn sort_mode(&self) -> SortMode {
        self.sort_mode
    }

    pub fn set_sort_mode(&mut self, mode: SortMode) {
        if self.sort_mode == mode {
            return;
        }
        self.sort_mode = mode;
        self.recompute_visible_only();
    }

    pub fn active_split(&self) -> SplitKind {
        self.active_split
    }

    pub fn set_split(&mut self, split: SplitKind) {
        self.active_split = split;
        self.recompute_visible_only();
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
        let (from_only, words) = self.parse_search_terms();
        self.all_threads
            .iter()
            .filter(|t| {
                self.matches_account(t)
                    && self.matches_folder(t, &self.active_folder, now, &due_reminders)
                    && Self::matches_query_terms(t, from_only, &words)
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
        self.recompute_visible_only();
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

        // Resolve bodies from fast indexed SQLite cache first, then request any remaining over IMAP.
        if !self.demo
            && let Some((acc_num, folder_path, member_refs)) = self
                .all_threads
                .iter()
                .find(|t| t.row.id == tid)
                .map(|t| (t.account_num, t.folder_path.clone(), t.members.clone()))
        {
            let mut missing: Vec<(u32, u32)> = Vec::new();
            for (fid, path, uid) in member_refs {
                let in_mem = self
                    .workers
                    .get(&acc_num)
                    .is_some_and(|w| w.bodies.contains_key(&(path.clone(), uid)));
                if !in_mem {
                    if let Some(body) = self
                        .read_cache
                        .as_ref()
                        .and_then(|c| c.load_body(acc_num, &path, uid))
                    {
                        if let Some(w) = self.workers.get_mut(&acc_num) {
                            w.bodies.insert((path.clone(), uid), body);
                        }
                    } else if let Some(msg_id) = self
                        .workers
                        .get(&acc_num)
                        .and_then(|w| w.messages.get(&(fid, uid)).map(|cm| cm.id))
                    {
                        missing.push((msg_id, uid));
                    }
                }
                let check_in_mem = self
                    .workers
                    .get(&acc_num)
                    .is_some_and(|w| w.checks.contains_key(&(path.clone(), uid)));
                if !check_in_mem
                    && let Some(check) = self
                        .read_cache
                        .as_ref()
                        .and_then(|c| c.load_sender_check(acc_num, &path, uid))
                    && let Some(w) = self.workers.get_mut(&acc_num)
                {
                    w.checks.insert((path, uid), check);
                }
            }
            if !missing.is_empty()
                && let Some(w) = self.workers.get(&acc_num)
            {
                w.send(MailRequest::LoadBodies {
                    items: missing,
                    path: folder_path,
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

    pub fn list_version(&self) -> u64 {
        self.list_version
    }

    pub fn detail_version(&self) -> u64 {
        self.detail_version
    }

    pub fn toggle_message_collapse(&mut self, idx: usize) {
        let Some(tid) = self.selected_thread_id.clone() else {
            return;
        };
        if let Some(t) = self.all_threads.iter_mut().find(|t| t.row.id == tid) {
            if let Some(detail) = t.detail.as_mut() {
                if let Some(msg) = detail.messages.get_mut(idx) {
                    msg.collapsed = !msg.collapsed;
                }
            } else if let Some(&(_, _, uid)) = t.members.get(idx) {
                let last_idx = t.members.len().saturating_sub(1);
                let current = t
                    .collapsed_overrides
                    .get(&uid)
                    .copied()
                    .unwrap_or(idx != last_idx);
                t.collapsed_overrides.insert(uid, !current);
            }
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
        let msg_ids: Vec<String> = if let Some(detail) = &self.all_threads[idx].detail {
            detail
                .messages
                .iter()
                .filter(|m| !m.message_id.is_empty())
                .map(|m| m.message_id.clone())
                .collect()
        } else if let Some(w) = self.workers.get(&acc_num) {
            self.all_threads[idx]
                .members
                .iter()
                .filter_map(|(fid, _, uid)| w.messages.get(&(*fid, *uid)))
                .filter(|m| !m.message_id.is_empty())
                .map(|m| m.message_id.clone())
                .collect()
        } else {
            Vec::new()
        };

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

        let prev_visible_pos = self
            .visible_threads
            .iter()
            .position(|t| t.id == tid);

        self.all_threads[idx].folder_kind = dest_kind.clone();
        self.all_threads[idx].row.folder_id = dest_path.clone();
        self.all_threads[idx].folder_path = dest_path.clone();
        // Spark/Superhuman "Done" behavior: archiving automatically marks the thread read.
        if dest_kind == FolderKind::Archive && self.all_threads[idx].row.unread {
            self.all_threads[idx].row.unread = false;
            if !self.demo
                && let Some(w) = self.workers.get(&acc_num)
            {
                let read_uids = thread_uids_in_folder(&self.workers, &self.all_threads[idx]);
                for uid in read_uids {
                    w.send(MailRequest::SetSeen {
                        path: prev_path.clone(),
                        uid,
                        seen: true,
                    });
                }
            }
        }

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
        let next = if self.prefs.auto_advance {
            prev_visible_pos
                .and_then(|pos| {
                    self.visible_threads
                        .get(pos)
                        .or_else(|| self.visible_threads.last())
                })
                .or_else(|| self.visible_threads.first())
                .map(|t| t.id.clone())
        } else {
            self.visible_threads.first().map(|t| t.id.clone())
        };
        self.select_thread(next);
    }

    pub fn archive_selected(&mut self) {
        self.move_selected_to(FolderKind::Archive, "Archived conversation");
    }

    pub fn trash_selected(&mut self) {
        self.move_selected_to(FolderKind::Trash, "Moved to Trash");
    }

    /// Spark-style Pin / Set Aside: pins or unpins the active thread at the top of the list.
    pub fn toggle_pin_selected(&mut self) {
        let Some(tid) = self.selected_thread_id.clone() else {
            return;
        };
        let pinned = self.triage.toggle_pin(&tid);
        self.save_triage();
        self.recompute_views();
        self.status_line = if pinned {
            "Pinned thread to top".into()
        } else {
            "Unpinned thread".into()
        };
    }

    pub fn is_pinned(&self, thread_id: &str) -> bool {
        self.triage.is_pinned(thread_id)
    }

    /// Toggle VIP priority status for a sender address.
    pub fn toggle_vip_sender(&mut self, sender_email: &str) {
        let is_vip = self.triage.toggle_vip(sender_email);
        self.save_triage();
        self.list_version = self.list_version.wrapping_add(1);
        self.status_line = if is_vip {
            format!("Marked {sender_email} as VIP")
        } else {
            format!("Removed {sender_email} from VIP")
        };
    }

    pub fn is_vip(&self, sender_email: &str) -> bool {
        self.triage.is_vip(sender_email)
    }

    /// AI-staged review drafts waiting in `~/.config/megamail/agent-drafts.json`.
    pub fn agent_drafts(&self) -> &[AgentDraft] {
        &self.agent_drafts.drafts
    }

    /// Reusable quick reply snippets (`~/.config/megamail/snippets.json`).
    pub fn snippets(&self) -> &[QuickSnippet] {
        &self.snippets.snippets
    }

    /// Convert a staged [`AgentDraft`] into an editable [`ComposeDraft`] for the GUI Composer.
    pub fn open_agent_draft(&mut self, id: &str) -> Option<ComposeDraft> {
        let ad = self.agent_drafts.get(id)?.clone();
        let account_id = self
            .accounts
            .iter()
            .find(|a| {
                a.email.eq_ignore_ascii_case(&ad.account)
                    || a.label.eq_ignore_ascii_case(&ad.account)
                    || a.id == ad.account
            })
            .or_else(|| self.accounts.first())
            .map(|a| a.id.clone())
            .unwrap_or_default();
        let signature_id = ad.signature_id.clone().or_else(|| {
            self.signatures
                .default_for(&account_id)
                .map(|s| s.id.clone())
        });
        let draft_id = format!("draft-{}", self.next_draft_id);
        self.next_draft_id += 1;
        Some(ComposeDraft {
            id: draft_id,
            account_id,
            to: ad.to,
            cc: ad.cc,
            bcc: ad.bcc,
            subject: ad.subject,
            body: ad.body,
            html_body: String::new(),
            signature_id,
            align: ad.align,
            font: ad.font,
            font_size_px: ad.font_size_px,
            text_color_hex: ad.text_color_hex,
            mass_recipients: ad.mass_recipients,
            agent_draft_id: Some(ad.id),
            archive_after_send: false,
            attachments: ad.attachments,
            in_reply_to: None,
            send_later: None,
            remind_if_no_reply: false,
            remind_at_ts: None,
        })
    }

    /// Count active (non-Trash, non-Spam, non-Archive) threads from a sender for Bulk Sweep UI.
    pub fn count_threads_from_sender(&self, sender_email: &str) -> usize {
        let needle = normalize_email(sender_email);
        if needle.is_empty() {
            return 0;
        }
        self.all_threads
            .iter()
            .filter(|t| {
                self.matches_account(t)
                    && !matches!(
                        t.folder_kind,
                        FolderKind::Archive | FolderKind::Trash | FolderKind::Spam
                    )
                    && normalize_email(&t.row.sender_email) == needle
            })
            .count()
    }

    /// Spark-style Bulk Sender Sweep: archive or trash all (or all-but-latest) threads
    /// from `sender_email` in one click, with full Undo support.
    pub fn sweep_sender(&mut self, sender_email: &str, keep_latest: bool, trash: bool) -> usize {
        let needle = normalize_email(sender_email);
        if needle.is_empty() {
            return 0;
        }
        let mut matching: Vec<(i64, String)> = self
            .all_threads
            .iter()
            .filter(|t| {
                self.matches_account(t)
                    && !matches!(
                        t.folder_kind,
                        FolderKind::Archive | FolderKind::Trash | FolderKind::Spam
                    )
                    && normalize_email(&t.row.sender_email) == needle
            })
            .map(|t| (t.sort_ts, t.row.id.clone()))
            .collect();
        if matching.is_empty() {
            return 0;
        }
        matching.sort_by(|a, b| b.0.cmp(&a.0));
        if keep_latest {
            if matching.len() <= 1 {
                self.status_line = "Only 1 active thread from this sender (kept latest)".into();
                return 0;
            }
            matching.remove(0);
        }
        let count = matching.len();
        self.checked_threads.clear();
        for (_, tid) in matching {
            self.checked_threads.insert(tid);
        }
        if trash {
            self.bulk_trash_checked();
            self.status_line = format!("Swept {count} threads from {needle} to Trash");
        } else {
            self.bulk_archive_checked();
            self.status_line = if keep_latest {
                format!("Kept latest & archived {count} older threads from {needle}")
            } else {
                format!("Swept {count} threads from {needle} to Archive")
            };
        }
        count
    }

    /// Cross-mailbox Attachment Gallery (`Files` view): aggregates every attachment across
    /// all loaded/demo threads sorted newest-first.
    pub fn attachment_gallery(&self) -> Vec<FileGalleryItem> {
        let mut out = Vec::new();
        for t in &self.all_threads {
            if !self.matches_account(t)
                || matches!(t.folder_kind, FolderKind::Trash | FolderKind::Spam)
            {
                continue;
            }
            if let Some(detail) = &t.detail {
                for m in &detail.messages {
                    for att in &m.attachments {
                        out.push(FileGalleryItem {
                            thread_id: t.row.id.clone(),
                            subject: t.row.subject.clone(),
                            sender_name: m.sender_name.clone(),
                            sender_email: m.sender_email.clone(),
                            date: m.date.clone(),
                            sort_ts: t.sort_ts,
                            category: FileCategory::classify(&att.name, &att.mime),
                            name: att.name.clone(),
                            mime: att.mime.clone(),
                            size_bytes: att.size_bytes,
                            account_num: t.account_num,
                            folder_path: t.folder_path.clone(),
                            uid: m.uid,
                        });
                    }
                }
            } else if let Some(w) = self.workers.get(&t.account_num) {
                for (_, path, uid) in &t.members {
                    if let Some(atts) = w.attachments.get(&(path.clone(), *uid)) {
                        for att in atts {
                            out.push(FileGalleryItem {
                                thread_id: t.row.id.clone(),
                                subject: t.row.subject.clone(),
                                sender_name: t.row.sender_name.clone(),
                                sender_email: t.row.sender_email.clone(),
                                date: t.row.timestamp.clone(),
                                sort_ts: t.sort_ts,
                                category: FileCategory::classify(&att.name, &att.mime),
                                name: att.name.clone(),
                                mime: att.mime.clone(),
                                size_bytes: att.size_bytes,
                                account_num: t.account_num,
                                folder_path: path.clone(),
                                uid: *uid,
                            });
                        }
                    }
                }
            }
        }
        out.sort_by(|a, b| b.sort_ts.cmp(&a.sort_ts));
        out
    }

    /// Jump directly from the `Files` attachment gallery to the owning thread in Inbox/All Mail.
    pub fn open_thread_from_gallery(&mut self, thread_id: &str) {
        if let Some(&idx) = self.thread_index.get(thread_id) {
            let fkind = self.all_threads[idx].folder_kind.clone();
            self.active_folder = fkind;
            self.active_split = SplitKind::All;
            self.filter_mode = FilterMode::All;
            self.search_query.clear();
            self.recompute_views();
            self.select_thread(Some(thread_id.to_owned()));
        }
    }

    /// Send an RFC 5546 iMIP Calendar RSVP (`Accept` / `Maybe` / `Decline`) for an invitation
    /// message inside the currently open thread.
    pub fn respond_to_invite(&mut self, msg_idx: usize, rsvp: Rsvp) -> Result<String, String> {
        let Some(detail) = self.active_detail.as_ref() else {
            return Err("No active conversation".into());
        };
        let Some(msg) = detail.messages.get(msg_idx) else {
            return Err("Message not found".into());
        };
        let Some(invite) = msg.invite.clone() else {
            return Err("This message has no calendar invitation".into());
        };
        let tid = detail.thread_id.clone();
        let (acc_num, acc_id) = self
            .thread_index
            .get(&tid)
            .and_then(|&i| self.all_threads.get(i))
            .map(|t| (t.account_num, t.row.account_id.clone()))
            .unwrap_or((1, String::new()));

        let (my_name, my_email) = self
            .accounts
            .iter()
            .find(|a| a.id == acc_id)
            .or_else(|| self.accounts.first())
            .map(|a| (a.label.clone(), a.email.clone()))
            .unwrap_or_else(|| ("Me".into(), "me@localhost".into()));

        let verb = match rsvp {
            Rsvp::Accepted => "Accepted",
            Rsvp::Tentative => "Tentatively accepted",
            Rsvp::Declined => "Declined",
        };
        self.triage.set_rsvp(&invite.key(), rsvp.partstat());
        self.save_triage();

        if !self.demo
            && invite.asks_for_an_answer()
            && let Some(org) = invite.organizer.as_ref()
            && let Some(w) = self.workers.get(&acc_num)
        {
            let reply_ics =
                megamail_core::invite::reply_ics(&invite, &my_name, &my_email, rsvp.partstat());
            let subj = format!("{verb}: {}", invite.summary);
            let body = format!(
                "{my_name} ({my_email}) {verb_lower} \"{}\".",
                invite.summary,
                verb_lower = verb.to_ascii_lowercase()
            );
            let req_id = self.next_send_req_id;
            self.next_send_req_id += 1;
            let out = OutgoingMessage {
                client_message_id: None,
                from_account_id: acc_num,
                from_alias: None,
                to: org.email.clone(),
                cc: String::new(),
                bcc: String::new(),
                reply_to: String::new(),
                subject: subj,
                body,
                html: String::new(),
                attachments: Vec::new(),
                in_reply_to: msg.message_id.clone(),
                references: msg.message_id.clone(),
                draft_origin: None,
                outbox_origin: None,
                sign: false,
                encrypt: false,
                send_at: None,
                calendar: Some(CalendarPart {
                    ics: reply_ics,
                    method: "REPLY".into(),
                }),
            };
            w.send(MailRequest::Send {
                request_id: Some(req_id),
                message: Box::new(out),
                sent_path: w
                    .folder_by_core_kind(CoreFolderKind::Sent)
                    .map(|f| f.path.clone()),
            });
        }

        if let Some(d) = self.active_detail.as_mut()
            && let Some(m) = d.messages.get_mut(msg_idx)
        {
            m.rsvp_status = Some(rsvp);
        }
        self.detail_version = self.detail_version.wrapping_add(1);
        let status = format!("{verb} \"{}\"", invite.summary);
        self.status_line = status.clone();
        Ok(status)
    }

    pub fn discard_agent_draft(&mut self, id: &str) {
        if self.agent_drafts.remove(id) {
            if !cfg!(test) && !self.demo {
                let _ = self.agent_drafts.save();
                self.agent_drafts_mtime = AgentDraftStore::mtime_token();
            }
            self.status_line = "Removed agent review draft".into();
        }
    }

    // --- Multi-Select & Mass Relabel / Bulk Triage Actions ---

    pub fn checked_count(&self) -> usize {
        self.checked_threads.len()
    }

    pub fn is_checked(&self, id: &str) -> bool {
        self.checked_threads.contains(id)
    }

    pub fn toggle_check_thread(&mut self, id: &str) {
        if !self.checked_threads.remove(id) {
            self.checked_threads.insert(id.to_owned());
            self.last_checked_thread = Some(id.to_owned());
        }
        self.list_version = self.list_version.wrapping_add(1);
    }

    pub fn check_range_to(&mut self, id: &str) {
        let Some(anchor) = self.last_checked_thread.as_deref() else {
            self.toggle_check_thread(id);
            return;
        };
        let a = self.visible_threads.iter().position(|t| t.id == anchor);
        let b = self.visible_threads.iter().position(|t| t.id == id);
        if let (Some(i), Some(j)) = (a, b) {
            let (lo, hi) = if i <= j { (i, j) } else { (j, i) };
            for row in &self.visible_threads[lo..=hi] {
                self.checked_threads.insert(row.id.clone());
            }
            self.last_checked_thread = Some(id.to_owned());
            self.list_version = self.list_version.wrapping_add(1);
        } else {
            self.toggle_check_thread(id);
        }
    }

    pub fn select_all_visible(&mut self) {
        if self.visible_threads.is_empty() {
            return;
        }
        let all_selected = self
            .visible_threads
            .iter()
            .all(|t| self.checked_threads.contains(&t.id));
        if all_selected {
            self.clear_checked();
        } else {
            for row in &self.visible_threads {
                self.checked_threads.insert(row.id.clone());
            }
            self.last_checked_thread = self.visible_threads.last().map(|t| t.id.clone());
            self.list_version = self.list_version.wrapping_add(1);
        }
    }

    pub fn select_by_sender(&mut self, sender_email: &str) {
        let norm = normalize_email(sender_email);
        if norm.is_empty() {
            return;
        }
        let mut added = 0usize;
        for row in &self.visible_threads {
            if normalize_email(&row.sender_email) == norm {
                self.checked_threads.insert(row.id.clone());
                added += 1;
            }
        }
        if added > 0 {
            self.status_line = format!("Selected {added} thread(s) from {sender_email}");
            self.list_version = self.list_version.wrapping_add(1);
        }
    }

    pub fn clear_checked(&mut self) {
        if !self.checked_threads.is_empty() || self.last_checked_thread.is_some() {
            self.checked_threads.clear();
            self.last_checked_thread = None;
            self.list_version = self.list_version.wrapping_add(1);
        }
    }

    /// List of move / relabel destination folders (core mailboxes + custom labels).
    pub fn available_move_targets(&self) -> Vec<FolderKind> {
        let mut out = vec![
            FolderKind::Inbox,
            FolderKind::Important,
            FolderKind::Archive,
            FolderKind::Spam,
            FolderKind::Trash,
        ];
        for f in &self.folders {
            if matches!(f.kind, FolderKind::Custom(_)) && !out.contains(&f.kind) {
                out.push(f.kind.clone());
            }
        }
        out
    }

    pub fn move_thread_to(&mut self, tid: &str, dest_kind: FolderKind) {
        self.select_thread(Some(tid.to_owned()));
        let label = format!("Moved to {}", dest_kind.label());
        self.move_selected_to(dest_kind, &label);
    }

    pub fn bulk_move_checked(&mut self, dest_kind: FolderKind) {
        if self.checked_threads.is_empty() {
            return;
        }
        let target_ids: Vec<String> = self
            .all_threads
            .iter()
            .filter(|t| self.checked_threads.contains(&t.row.id))
            .map(|t| t.row.id.clone())
            .collect();
        if target_ids.is_empty() {
            self.clear_checked();
            return;
        }

        // Group IMAP UID MOVE calls per `(account_num, prev_folder_path, dest_path)`.
        let mut imap_batches: HashMap<(u32, String, String), Vec<u32>> = HashMap::new();
        let mut undo_items: Vec<(String, FolderKind, String, String, String, u32, Vec<String>)> =
            Vec::new();
        let mut moved_count = 0usize;

        for tid in target_ids {
            let Some(idx) = self.all_threads.iter().position(|t| t.row.id == tid) else {
                continue;
            };
            let prev_kind = self.all_threads[idx].folder_kind.clone();
            if prev_kind == dest_kind {
                continue;
            }
            let prev_fid = self.all_threads[idx].row.folder_id.clone();
            let prev_path = self.all_threads[idx].folder_path.clone();
            let acc_num = self.all_threads[idx].account_num;
            let uids = thread_uids_in_folder(&self.workers, &self.all_threads[idx]);
            let msg_ids: Vec<String> = if let Some(detail) = &self.all_threads[idx].detail {
                detail
                    .messages
                    .iter()
                    .filter(|m| !m.message_id.is_empty())
                    .map(|m| m.message_id.clone())
                    .collect()
            } else if let Some(w) = self.workers.get(&acc_num) {
                self.all_threads[idx]
                    .members
                    .iter()
                    .filter_map(|(fid, _, uid)| w.messages.get(&(*fid, *uid)))
                    .filter(|m| !m.message_id.is_empty())
                    .map(|m| m.message_id.clone())
                    .collect()
            } else {
                Vec::new()
            };

            let dest_path = if self.demo {
                dest_kind.label().to_ascii_lowercase()
            } else if let Some(w) = self.workers.get(&acc_num) {
                let Some(f) = w.folder_by_store_kind(&dest_kind) else {
                    continue;
                };
                f.path.clone()
            } else {
                continue;
            };

            if !self.demo {
                imap_batches
                    .entry((acc_num, prev_path.clone(), dest_path.clone()))
                    .or_default()
                    .extend(uids);
            }

            self.all_threads[idx].folder_kind = dest_kind.clone();
            self.all_threads[idx].row.folder_id = dest_path.clone();
            self.all_threads[idx].folder_path = dest_path.clone();
            undo_items.push((
                tid,
                prev_kind,
                prev_fid,
                prev_path,
                dest_path,
                acc_num,
                msg_ids,
            ));
            moved_count += 1;
        }

        if !self.demo {
            for ((acc_num, prev_path, dest_path), mut uids) in imap_batches {
                uids.sort_unstable();
                uids.dedup();
                if uids.is_empty() {
                    continue;
                }
                if let Some(w) = self.workers.get(&acc_num) {
                    if uids.len() == 1 {
                        w.send(MailRequest::MoveMessage {
                            path: prev_path,
                            uid: uids[0],
                            dest: dest_path,
                        });
                    } else {
                        w.send(MailRequest::MoveMessages {
                            path: prev_path,
                            uids,
                            dest: dest_path,
                        });
                    }
                }
            }
        }

        self.clear_checked();
        if moved_count == 0 {
            self.status_line = format!("No selected threads could be moved to {}", dest_kind.label());
            return;
        }

        let label = format!("Moved {moved_count} thread(s) to {}", dest_kind.label());
        self.status_line = label.clone();
        self.set_undo(label, UNDO_ACTION_SECS, PendingUndo::BulkMove { items: undo_items });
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

    pub fn bulk_archive_checked(&mut self) {
        self.bulk_move_checked(FolderKind::Archive);
    }

    pub fn bulk_trash_checked(&mut self) {
        self.bulk_move_checked(FolderKind::Trash);
    }

    pub fn bulk_mark_read_checked(&mut self, read: bool) {
        if self.checked_threads.is_empty() {
            return;
        }
        let mut count = 0usize;
        let ids: HashSet<String> = self.checked_threads.clone();
        for t in &mut self.all_threads {
            if !ids.contains(&t.row.id) {
                continue;
            }
            if t.row.unread != !read {
                t.row.unread = !read;
                let uids = thread_uids_in_folder(&self.workers, t);
                if !self.demo
                    && let Some(w) = self.workers.get(&t.account_num)
                {
                    for uid in uids {
                        w.send(MailRequest::SetSeen {
                            path: t.folder_path.clone(),
                            uid,
                            seen: read,
                        });
                    }
                }
            }
            count += 1;
        }
        self.clear_checked();
        self.status_line = if read {
            format!("Marked {count} thread(s) read")
        } else {
            format!("Marked {count} thread(s) unread")
        };
        self.recompute_views();
    }

    pub fn bulk_star_checked(&mut self, starred: bool) {
        if self.checked_threads.is_empty() {
            return;
        }
        let mut count = 0usize;
        let ids: HashSet<String> = self.checked_threads.clone();
        for t in &mut self.all_threads {
            if !ids.contains(&t.row.id) {
                continue;
            }
            if t.row.starred != starred {
                t.row.starred = starred;
                let uids = thread_uids_in_folder(&self.workers, t);
                if !self.demo
                    && let Some(w) = self.workers.get(&t.account_num)
                {
                    for uid in uids {
                        w.send(MailRequest::SetFlagged {
                            path: t.folder_path.clone(),
                            uid,
                            flagged: starred,
                        });
                    }
                }
            }
            count += 1;
        }
        self.clear_checked();
        self.status_line = if starred {
            format!("Starred {count} thread(s)")
        } else {
            format!("Unstarred {count} thread(s)")
        };
        self.recompute_views();
    }

    #[allow(dead_code)]
    pub fn create_label(&mut self, name: String) {
        let trimmed = name.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        if !self.demo {
            let target = self
                .active_account_id
                .as_deref()
                .and_then(|id| id.parse::<u32>().ok())
                .or_else(|| self.workers.keys().copied().next());
            if let Some(acc_id) = target
                && let Some(w) = self.workers.get(&acc_id)
            {
                w.send(MailRequest::CreateFolder {
                    path: trimmed.clone(),
                });
            }
        }
        let kind = FolderKind::Custom(trimmed.clone());
        if !self.folders.iter().any(|f| f.kind == kind) {
            self.folders.push(FolderSummary {
                id: trimmed.clone(),
                kind,
                name: trimmed.clone(),
                unread: 0,
                total: 0,
            });
        }
        self.status_line = format!("Created label \"{trimmed}\"");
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
        let until = snooze_until_ts(preset, unix_now());
        self.snooze_selected_until(until, preset.label().to_owned());
    }

    /// Superhuman-style natural-language snooze (`"next tuesday 9am"`, `"in 2 hours"`, etc.).
    pub fn snooze_selected_natural(&mut self, expr: &str) -> Result<String, String> {
        let (until, nice) = parse_natural_datetime(expr, unix_now())
            .ok_or_else(|| format!("Could not understand date/time {expr:?}"))?;
        self.snooze_selected_until(until, nice.clone());
        Ok(format!("Snoozed until {nice}"))
    }

    fn snooze_selected_until(&mut self, until: i64, label: String) {
        let Some(tid) = self.selected_thread_id.clone() else {
            return;
        };
        let prev = self.triage.snoozed.get(&tid).copied();
        self.triage.set_snooze(&tid, until);
        self.save_triage();
        self.set_undo(
            format!("Snoozed until {label}"),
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

    /// Superhuman-style natural-language "Remind me if no reply" on the selected thread.
    pub fn remind_selected_natural(&mut self, expr: &str) -> Result<String, String> {
        let Some(tid) = self.selected_thread_id.clone() else {
            return Err("No thread selected".into());
        };
        let (at_ts, nice) = parse_natural_datetime(expr, unix_now())
            .ok_or_else(|| format!("Could not understand reminder date {expr:?}"))?;
        self.triage.set_reminder(&tid, at_ts);
        self.save_triage();
        self.recompute_views();
        let msg = format!("Will bump to Inbox if no reply by {nice}");
        self.status_line = msg.clone();
        Ok(msg)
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

        let default_sig = self
            .signatures
            .default_for(&account_id)
            .map(|s| s.id.clone());

        let Some(orig) = reply_to else {
            let default_tpl = self.snippets.default_for(&account_id).cloned();
            let (subject, body, align, font, font_size_px, text_color_hex) = match default_tpl {
                Some(tpl) => (
                    tpl.subject,
                    tpl.body,
                    tpl.align,
                    tpl.font,
                    if tpl.font_size_px == 0 {
                        15
                    } else {
                        tpl.font_size_px
                    },
                    tpl.text_color_hex,
                ),
                None => (
                    String::new(),
                    String::new(),
                    TextAlign::Left,
                    ComposeFont::Sans,
                    15,
                    None,
                ),
            };
            return ComposeDraft {
                id: draft_id,
                account_id,
                to: String::new(),
                cc: String::new(),
                bcc: String::new(),
                subject,
                body,
                html_body: String::new(),
                signature_id: default_sig,
                align,
                font,
                font_size_px,
                text_color_hex,
                mass_recipients: Vec::new(),
                agent_draft_id: None,
                archive_after_send: false,
                attachments: Vec::new(),
                in_reply_to: None,
                send_later: None,
                remind_if_no_reply: false,
                remind_at_ts: None,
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
                html_body: String::new(),
                signature_id: default_sig,
                align: TextAlign::Left,
                font: ComposeFont::Sans,
                font_size_px: 15,
                text_color_hex: None,
                mass_recipients: Vec::new(),
                agent_draft_id: None,
                archive_after_send: false,
                attachments: Vec::new(),
                in_reply_to: None,
                send_later: None,
                remind_if_no_reply: false,
                remind_at_ts: None,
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
            html_body: String::new(),
            align: TextAlign::Left,
            font: ComposeFont::Sans,
            font_size_px: 15,
            text_color_hex: None,
            signature_id: default_sig,
            attachments: Vec::new(),
            in_reply_to,
            send_later: None,
            remind_if_no_reply: false,
            remind_at_ts: None,
            mass_recipients: Vec::new(),
            agent_draft_id: None,
            archive_after_send: false,
        }
    }

    /// Optimistically inserts the outgoing reply into `active_detail` immediately
    /// and queues a 10-second Undo Send timer before committing to SMTP.
    pub fn send_draft(&mut self, draft: ComposeDraft) {
        let should_archive = draft.archive_after_send;
        if !draft.mass_recipients.is_empty() {
            self.flush_pending_send_if_any();
            self.commit_send_now(draft);
            return;
        }
        self.flush_pending_send_if_any();
        let msg_uid = self.next_local_uid;
        self.next_local_uid += 1;

        let now = unix_now();
        for addr in split_addrs(&draft.to) {
            self.known_senders.insert(normalize_email(&addr));
        }

        let target_thread_id = draft.in_reply_to.as_deref().and_then(|irt| {
            self.all_threads.iter().find_map(|t| {
                let matched = if let Some(detail) = &t.detail {
                    detail.messages.iter().any(|m| m.message_id == irt)
                } else {
                    self.workers.get(&t.account_num).is_some_and(|w| {
                        t.members.iter().any(|(fid, _, uid)| {
                            w.messages
                                .get(&(*fid, *uid))
                                .is_some_and(|m| m.message_id == irt)
                        })
                    })
                };
                matched.then(|| t.row.id.clone())
            })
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
                let remind_ts = draft.remind_at_ts.unwrap_or(now + 3 * 86_400);
                self.triage.set_reminder(&tid, remind_ts);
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
            if let Some(detail) = t.detail.as_mut() {
                for m in &mut detail.messages {
                    m.collapsed = true;
                }
                detail.messages.push(out_item);
                t.row.message_count = detail.messages.len();
            } else {
                t.row.message_count = t.members.len() + 1;
            }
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
                let remind_ts = draft.remind_at_ts.unwrap_or(now + 3 * 86_400);
                self.triage.set_reminder(&new_tid, remind_ts);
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
                avatar_path: None,
                date_group: date_group_label(now, now),
                timestamp_secs: now,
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
                avatar_path: None,
            };
            let mut new_st = StoredThread {
                row,
                detail: Some(detail),
                members: Vec::new(),
                collapsed_overrides: HashMap::new(),
                folder_kind: FolderKind::Sent,
                sort_ts: now,
                has_list_hint: false,
                account_num: draft.account_id.parse::<u32>().unwrap_or(1),
                folder_path: "sent".into(),
                is_junk: false,
                sender_lower: String::new(),
                search_haystack: String::new(),
                is_paper_trail: false,
            };
            new_st.compute_indices();
            self.all_threads.insert(0, new_st);
            self.rebuild_thread_index();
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
        if should_archive {
            self.archive_selected();
        }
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
                    if let Some(detail) = t.detail.as_mut() {
                        detail.messages.retain(|m| m.uid != message_uid);
                        if let Some(last) = detail.messages.last_mut() {
                            last.collapsed = false;
                        }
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
            PendingUndo::BulkMove { items } => {
                let count = items.len();
                for (
                    thread_id,
                    previous_folder,
                    previous_folder_id,
                    previous_folder_path,
                    dest_path,
                    account_num,
                    message_ids,
                ) in items
                {
                    if let Some(t) = self.all_threads.iter_mut().find(|t| t.row.id == thread_id) {
                        t.folder_kind = previous_folder.clone();
                        t.row.folder_id = previous_folder_id;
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
                }
                self.status_line = format!("Undid move of {count} thread(s)");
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

    pub fn select_all_subscriptions(&mut self, select: bool) {
        for item in &mut self.subscriptions {
            if !item.unsubscribed {
                item.selected = select;
            }
        }
    }

    /// Mass Unsubscribe 2.0: unsubscribe every checked newsletter AND archive/trash
    /// all matching threads from those senders in a single sweep.
    pub fn unsubscribe_and_cleanup_selected(&mut self, trash: bool) -> String {
        let senders: Vec<String> = self
            .subscriptions
            .iter()
            .filter(|i| i.selected && !i.unsubscribed)
            .map(|i| normalize_email(&i.sender_email))
            .collect();
        let unsub_msg = self.unsubscribe_selected_subscriptions();
        if senders.is_empty() {
            return unsub_msg;
        }
        let sender_set: HashSet<String> = senders.into_iter().collect();
        self.checked_threads.clear();
        for t in &self.all_threads {
            if sender_set.contains(&normalize_email(&t.row.sender_email))
                && t.folder_kind != FolderKind::Trash
                && (trash || t.folder_kind != FolderKind::Archive)
            {
                self.checked_threads.insert(t.row.id.clone());
            }
        }
        let cleaned = self.checked_threads.len();
        if cleaned > 0 {
            if trash {
                self.bulk_trash_checked();
            } else {
                self.bulk_archive_checked();
            }
        }
        let verb = if trash { "trashed" } else { "archived" };
        let summary = format!("{unsub_msg} · {verb} {cleaned} threads");
        self.status_line = summary.clone();
        summary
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
        let changed = self.prefs.reader_mode != m;
        self.prefs.reader_mode = m;
        self.save_prefs();
        if changed && m != ReaderMode::Original {
            self.refresh_active_detail();
        }
    }

    pub fn cycle_reader_mode(&mut self) {
        let next = self.prefs.reader_mode.next();
        self.set_reader_mode(next);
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

    pub fn set_dark_mode(&mut self, dark: Option<bool>) {
        if self.prefs.dark_mode != dark {
            self.prefs.dark_mode = dark;
            self.save_prefs();
        }
    }

    pub fn set_theme_preset(&mut self, preset: ThemePreset) {
        if self.prefs.theme_preset != preset {
            self.prefs.theme_preset = preset;
            self.save_prefs();
        }
    }

    pub fn set_density(&mut self, density: Density) {
        if self.prefs.density != density {
            self.prefs.density = density;
            self.list_version = self.list_version.wrapping_add(1);
            self.save_prefs();
        }
    }

    pub fn set_ui_scale(&mut self, scale: UiScale) {
        if self.prefs.ui_scale != scale {
            self.prefs.ui_scale = scale;
            self.list_version = self.list_version.wrapping_add(1);
            self.save_prefs();
        }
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
        let active_folder = self.active_folder.clone();
        let active_acc = self.active_account_id.clone();
        let mut synced_accounts = 0usize;
        for w in self.workers.values_mut() {
            if let Some(acc) = active_acc.as_deref()
                && w.account_key != acc
            {
                continue;
            }
            w.syncing = true;
            synced_accounts += 1;
            w.send(MailRequest::RefreshUnread);
            let mut requested_paths = HashSet::new();
            if let Some(inbox) = w.folder_by_core_kind(CoreFolderKind::Inbox) {
                requested_paths.insert(inbox.path.clone());
                w.send(MailRequest::LoadMessages {
                    folder_id: inbox.id,
                    path: inbox.path.clone(),
                });
            }
            if active_folder != FolderKind::Inbox
                && let Some(active_f) = w.folder_by_store_kind(&active_folder)
                && requested_paths.insert(active_f.path.clone())
            {
                w.send(MailRequest::LoadMessages {
                    folder_id: active_f.id,
                    path: active_f.path.clone(),
                });
            }
        }
        self.status_line = if synced_accounts == 1 {
            format!("Syncing {}…", active_folder.label())
        } else {
            format!("Syncing {synced_accounts} accounts…")
        };
    }

    pub fn status_line(&self) -> &str {
        &self.status_line
    }
}

fn is_important_folder(f: &CoreFolder) -> bool {
    let p = f.path.trim();
    let n = f.name.trim();
    p.eq_ignore_ascii_case("[Gmail]/Important")
        || p.eq_ignore_ascii_case("[Google Mail]/Important")
        || p.eq_ignore_ascii_case("Important")
        || n.eq_ignore_ascii_case("Important")
}

fn is_all_mail_folder(f: &CoreFolder) -> bool {
    let p = f.path.trim();
    let n = f.name.trim();
    p.eq_ignore_ascii_case("[Gmail]/All Mail")
        || p.eq_ignore_ascii_case("[Google Mail]/All Mail")
        || p.eq_ignore_ascii_case("All Mail")
        || n.eq_ignore_ascii_case("All Mail")
}

fn map_core_folder_kind(kind: CoreFolderKind, name: &str, path: &str) -> FolderKind {
    let p = path.trim();
    let n = name.trim();
    if p.eq_ignore_ascii_case("[Gmail]/Important")
        || p.eq_ignore_ascii_case("[Google Mail]/Important")
        || p.eq_ignore_ascii_case("Important")
        || n.eq_ignore_ascii_case("Important")
    {
        return FolderKind::Important;
    }
    if p.eq_ignore_ascii_case("[Gmail]/All Mail")
        || p.eq_ignore_ascii_case("[Google Mail]/All Mail")
        || p.eq_ignore_ascii_case("All Mail")
        || n.eq_ignore_ascii_case("All Mail")
    {
        return FolderKind::AllMail;
    }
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

fn load_cached_folder_slice(
    cache: &Cache,
    account_id: u32,
    folder_path: &str,
    folder_id: u32,
) -> (Vec<CoreMessage>, HashMap<(String, u32), SenderCheck>) {
    let mut messages = cache.load_messages(account_id, folder_path, folder_id);
    messages.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
    messages.truncate(INITIAL_CACHE_LIMIT);
    let mut checks = HashMap::new();
    for m in &messages {
        if let Some(check) = cache.load_sender_check(account_id, folder_path, m.uid) {
            checks.insert((folder_path.to_owned(), m.uid), check);
        }
    }
    (messages, checks)
}

fn thread_uids_in_folder(workers: &HashMap<u32, WorkerHandle>, t: &StoredThread) -> Vec<u32> {
    let mut uids = Vec::new();
    if let Some(w) = workers.get(&t.account_num) {
        let target_fid = w
            .folders
            .iter()
            .find(|f| f.path == t.folder_path)
            .map(|f| f.id);
        if let Some(detail) = &t.detail {
            for m in &detail.messages {
                let in_folder = match target_fid {
                    Some(fid) => w.messages.contains_key(&(fid, m.uid)),
                    None => false,
                };
                if in_folder && !uids.contains(&m.uid) {
                    uids.push(m.uid);
                }
            }
        } else {
            for (fid, _, uid) in &t.members {
                if Some(*fid) == target_fid && !uids.contains(uid) {
                    uids.push(*uid);
                }
            }
        }
    } else if let Some(detail) = &t.detail {
        for m in &detail.messages {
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
        html: (!draft.html_body.trim().is_empty()).then(|| draft.html_body.clone()),
        text: draft.body.clone(),
        clean_markdown: draft.body.clone(),
        dmarc: DmarcStatus::Pass,
        is_junk: false,
        attachments: Vec::new(),
        unsubscribe_url: None,
        unsubscribe_mailto: None,
        one_click_unsubscribe: false,
        collapsed: false,
        avatar_path: None,
        invite: None,
        rsvp_status: None,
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
    fn auto_load_images_allows_all_senders_and_manual_mode_respects_trust() {
        let mut store = MailStore::new(true);
        store.select_thread(Some("demo-5".into()));
        let email = {
            let detail = store.active_detail().unwrap();
            assert_eq!(detail.dmarc, DmarcStatus::Fail);
            // Default auto_load_images = true allows images for ALL senders (including DMARC fail).
            assert!(detail.images_allowed);
            detail.sender_email.clone()
        };

        // Switching to manual-only blocks untrusted senders until explicitly trusted.
        store.toggle_auto_load_images();
        assert!(!store.active_detail().unwrap().images_allowed);

        store.allow_images_for_sender(&email);
        assert!(store.active_detail().unwrap().images_allowed);
    }

    #[test]
    fn important_and_all_mail_folder_mapping_and_bulk_relabel() {
        assert_eq!(
            map_core_folder_kind(CoreFolderKind::Custom, "Important", "[Gmail]/Important"),
            FolderKind::Important
        );
        assert_eq!(
            map_core_folder_kind(CoreFolderKind::Archive, "All Mail", "[Gmail]/All Mail"),
            FolderKind::AllMail
        );

        let mut store = MailStore::new(true);
        assert!(store.folders().iter().any(|f| f.kind == FolderKind::Important));
        assert!(store.folders().iter().any(|f| f.kind == FolderKind::AllMail));

        // Multi-select + bulk relabel to Important + undo
        store.toggle_check_thread("demo-1");
        store.toggle_check_thread("demo-2");
        assert_eq!(store.checked_count(), 2);
        store.bulk_move_checked(FolderKind::Important);
        assert_eq!(store.checked_count(), 0);
        assert!(store.visible_threads().iter().all(|t| t.id != "demo-1" && t.id != "demo-2"));

        store.select_folder(FolderKind::Important);
        assert_eq!(store.visible_threads().len(), 2);

        // Undo moves both back to Inbox
        store.undo_last();
        store.select_folder(FolderKind::Inbox);
        assert!(store.visible_threads().iter().any(|t| t.id == "demo-1"));
        assert!(store.visible_threads().iter().any(|t| t.id == "demo-2"));

        // Bulk mark read & star
        store.select_all_visible();
        assert!(store.checked_count() >= 5);
        store.bulk_mark_read_checked(true);
        assert!(store.visible_threads().iter().all(|t| !t.unread));
    }

    #[test]
    fn filter_sort_and_date_groups() {
        let mut store = MailStore::new(true);
        assert_eq!(store.filter_mode(), FilterMode::All);
        assert_eq!(store.sort_mode(), SortMode::Newest);

        // Date groups span Today, Yesterday, This Week, and Earlier in demo mode.
        let groups: HashSet<String> = store
            .visible_threads()
            .iter()
            .map(|t| t.date_group.clone())
            .collect();
        assert!(groups.contains("Today"));
        assert!(groups.contains("Yesterday"));
        assert!(groups.contains("This Week"));
        assert!(groups.contains("Earlier"));

        // Filter: Unread
        store.set_filter_mode(FilterMode::Unread);
        assert!(!store.visible_threads().is_empty());
        assert!(store.visible_threads().iter().all(|t| t.unread));

        // Filter: Starred
        store.set_filter_mode(FilterMode::Starred);
        assert!(!store.visible_threads().is_empty());
        assert!(store.visible_threads().iter().all(|t| t.starred));

        // Filter: Attachments
        store.set_filter_mode(FilterMode::Attachments);
        assert!(!store.visible_threads().is_empty());
        assert!(store.visible_threads().iter().all(|t| t.has_attachments));

        // Sort: UnreadFirst puts all unread rows ahead of read rows.
        store.set_filter_mode(FilterMode::All);
        store.set_sort_mode(SortMode::UnreadFirst);
        let mut seen_read = false;
        for row in store.visible_threads() {
            if !row.unread {
                seen_read = true;
            } else {
                assert!(!seen_read, "unread thread appeared after a read thread");
            }
        }
    }

    #[test]
    fn natural_dates_paper_trail_sweep_files_and_rsvp() {
        let now = unix_now();
        for expr in [
            "in 20m",
            "in 2 hours",
            "in 3 days",
            "tomorrow 8am",
            "next tuesday 9am",
            "friday 14:30",
            "next week",
            "weekend",
            "2027-01-15 09:30",
        ] {
            let (ts, nice) = parse_natural_datetime(expr, now).unwrap_or_else(|| {
                panic!("failed to parse natural datetime: {expr}");
            });
            assert!(ts > now, "{expr} -> {ts} ({nice}) should be in the future");
        }

        assert!(is_paper_trail_email("receipts@stripe.com", "Your receipt", ""));
        assert!(is_paper_trail_email("no-reply@shop.io", "Order #4912 has shipped", ""));
        assert!(!is_paper_trail_email("alice@studio.io", "Lunch tomorrow?", "See you at noon"));

        let mut store = MailStore::new(true);

        // Attachment gallery aggregates demo attachments.
        let files = store.attachment_gallery();
        assert!(files.len() >= 4, "expected >= 4 demo attachments, got {}", files.len());
        assert!(files.iter().any(|f| f.category == FileCategory::Pdf));
        assert!(files.iter().any(|f| f.category == FileCategory::Image));

        // Inline Calendar RSVP on demo-1 (message index 2 has demo invite).
        store.select_thread(Some("demo-1".into()));
        let status = store.respond_to_invite(2, Rsvp::Accepted).unwrap();
        assert!(status.contains("Accepted"), "{status}");
        assert_eq!(
            store.active_detail().unwrap().messages[2].rsvp_status,
            Some(Rsvp::Accepted)
        );

        // Group by sender sort mode groups by sender header.
        store.set_sort_mode(SortMode::GroupBySender);
        assert!(store
            .visible_threads()
            .iter()
            .any(|t| t.date_group.contains('@')));

        // Bulk Sender Sweep + Undo.
        let target_sender = store.visible_threads()[0].sender_email.clone();
        let before = store.count_threads_from_sender(&target_sender);
        assert!(before >= 1);
        let swept = store.sweep_sender(&target_sender, false, false);
        assert_eq!(swept, before);
        assert_eq!(store.count_threads_from_sender(&target_sender), 0);
        store.undo_last();
        assert_eq!(store.count_threads_from_sender(&target_sender), before);
    }

    #[test]
    fn perf_5000_threads_search_and_recompute_benchmark() {
        let mut store = MailStore::new(true);
        let now = unix_now();
        let template = store.all_threads[0].clone();
        store.all_threads.clear();
        for i in 0..5_000usize {
            let mut st = template.clone();
            st.row.id = format!("bench-{i}");
            st.row.sender_email = format!("sender{}@domain{}.io", i % 120, i % 15);
            st.row.sender_name = format!("Sender {}", i % 120);
            st.row.subject = if i % 7 == 0 {
                format!("Invoice #{i} — Monthly Receipt")
            } else {
                format!("Project milestone update #{i}")
            };
            st.row.snippet = format!("Checking in on deliverable #{i} for Q4 launch");
            st.row.timestamp_secs = now - (i as i64) * 300;
            st.sort_ts = st.row.timestamp_secs;
            st.row.unread = i % 3 == 0;
            st.detail = None;
            st.compute_indices();
            store.all_threads.push(st);
        }
        store.rebuild_thread_index();

        let t0 = Instant::now();
        store.recompute_views();
        let full_recompute_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = Instant::now();
        store.set_search_query("invoice 490".into());
        let search_ms = t1.elapsed().as_secs_f64() * 1000.0;

        let t2 = Instant::now();
        store.set_search_query(String::new());
        store.set_sort_mode(SortMode::GroupBySender);
        let group_sender_ms = t2.elapsed().as_secs_f64() * 1000.0;

        let t3 = Instant::now();
        let cutoffs = DateGroupCutoffs::from_now(now);
        let mut today_cnt = 0usize;
        for st in &store.all_threads {
            if cutoffs.label(st.row.timestamp_secs) == "Today" {
                today_cnt += 1;
            }
        }
        let date_bucket_us = t3.elapsed().as_secs_f64() * 1_000_000.0;

        eprintln!(
            "PERF(5000 threads): recompute_views={full_recompute_ms:.2}ms | search={search_ms:.2}ms | group_by_sender={group_sender_ms:.2}ms | 5000x date_cutoffs={date_bucket_us:.1}us (today={today_cnt})"
        );
        assert!(!store.visible_threads().is_empty());
        assert!(today_cnt > 0);
    }
}
