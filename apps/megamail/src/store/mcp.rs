//! `megamail mcp`: a Model Context Protocol server over stdio (2025-06-18).
//!
//! Reads MegaMail's configured accounts directly through `megamail_core` with
//! zero Thunderbird dependencies. Logs go to stderr only; stdout carries
//! newline-delimited JSON-RPC 2.0 responses.

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use megamail_core::config::{self, AccountConfig};
use megamail_core::models::{DraftOrigin, Folder, FolderKind, Message};
use megamail_core::worker::{self, MailRequest, OutgoingMessage, SendOutcome, WorkerEvent};
use serde_json::{Value, json};

use crate::store::agent_drafts::{AgentDraft, AgentDraftStore};
use crate::store::signatures::{
    ComposeFont, EmailSignature, RichComposeOptions, SignatureStore, TextAlign, apply_merge_vars,
    compose_body_to_plain, compose_rich_to_html, parse_mass_recipients,
};
use crate::store::triage::readable_text;

const PROTOCOL_VERSION: &str = "2025-06-18";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(45);
const OP_TIMEOUT: Duration = Duration::from_secs(60);
const SYNC_GRACE: Duration = Duration::from_secs(12);
const BODY_LIMIT: usize = 60_000;

type WorkerTx = tokio::sync::mpsc::UnboundedSender<MailRequest>;

struct Mailbox {
    id: u32,
    config: AccountConfig,
    tx: Option<WorkerTx>,
    rx: Option<Receiver<WorkerEvent>>,
    folders: Vec<Folder>,
    messages: HashMap<(String, u32), Message>,
    last_error: Option<String>,
}

impl Mailbox {
    fn label(&self) -> String {
        format!("{} <{}>", self.config.name, self.config.email)
    }

    fn connect(&mut self) -> Result<(), String> {
        if self.tx.is_some() && !self.folders.is_empty() {
            return Ok(());
        }
        if self.tx.is_none() {
            let (event_tx, event_rx) = channel();
            let tx = worker::spawn(self.id, Some(self.config.clone()), move |event| {
                let _ = event_tx.send(event);
            });
            self.tx = Some(tx);
            self.rx = Some(event_rx);
        }
        self.wait(CONNECT_TIMEOUT, |_, mb| {
            (!mb.folders.is_empty()).then_some(())
        })
        .map_err(|e| format!("{}: could not load folders ({e})", self.config.email))
    }

    fn send(&self, request: MailRequest) -> Result<(), String> {
        self.tx
            .as_ref()
            .ok_or("account is not connected")?
            .send(request)
            .map_err(|_| "the mail worker stopped".to_owned())
    }

    fn wait<T>(
        &mut self,
        timeout: Duration,
        mut pick: impl FnMut(&WorkerEvent, &Mailbox) -> Option<T>,
    ) -> Result<T, String> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(self
                    .last_error
                    .clone()
                    .unwrap_or_else(|| "timed out waiting for the mail server".into()));
            }
            let event = match self.rx.as_ref().ok_or("not connected")?.recv_timeout(left) {
                Ok(event) => event,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Err("the mail worker stopped".into()),
            };
            self.observe(&event);
            if let Some(value) = pick(&event, self) {
                return Ok(value);
            }
        }
    }

    fn observe(&mut self, event: &WorkerEvent) {
        match event {
            WorkerEvent::Folders(folders) if !folders.is_empty() => self.folders = folders.clone(),
            WorkerEvent::Messages { messages, .. }
            | WorkerEvent::MessagesAppend { messages, .. } => {
                for m in messages {
                    if let Some(path) = self.folder_path(m.folder_id) {
                        self.messages.insert((path, m.uid), m.clone());
                    }
                }
            }
            WorkerEvent::Error { text, .. } => {
                tracing::warn!(account = %self.config.email, "{text}");
                self.last_error = Some(text.clone());
            }
            _ => {}
        }
    }

    fn folder_path(&self, id: u32) -> Option<String> {
        self.folders
            .iter()
            .find(|f| f.id == id)
            .map(|f| f.path.clone())
    }

    fn folder(&self, name: &str) -> Result<Folder, String> {
        let lower = name.to_lowercase();
        let by_kind = match lower.as_str() {
            "inbox" => Some(FolderKind::Inbox),
            "sent" => Some(FolderKind::Sent),
            "drafts" | "draft" => Some(FolderKind::Drafts),
            "archive" | "all mail" => Some(FolderKind::Archive),
            "trash" | "deleted" | "bin" => Some(FolderKind::Trash),
            "spam" | "junk" => Some(FolderKind::Junk),
            "starred" => Some(FolderKind::Starred),
            _ => None,
        };
        self.folders
            .iter()
            .find(|f| f.path == name)
            .or_else(|| by_kind.and_then(|k| self.folders.iter().find(|f| f.kind == k)))
            .or_else(|| {
                self.folders
                    .iter()
                    .find(|f| f.name.to_lowercase() == lower || f.path.to_lowercase() == lower)
            })
            .cloned()
            .ok_or_else(|| format!("no folder named {name:?} in {}", self.config.email))
    }

    fn kind(&self, kind: FolderKind) -> Option<Folder> {
        self.folders.iter().find(|f| f.kind == kind).cloned()
    }

    fn list(&mut self, folder: &Folder) -> Result<Vec<Message>, String> {
        self.connect()?;
        self.last_error = None;
        self.send(MailRequest::LoadMessages {
            folder_id: folder.id,
            path: folder.path.clone(),
        })?;
        let id = folder.id;
        let first = self.wait(OP_TIMEOUT, |e, _| match e {
            WorkerEvent::Messages {
                folder_id,
                messages,
            } if *folder_id == id => Some(messages.clone()),
            _ => None,
        })?;
        let mut got = Some(first);
        let _ = self.wait(SYNC_GRACE, |e, _| match e {
            WorkerEvent::FolderSynced { folder_id } if *folder_id == id => Some(()),
            WorkerEvent::Messages {
                folder_id,
                messages,
            } if *folder_id == id => {
                got.replace(messages.clone());
                None
            }
            _ => None,
        });
        let mut list = got.unwrap_or_default();
        list.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        Ok(list)
    }

    fn message(&mut self, folder: &Folder, uid: u32) -> Result<Message, String> {
        if let Some(m) = self.messages.get(&(folder.path.clone(), uid)) {
            return Ok(m.clone());
        }
        self.list(folder)?;
        self.messages
            .get(&(folder.path.clone(), uid))
            .cloned()
            .ok_or_else(|| format!("no message with uid {uid} in {}", folder.path))
    }

    fn body(&mut self, folder: &Folder, uid: u32) -> Result<(Message, String), String> {
        let message = self.message(folder, uid)?;
        let mid = message.id;
        self.send(MailRequest::LoadBody {
            message_id: mid,
            path: folder.path.clone(),
            uid,
        })?;
        let body = self.wait(OP_TIMEOUT, |e, _| match e {
            WorkerEvent::Body {
                message_id, body, ..
            } if *message_id == mid => Some(Ok(body.clone())),
            WorkerEvent::Gone { message_id, .. } if *message_id == mid => {
                Some(Err("the message is gone from the server".to_owned()))
            }
            _ => None,
        })??;
        Ok((message, html_to_text(&body)))
    }

    fn mutate(&mut self, request: MailRequest, path: &str, uids: Vec<u32>) -> Result<(), String> {
        self.connect()?;
        self.last_error = None;
        self.send(request)?;
        self.send(MailRequest::Settle {
            path: path.to_owned(),
            uids,
        })?;
        let p = path.to_owned();
        self.wait(OP_TIMEOUT, |e, _| {
            matches!(e, WorkerEvent::MovesSettled { path, .. } if *path == p).then_some(())
        })?;
        match self.last_error.take() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn send_mail(&mut self, mut message: OutgoingMessage) -> Result<&'static str, String> {
        self.connect()?;
        self.last_error = None;
        message.from_account_id = self.id;
        let request_id = next_request_id();
        let sent_path = self.kind(FolderKind::Sent).map(|f| f.path);
        self.send(MailRequest::Send {
            message: Box::new(message),
            sent_path,
            request_id: Some(request_id),
        })?;
        self.wait(OP_TIMEOUT * 2, |e, _| match e {
            WorkerEvent::SendFinished {
                request_id: r,
                outcome,
            } if *r == request_id => Some(match outcome {
                SendOutcome::Sent => Ok("sent"),
                SendOutcome::Queued => Ok("queued in the Outbox (scheduled or will retry)"),
                SendOutcome::Failed => Err(()),
            }),
            WorkerEvent::SendUnknown { request_id: r, .. } if *r == request_id => {
                Some(Ok("handed to the server; delivery unconfirmed"))
            }
            _ => None,
        })?
        .map_err(|_| {
            self.last_error
                .clone()
                .unwrap_or_else(|| "send failed".into())
        })
    }

    fn save_draft(&mut self, mut message: OutgoingMessage) -> Result<(), String> {
        self.connect()?;
        self.last_error = None;
        message.from_account_id = self.id;
        let drafts = self
            .kind(FolderKind::Drafts)
            .ok_or("this account has no Drafts folder")?;
        self.send(MailRequest::SaveDraft {
            message: Box::new(message),
            folder_id: drafts.id,
            path: drafts.path,
            autosave: None,
            template: false,
        })?;
        self.wait(OP_TIMEOUT, |e, mb| match e {
            WorkerEvent::DraftSaved { .. } => Some(Ok(())),
            WorkerEvent::Error { .. } => Some(Err(mb.last_error.clone().unwrap_or_default())),
            _ => None,
        })?
    }
}

fn next_request_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    0x4d43_5000_0000_0000 | NEXT.fetch_add(1, Ordering::Relaxed)
}

fn blank_message() -> OutgoingMessage {
    OutgoingMessage {
        client_message_id: None,
        from_account_id: 0,
        from_alias: None,
        to: String::new(),
        cc: String::new(),
        bcc: String::new(),
        reply_to: String::new(),
        subject: String::new(),
        body: String::new(),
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
    }
}

fn html_to_text(body: &str) -> String {
    truncate(readable_text(body))
}

fn truncate(mut text: String) -> String {
    if text.len() > BODY_LIMIT {
        let mut cut = BODY_LIMIT;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str("\n…[truncated]");
    }
    text
}

fn summary(account: &Mailbox, folder: &str, m: &Message) -> Value {
    json!({
        "account": account.config.email,
        "folder": folder,
        "uid": m.uid,
        "from": if m.from_name.is_empty() {
            m.from_addr.clone()
        } else {
            format!("{} <{}>", m.from_name, m.from_addr)
        },
        "to": m.to,
        "subject": m.subject,
        "date": m.date,
        "timestamp": m.timestamp,
        "unread": m.unread,
        "starred": m.starred,
        "attachments": m.has_attachment,
        "preview": m.preview,
    })
}

struct Server {
    accounts: Vec<Mailbox>,
    read_only: bool,
}

impl Server {
    fn account(&mut self, key: Option<&str>) -> Result<&mut Mailbox, String> {
        let key = match key {
            Some(k) if !k.trim().is_empty() => k.trim().to_lowercase(),
            _ if self.accounts.len() == 1 => return Ok(&mut self.accounts[0]),
            _ => {
                return Err(format!(
                    "several accounts are configured; pass \"account\" (one of: {})",
                    self.emails()
                ));
            }
        };
        let emails = self.emails();
        self.accounts
            .iter_mut()
            .find(|a| {
                a.config.email.to_lowercase() == key
                    || a.config.name.to_lowercase() == key
                    || a.id.to_string() == key
            })
            .ok_or_else(|| format!("unknown account {key:?}; known: {emails}"))
    }

    fn emails(&self) -> String {
        self.accounts
            .iter()
            .map(|a| a.config.email.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn tools(&self) -> Value {
        let s = |t: &str| json!({ "type": "string", "description": t });
        let account = s("Account email or name. Optional when only one account is configured.");
        let folder = s(
            "Folder path or role: inbox, sent, drafts, archive, trash, spam, or a path from list_folders. Default inbox.",
        );
        let uid = json!({ "type": "integer", "description": "Message UID from a listing." });
        let mut tools = vec![
            json!({ "name": "list_accounts", "description": "List the mail accounts MegaMail has configured.",
                "inputSchema": { "type": "object", "properties": {} },
                "annotations": { "readOnlyHint": true } }),
            json!({ "name": "list_folders", "description": "List an account's folders with unread counts.",
                "inputSchema": { "type": "object", "properties": { "account": account } },
                "annotations": { "readOnlyHint": true } }),
            json!({ "name": "list_messages", "description": "Newest messages in a folder. Omit account to get a unified view across every account.",
                "inputSchema": { "type": "object", "properties": {
                    "account": account, "folder": folder,
                    "limit": { "type": "integer", "description": "Max results, default 25, max 200." },
                    "unread_only": { "type": "boolean" } } },
                "annotations": { "readOnlyHint": true } }),
            json!({ "name": "search_messages", "description": "Find messages whose sender, recipients, subject or preview contain every word of the query (case-insensitive).",
                "inputSchema": { "type": "object", "required": ["query"], "properties": {
                    "query": s("Words to match, e.g. 'invoice march'. Prefix with from: to match only the sender."),
                    "account": account, "folder": folder,
                    "limit": { "type": "integer" } } },
                "annotations": { "readOnlyHint": true } }),
            json!({ "name": "read_message", "description": "Full message: headers and plain-text body.",
                "inputSchema": { "type": "object", "required": ["uid"], "properties": { "account": account, "folder": folder, "uid": uid } },
                "annotations": { "readOnlyHint": true } }),
            json!({ "name": "list_signatures", "description": "List the user's saved reusable HTML email signatures (with id, name, style, full_name, role, company, website) so you can attach or swap them in drafts and sends.",
                "inputSchema": { "type": "object", "properties": {} },
                "annotations": { "readOnlyHint": true } }),
            json!({ "name": "list_agent_drafts", "description": "List review drafts currently staged in MegaMail's Agent Drafts review queue.",
                "inputSchema": { "type": "object", "properties": {} },
                "annotations": { "readOnlyHint": true } }),
        ];
        if !self.read_only {
            let align = json!({ "type": "string", "enum": ["left", "center", "right", "justify"], "description": "Optional paragraph alignment for the HTML body (default left)." });
            let font = json!({ "type": "string", "enum": ["sans", "serif", "mono"], "description": "Optional typography family (default sans)." });
            let font_size_px = json!({ "type": "integer", "description": "Optional font size in px (11..24, default 15)." });
            let signature_id =
                s("Optional signature ID from list_signatures (pass 'none' for no signature).");
            let compose = json!({
                "account": account,
                "to": s("Comma-separated recipients."),
                "cc": s("Comma-separated."),
                "bcc": s("Comma-separated."),
                "subject": s("Subject line."),
                "body": s("Rich Markdown/plain body (supports **bold**, *italic*, __underline__, [btn: Label](url), lists)."),
                "align": align,
                "font": font,
                "font_size_px": font_size_px,
                "signature_id": signature_id,
                "send_at": { "type": "integer", "description": "Optional unix time to send later." }
            });
            tools.extend([
                json!({ "name": "stage_draft_for_review", "description": "Stage a rich HTML email (or individualized mass mail-merge campaign) directly into MegaMail's live Agent Drafts review queue so the user sees it immediately in the desktop Composer, can tweak formatting/signatures/alignment, and click Send.",
                    "inputSchema": { "type": "object", "required": ["subject", "body"], "properties": {
                        "account": account,
                        "to": s("Comma-separated recipients (single/standard email)."),
                        "cc": s("Comma-separated Cc."),
                        "bcc": s("Comma-separated Bcc."),
                        "subject": s("Subject line (supports {{first_name}}, {{name}}, {{email}} in mass mode)."),
                        "body": s("Rich Markdown body (supports **bold**, *italic*, __underline__, [btn: Label](url), lists, {{first_name}})."),
                        "align": align,
                        "font": font,
                        "font_size_px": font_size_px,
                        "signature_id": signature_id,
                        "mass_recipients": s("Optional newline/CSV list of recipients for individualized 1:1 mail-merge ('alice@co.com, Alice' or 'Alice <alice@co.com>')."),
                        "note": s("Short explanation shown to the user above the staged draft."),
                        "save_imap_draft": { "type": "boolean", "description": "Also save a copy to the account's IMAP Drafts folder (single-email only)." } } },
                    "annotations": { "destructiveHint": false, "openWorldHint": false } }),
                json!({ "name": "send_mass_email", "description": "Create or send an individualized 1:1 mail-merge campaign (zero BCC leak) with {{first_name}} / {{name}} / {{email}} variables and rich HTML + signature. Defaults to stage_for_review=true so the user inspects it in MegaMail first; pass stage_for_review=false to send immediately via SMTP.",
                    "inputSchema": { "type": "object", "required": ["recipients", "subject", "body"], "properties": {
                        "account": account,
                        "recipients": s("Newline or CSV list: 'alice@example.com, Alice Chen' or 'Alice Chen <alice@example.com>'."),
                        "subject": s("Subject template (supports {{first_name}}, {{name}}, {{email}})."),
                        "body": s("Rich Markdown body template (supports {{first_name}}, {{name}}, {{email}}, [btn: Label](url))."),
                        "align": align,
                        "font": font,
                        "font_size_px": font_size_px,
                        "signature_id": signature_id,
                        "note": s("Optional note shown in MegaMail when staged for review."),
                        "stage_for_review": { "type": "boolean", "description": "Default true: stage into MegaMail Agent Drafts for user review instead of immediate SMTP delivery." } } },
                    "annotations": { "destructiveHint": false, "openWorldHint": true } }),
                json!({ "name": "send_message", "description": "Send a new multipart HTML+text email from an account. Delivered immediately unless send_at is set.",
                    "inputSchema": { "type": "object", "required": ["to", "subject", "body"], "properties": compose },
                    "annotations": { "destructiveHint": false, "openWorldHint": true } }),
                json!({ "name": "reply", "description": "Reply (or reply-all) to a message, threaded correctly, quoting the original.",
                    "inputSchema": { "type": "object", "required": ["uid", "body"], "properties": {
                        "account": account, "folder": folder, "uid": uid, "body": s("Your reply text."),
                        "reply_all": { "type": "boolean" },
                        "draft": { "type": "boolean", "description": "Save to Drafts instead of sending." } } },
                    "annotations": { "openWorldHint": true } }),
                json!({ "name": "forward", "description": "Forward a message with an optional note.",
                    "inputSchema": { "type": "object", "required": ["uid", "to"], "properties": {
                        "account": account, "folder": folder, "uid": uid, "to": s("Recipients."), "body": s("Note above the forwarded message."),
                        "draft": { "type": "boolean" } } },
                    "annotations": { "openWorldHint": true } }),
                json!({ "name": "save_draft", "description": "Create an IMAP draft with rich HTML + optional signature, or replace an existing draft when draft_uid is given.",
                    "inputSchema": { "type": "object", "properties": {
                        "account": account, "to": s("Recipients."), "cc": s("Cc."), "bcc": s("Bcc."), "subject": s("Subject."), "body": s("Body."),
                        "align": align, "font": font, "font_size_px": font_size_px, "signature_id": signature_id,
                        "draft_uid": { "type": "integer", "description": "UID of a draft in the Drafts folder to replace." } } } }),
                json!({ "name": "update_messages", "description": "Mark read/unread, star/unstar, archive, trash, mark spam, or move/categorize messages.",
                    "inputSchema": { "type": "object", "required": ["uids", "action"], "properties": {
                        "account": account, "folder": folder,
                        "uids": { "type": "array", "items": { "type": "integer" } },
                        "action": { "type": "string", "enum": ["read", "unread", "star", "unstar", "archive", "trash", "spam", "move"] },
                        "destination": s("Folder for action=move.") } },
                    "annotations": { "destructiveHint": true } }),
            ]);
        }
        json!({ "tools": tools })
    }

    fn call(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        let str_arg = |k: &str| args.get(k).and_then(Value::as_str).map(str::to_owned);
        let account_key = str_arg("account");
        let folder_name = str_arg("folder").unwrap_or_else(|| "inbox".into());
        let uid = || {
            args.get("uid")
                .and_then(Value::as_u64)
                .map(|u| u as u32)
                .ok_or("uid is required")
        };
        let writes = [
            "send_message",
            "stage_draft_for_review",
            "send_mass_email",
            "reply",
            "forward",
            "save_draft",
            "update_messages",
        ];
        if self.read_only && writes.contains(&name) {
            return Err("MegaMail MCP is running read-only".into());
        }
        match name {
            "list_signatures" => {
                let sig_store = load_signatures_for_accounts(&self.accounts);
                Ok(json!({
                    "signatures": sig_store.signatures.iter().map(|sig| json!({
                        "id": sig.id,
                        "name": sig.name,
                        "style": sig.style,
                        "full_name": sig.full_name,
                        "role": sig.role,
                        "company": sig.company,
                        "website": sig.website,
                        "tagline": sig.tagline,
                        "accent_hex": sig.accent_hex,
                    })).collect::<Vec<_>>(),
                    "default_for_account": sig_store.default_for_account,
                }))
            }
            "list_agent_drafts" => {
                let store = AgentDraftStore::load();
                Ok(json!({
                    "count": store.drafts.len(),
                    "drafts": store.drafts.iter().map(|d| json!({
                        "id": d.id,
                        "account": d.account,
                        "to": d.to,
                        "subject": d.subject,
                        "align": d.align,
                        "font": d.font,
                        "signature_id": d.signature_id,
                        "mass_recipient_count": d.mass_recipients.len(),
                        "note": d.note,
                        "created_at": d.created_at,
                    })).collect::<Vec<_>>(),
                }))
            }
            "stage_draft_for_review" => {
                let subject = str_arg("subject").unwrap_or_default();
                let body = str_arg("body").unwrap_or_default();
                let to = str_arg("to").unwrap_or_default();
                let cc = str_arg("cc").unwrap_or_default();
                let bcc = str_arg("bcc").unwrap_or_default();
                let note = str_arg("note").unwrap_or_default();
                let opts = rich_options_from_args(args);
                let mass_raw = str_arg("mass_recipients").unwrap_or_default();
                let mass_recipients = parse_mass_recipients(&mass_raw);

                let account_email = if let Some(key) = account_key.as_deref() {
                    self.account(Some(key))?.config.email.clone()
                } else {
                    self.accounts
                        .first()
                        .map(|a| a.config.email.clone())
                        .unwrap_or_default()
                };
                let sig_store = load_signatures_for_accounts(&self.accounts);
                let sig = resolve_signature(
                    &sig_store,
                    args.get("signature_id").and_then(Value::as_str),
                    &account_email,
                );
                let signature_id = sig.map(|s| s.id.clone());

                let draft = AgentDraft {
                    id: new_agent_draft_id(),
                    account: account_email.clone(),
                    to: to.clone(),
                    cc: cc.clone(),
                    bcc: bcc.clone(),
                    subject: subject.clone(),
                    body: body.clone(),
                    align: opts.align,
                    font: opts.font,
                    font_size_px: opts.font_size_px,
                    text_color_hex: opts.text_color_hex.clone(),
                    signature_id: signature_id.clone(),
                    attachments: Vec::new(),
                    mass_recipients: mass_recipients.clone(),
                    note: if note.is_empty() {
                        if mass_recipients.is_empty() {
                            "Staged by AI agent for your review in MegaMail".into()
                        } else {
                            format!(
                                "Staged mass mail-merge campaign ({} recipients) for review",
                                mass_recipients.len()
                            )
                        }
                    } else {
                        note
                    },
                    created_at: unix_now(),
                };
                let draft_id = draft.id.clone();
                let mut queue = AgentDraftStore::load();
                queue.stage(draft);
                queue.save()?;

                let save_imap = args
                    .get("save_imap_draft")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let mut imap_saved = false;
                if save_imap && mass_recipients.is_empty() && !self.accounts.is_empty() {
                    if let Ok(mb) = self.account(account_key.as_deref()) {
                        if mb.connect().is_ok() {
                            let mut out = blank_message();
                            out.to = to;
                            out.cc = cc;
                            out.bcc = bcc;
                            out.subject = subject;
                            out.body = compose_body_to_plain(&body, sig);
                            out.html = compose_rich_to_html(&body, &opts, sig);
                            if mb.save_draft(out).is_ok() {
                                imap_saved = true;
                            }
                        }
                    }
                }

                Ok(json!({
                    "status": "staged_for_review",
                    "draft_id": draft_id,
                    "account": account_email,
                    "signature_id": signature_id,
                    "mass_recipient_count": mass_recipients.len(),
                    "imap_draft_saved": imap_saved,
                    "queue_path": AgentDraftStore::file_path().display().to_string(),
                }))
            }
            "send_mass_email" => {
                let recipients_raw = str_arg("recipients").ok_or("recipients is required")?;
                let recipients = parse_mass_recipients(&recipients_raw);
                if recipients.is_empty() {
                    return Err("no valid recipient email addresses found in recipients".into());
                }
                let subject_tpl = str_arg("subject").ok_or("subject is required")?;
                let body_tpl = str_arg("body").ok_or("body is required")?;
                let opts = rich_options_from_args(args);
                let stage_for_review = args
                    .get("stage_for_review")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let sig_store = load_signatures_for_accounts(&self.accounts);

                if stage_for_review {
                    let account_email = if let Some(key) = account_key.as_deref() {
                        self.account(Some(key))?.config.email.clone()
                    } else {
                        self.accounts
                            .first()
                            .map(|a| a.config.email.clone())
                            .unwrap_or_default()
                    };
                    let sig = resolve_signature(
                        &sig_store,
                        args.get("signature_id").and_then(Value::as_str),
                        &account_email,
                    );
                    let draft = AgentDraft {
                        id: new_agent_draft_id(),
                        account: account_email.clone(),
                        subject: subject_tpl,
                        body: body_tpl,
                        align: opts.align,
                        font: opts.font,
                        font_size_px: opts.font_size_px,
                        text_color_hex: opts.text_color_hex,
                        signature_id: sig.map(|s| s.id.clone()),
                        mass_recipients: recipients.clone(),
                        note: str_arg("note").unwrap_or_else(|| {
                            format!(
                                "Individualized mass campaign ({} recipients) staged for your review",
                                recipients.len()
                            )
                        }),
                        created_at: unix_now(),
                        ..Default::default()
                    };
                    let draft_id = draft.id.clone();
                    let mut queue = AgentDraftStore::load();
                    queue.stage(draft);
                    queue.save()?;
                    return Ok(json!({
                        "status": "staged_for_review",
                        "draft_id": draft_id,
                        "account": account_email,
                        "recipient_count": recipients.len(),
                        "preview_first": recipients.first().map(|r| &r.email),
                    }));
                }

                let mb = self.account(account_key.as_deref())?;
                mb.connect()?;
                let acct_email = mb.config.email.clone();
                let sig = resolve_signature(
                    &sig_store,
                    args.get("signature_id").and_then(Value::as_str),
                    &acct_email,
                )
                .cloned();
                let mut sent = Vec::new();
                let mut failed = Vec::new();
                for r in &recipients {
                    let merged_subj = apply_merge_vars(&subject_tpl, r);
                    let merged_body = apply_merge_vars(&body_tpl, r);
                    let mut out = blank_message();
                    out.to = r.email.clone();
                    out.subject = merged_subj;
                    out.body = compose_body_to_plain(&merged_body, sig.as_ref());
                    out.html = compose_rich_to_html(&merged_body, &opts, sig.as_ref());
                    match mb.send_mail(out) {
                        Ok(_) => sent.push(r.email.clone()),
                        Err(err) => failed.push(json!({ "email": r.email, "error": err })),
                    }
                }
                Ok(json!({
                    "status": if failed.is_empty() { "sent" } else { "partial" },
                    "from": acct_email,
                    "sent_count": sent.len(),
                    "failed_count": failed.len(),
                    "sent": sent,
                    "failed": failed,
                }))
            }
            "list_accounts" => {
                Ok(json!(self
                .accounts
                .iter()
                .map(|a| json!({
                    "id": a.id,
                    "name": a.config.name,
                    "email": a.config.email,
                    "aliases": a.config.aliases.iter().map(|x| x.address()).collect::<Vec<_>>(),
                }))
                .collect::<Vec<_>>()))
            }
            "list_folders" => {
                let mb = self.account(account_key.as_deref())?;
                mb.connect()?;
                Ok(json!(
                    mb.folders
                        .iter()
                        .map(|f| json!({
                            "path": f.path,
                            "name": f.name,
                            "role": format!("{:?}", f.kind).to_lowercase(),
                            "unread": f.unread,
                        }))
                        .collect::<Vec<_>>()
                ))
            }
            "list_messages" | "search_messages" => {
                let limit = args
                    .get("limit")
                    .and_then(Value::as_u64)
                    .unwrap_or(25)
                    .clamp(1, 200) as usize;
                let unread_only = args
                    .get("unread_only")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let query = str_arg("query").unwrap_or_default().to_lowercase();
                let (from_only, query) = match query.strip_prefix("from:") {
                    Some(q) => (true, q.trim().to_owned()),
                    None => (false, query),
                };
                let words: Vec<&str> = query.split_whitespace().collect();
                let indices: Vec<usize> = match account_key.as_deref() {
                    Some(k) if !k.trim().is_empty() => {
                        let id = self.account(Some(k))?.id;
                        vec![self.accounts.iter().position(|a| a.id == id).unwrap_or(0)]
                    }
                    _ => (0..self.accounts.len()).collect(),
                };
                let mut rows: Vec<(i64, Value)> = Vec::new();
                let mut problems = Vec::new();
                for i in indices {
                    let mb = &mut self.accounts[i];
                    let result = mb
                        .connect()
                        .and_then(|_| mb.folder(&folder_name))
                        .and_then(|f| mb.list(&f).map(|l| (f, l)));
                    match result {
                        Ok((folder, list)) => {
                            for m in list {
                                if unread_only && !m.unread {
                                    continue;
                                }
                                let hay = if from_only {
                                    format!("{} {}", m.from_name, m.from_addr).to_lowercase()
                                } else {
                                    format!(
                                        "{} {} {} {} {} {}",
                                        m.from_name, m.from_addr, m.to, m.cc, m.subject, m.preview
                                    )
                                    .to_lowercase()
                                };
                                if words.iter().all(|w| hay.contains(w)) {
                                    rows.push((m.timestamp, summary(mb, &folder.path, &m)));
                                }
                            }
                        }
                        Err(e) => problems.push(format!("{}: {e}", mb.label())),
                    }
                }
                rows.sort_by(|a, b| b.0.cmp(&a.0));
                let total = rows.len();
                let messages: Vec<Value> = rows.into_iter().take(limit).map(|r| r.1).collect();
                Ok(json!({ "total_matches": total, "messages": messages, "errors": problems }))
            }
            "read_message" => {
                let uid = uid()?;
                let mb = self.account(account_key.as_deref())?;
                mb.connect()?;
                let folder = mb.folder(&folder_name)?;
                let (m, body) = mb.body(&folder, uid)?;
                let mut value = summary(mb, &folder.path, &m);
                value["cc"] = json!(m.cc);
                value["reply_to"] = json!(m.reply_to);
                value["message_id"] = json!(m.message_id);
                value["body"] = json!(body);
                if m.unread {
                    let _ = mb.mutate(
                        MailRequest::SetSeen {
                            path: folder.path.clone(),
                            uid,
                            seen: true,
                        },
                        &folder.path,
                        vec![uid],
                    );
                }
                Ok(value)
            }
            "send_message" | "save_draft" => {
                let sig_store = load_signatures_for_accounts(&self.accounts);
                let opts = rich_options_from_args(args);
                let sig_arg = args.get("signature_id").and_then(Value::as_str);
                let mb = self.account(account_key.as_deref())?;
                mb.connect()?;
                let acct_email = mb.config.email.clone();
                let sig = resolve_signature(&sig_store, sig_arg, &acct_email);
                let raw_body = str_arg("body").unwrap_or_default();
                let mut out = blank_message();
                out.to = str_arg("to").unwrap_or_default();
                out.cc = str_arg("cc").unwrap_or_default();
                out.bcc = str_arg("bcc").unwrap_or_default();
                out.subject = str_arg("subject").unwrap_or_default();
                out.body = compose_body_to_plain(&raw_body, sig);
                out.html = compose_rich_to_html(&raw_body, &opts, sig);
                out.send_at = args.get("send_at").and_then(Value::as_i64);
                if name == "send_message" {
                    if out.to.trim().is_empty() {
                        return Err("to is required".into());
                    }
                    let combined = format!("{},{},{}", out.to, out.cc, out.bcc)
                        .trim_matches(',')
                        .replace(",,", ",");
                    if let Some(bad) = worker::invalid_recipient(&combined) {
                        return Err(format!("invalid recipient: {bad}"));
                    }
                    let status = mb.send_mail(out)?;
                    return Ok(json!({ "status": status, "from": mb.config.email }));
                }
                if let Some(draft_uid) = args.get("draft_uid").and_then(Value::as_u64) {
                    let drafts = mb
                        .kind(FolderKind::Drafts)
                        .ok_or("this account has no Drafts folder")?;
                    out.draft_origin = Some(DraftOrigin {
                        account_id: mb.id,
                        folder_id: drafts.id,
                        path: drafts.path,
                        uid: draft_uid as u32,
                    });
                }
                mb.save_draft(out)?;
                Ok(json!({ "status": "draft saved", "account": mb.config.email }))
            }
            "reply" | "forward" => {
                let uid = uid()?;
                let as_draft = args.get("draft").and_then(Value::as_bool).unwrap_or(false);
                let note = str_arg("body").unwrap_or_default();
                let mb = self.account(account_key.as_deref())?;
                mb.connect()?;
                let folder = mb.folder(&folder_name)?;
                let (m, original) = mb.body(&folder, uid)?;
                let own: Vec<String> = std::iter::once(mb.config.email.to_lowercase())
                    .chain(mb.config.aliases.iter().map(|a| a.address().to_lowercase()))
                    .collect();
                let sender = if m.from_name.is_empty() {
                    m.from_addr.clone()
                } else {
                    format!("{} <{}>", m.from_name, m.from_addr)
                };
                let mut out = blank_message();
                if name == "reply" {
                    out.to = if m.reply_to.trim().is_empty() {
                        m.from_addr.clone()
                    } else {
                        m.reply_to.clone()
                    };
                    if args
                        .get("reply_all")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                    {
                        let others: Vec<String> = format!("{},{}", m.to, m.cc)
                            .split(',')
                            .map(|a| a.trim().to_owned())
                            .filter(|a| {
                                !a.is_empty()
                                    && !own.iter().any(|o| a.to_lowercase().contains(o.as_str()))
                                    && !out.to.to_lowercase().contains(&a.to_lowercase())
                            })
                            .collect();
                        out.cc = others.join(", ");
                    }
                    out.subject = if m.subject.to_lowercase().starts_with("re:") {
                        m.subject.clone()
                    } else {
                        format!("Re: {}", m.subject)
                    };
                    out.in_reply_to = m.message_id.clone();
                    out.references = format!("{} {}", m.references, m.message_id)
                        .trim()
                        .to_owned();
                    let quoted: String = original.lines().map(|l| format!("> {l}\n")).collect();
                    out.body = format!("{note}\n\nOn {}, {sender} wrote:\n{quoted}", m.date);
                } else {
                    out.to = str_arg("to").ok_or("to is required")?;
                    out.subject = if m.subject.to_lowercase().starts_with("fwd:") {
                        m.subject.clone()
                    } else {
                        format!("Fwd: {}", m.subject)
                    };
                    out.body = format!(
                        "{note}\n\n---------- Forwarded message ----------\nFrom: {sender}\nDate: {}\nSubject: {}\nTo: {}\n\n{original}",
                        m.date, m.subject, m.to
                    );
                }
                if as_draft {
                    mb.save_draft(out)?;
                    return Ok(json!({ "status": "draft saved" }));
                }
                let status = mb.send_mail(out)?;
                if name == "reply" {
                    let _ = mb.mutate(
                        MailRequest::SetSeen {
                            path: folder.path.clone(),
                            uid,
                            seen: true,
                        },
                        &folder.path,
                        vec![uid],
                    );
                }
                Ok(json!({ "status": status }))
            }
            "update_messages" => {
                let action = str_arg("action").ok_or("action is required")?;
                let uids: Vec<u32> = args
                    .get("uids")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_u64)
                            .map(|u| u as u32)
                            .collect()
                    })
                    .unwrap_or_default();
                if uids.is_empty() {
                    return Err("uids is required".into());
                }
                let mb = self.account(account_key.as_deref())?;
                mb.connect()?;
                let folder = mb.folder(&folder_name)?;
                let path = folder.path.clone();
                let dest = match action.as_str() {
                    "archive" => Some(
                        mb.kind(FolderKind::Archive)
                            .ok_or("this account has no Archive folder")?
                            .path,
                    ),
                    "trash" => Some(
                        mb.kind(FolderKind::Trash)
                            .ok_or("this account has no Trash folder")?
                            .path,
                    ),
                    "spam" => Some(
                        mb.kind(FolderKind::Junk)
                            .ok_or("this account has no Spam folder")?
                            .path,
                    ),
                    "move" => Some(
                        mb.folder(
                            &str_arg("destination").ok_or("destination is required for move")?,
                        )?
                        .path,
                    ),
                    _ => None,
                };
                match (action.as_str(), dest) {
                    ("spam", Some(dest)) => {
                        for &uid in &uids {
                            mb.send(MailRequest::MarkSpam {
                                path: path.clone(),
                                uid,
                                dest: dest.clone(),
                            })?;
                        }
                        mb.mutate(MailRequest::RefreshUnread, &path, uids.clone())?;
                    }
                    (_, Some(dest)) => {
                        mb.mutate(
                            MailRequest::MoveMessages {
                                path: path.clone(),
                                uids: uids.clone(),
                                dest,
                            },
                            &path,
                            uids.clone(),
                        )?;
                    }
                    ("read" | "unread", None) => {
                        for &uid in &uids {
                            mb.send(MailRequest::SetSeen {
                                path: path.clone(),
                                uid,
                                seen: action == "read",
                            })?;
                        }
                        mb.mutate(MailRequest::RefreshUnread, &path, uids.clone())?;
                    }
                    ("star" | "unstar", None) => {
                        for &uid in &uids {
                            mb.send(MailRequest::SetFlagged {
                                path: path.clone(),
                                uid,
                                flagged: action == "star",
                            })?;
                        }
                        mb.mutate(MailRequest::RefreshUnread, &path, uids.clone())?;
                    }
                    _ => return Err(format!("unknown action {action:?}")),
                }
                for uid in &uids {
                    mb.messages.remove(&(path.clone(), *uid));
                }
                Ok(json!({ "status": "done", "action": action, "count": uids.len() }))
            }
            other => Err(format!("unknown tool {other:?}")),
        }
    }
}

/// Entry point for `megamail mcp [--read-only]`.
pub fn run_mcp_stdio(read_only: bool) -> i32 {
    let accounts = match config::load_profiles_existing() {
        Ok(list) => list,
        Err(error) => {
            eprintln!("megamail mcp: could not read MegaMail's accounts: {error}");
            return 1;
        }
    };
    let accounts: Vec<Mailbox> = accounts
        .into_iter()
        .filter(|(_, c)| c.enabled)
        .map(|(id, config)| Mailbox {
            id,
            config,
            tx: None,
            rx: None,
            folders: Vec::new(),
            messages: HashMap::new(),
            last_error: None,
        })
        .collect();
    eprintln!(
        "megamail mcp: {} account(s){}",
        accounts.len(),
        if read_only { ", read-only" } else { "" }
    );
    let mut server = Server {
        accounts,
        read_only,
    };
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let request: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let _ = writeln!(
                    stdout,
                    "{}",
                    json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": e.to_string() } })
                );
                let _ = stdout.flush();
                continue;
            }
        };
        let Some(id) = request.get("id").cloned() else {
            continue;
        };
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        let reply = match method {
            "initialize" => Ok(json!({
                "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL_VERSION),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "megamail", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Email for every account saved in MegaMail. Start with list_accounts or list_messages (no account = unified inbox). Messages are addressed by account + folder + uid.",
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(server.tools()),
            "tools/call" => {
                let name = params
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                Ok(match server.call(&name, &args) {
                    Ok(value) => json!({
                        "content": [{
                            "type": "text",
                            "text": serde_json::to_string_pretty(&value).unwrap_or_default()
                        }],
                        "structuredContent": if value.is_object() {
                            value
                        } else {
                            json!({ "result": value })
                        }
                    }),
                    Err(error) => json!({
                        "content": [{ "type": "text", "text": error }],
                        "isError": true
                    }),
                })
            }
            _ => Err(json!({ "code": -32601, "message": format!("method not found: {method}") })),
        };
        let response = match reply {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
        };
        if writeln!(stdout, "{response}")
            .and_then(|_| stdout.flush())
            .is_err()
        {
            break;
        }
    }
    0
}

fn rich_options_from_args(args: &Value) -> RichComposeOptions {
    let align = args
        .get("align")
        .and_then(Value::as_str)
        .map(TextAlign::parse)
        .unwrap_or_default();
    let font = args
        .get("font")
        .and_then(Value::as_str)
        .map(ComposeFont::parse)
        .unwrap_or_default();
    let font_size_px = args
        .get("font_size_px")
        .and_then(Value::as_u64)
        .map(|n| (n as u16).clamp(11, 24))
        .unwrap_or(15);
    let text_color_hex = args
        .get("text_color_hex")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    RichComposeOptions {
        align,
        font,
        font_size_px,
        text_color_hex,
    }
}

fn load_signatures_for_accounts(accounts: &[Mailbox]) -> SignatureStore {
    let primary_name = accounts
        .first()
        .map(|a| a.config.name.as_str())
        .unwrap_or("Daniel");
    let primary_domain = accounts
        .first()
        .and_then(|a| a.config.email.split('@').nth(1))
        .unwrap_or("");
    SignatureStore::load_or_seed(primary_name, primary_domain)
}

fn resolve_signature<'a>(
    store: &'a SignatureStore,
    sig_arg: Option<&str>,
    account_email: &str,
) -> Option<&'a EmailSignature> {
    match sig_arg.map(str::trim) {
        Some(s) if s.eq_ignore_ascii_case("none") || s.is_empty() => None,
        Some(id) => store.get(id).or_else(|| {
            let needle = id.to_ascii_lowercase();
            store
                .signatures
                .iter()
                .find(|s| s.name.to_ascii_lowercase() == needle)
        }),
        None => store.default_for(account_email),
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn new_agent_draft_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("agent-{}-{n}", unix_now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_becomes_readable_text() {
        let text = html_to_text(
            "<html><head><style>p{}</style></head><body><p>Hi &amp; welcome</p><ul><li>One</li></ul><p><a href=\"https://x.test/a\">link</a></p><script>x()</script></body></html>",
        );
        assert!(text.starts_with("Hi & welcome"), "{text}");
        assert!(text.contains("* One"), "{text}");
        assert!(text.contains("https://x.test/a"), "{text}");
        assert!(!text.contains("x()") && !text.contains("p{}"), "{text}");
    }

    #[test]
    fn mcp_tools_expose_agent_drafts_signatures_and_mass_email() {
        let server = Server {
            accounts: Vec::new(),
            read_only: false,
        };
        let tools_val = server.tools();
        let names: Vec<&str> = tools_val["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(names.contains(&"list_signatures"));
        assert!(names.contains(&"list_agent_drafts"));
        assert!(names.contains(&"stage_draft_for_review"));
        assert!(names.contains(&"send_mass_email"));
    }

    #[test]
    fn mcp_rich_options_and_signature_resolution() {
        let args = json!({
            "align": "center",
            "font": "serif",
            "font_size_px": 17
        });
        let opts = rich_options_from_args(&args);
        assert_eq!(opts.align, TextAlign::Center);
        assert_eq!(opts.font, ComposeFont::Serif);
        assert_eq!(opts.font_size_px, 17);

        let store = SignatureStore::seeded("Daniel", "matari-audio.com");
        assert!(resolve_signature(&store, Some("none"), "daniel@matari-audio.com").is_none());
        assert_eq!(
            resolve_signature(&store, Some("sig-executive"), "daniel@matari-audio.com")
                .map(|s| s.id.as_str()),
            Some("sig-executive")
        );
        assert_eq!(
            resolve_signature(&store, Some("Executive Card"), "daniel@matari-audio.com")
                .map(|s| s.id.as_str()),
            Some("sig-executive")
        );
    }
}
