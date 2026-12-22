//! Sophisticated Spectrum 2 / Superhuman Elevated Email Composer with:
//! - Account "From" switcher, Cc/Bcc, Subject
//! - Rich Markdown formatting toolbar (Bold, Italic, Heading, Code, List, Quote, Rule, Link)
//! - Native file attachment picker with removable chips
//! - Reusable Fancy Signatures (Minimal / Accent Bar / Executive Card) + inline Signature Studio
//! - Live GPU-native HTML Preview (`Write | Preview`) before sending multipart HTML+Plain email
//! - Send Later presets & Remind-if-no-reply

use std::path::Path;
use std::time::Duration;

use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};

use crate::store::{
    ComposeDraft, ComposeFont, EmailSignature, MailStore, QuickSnippet, RichComposeOptions,
    SendLaterPreset, SignatureStyle, TextAlign, apply_merge_vars, compose_body_to_plain,
    compose_rich_to_html, parse_mass_recipients,
};
use crate::ui::atoms::{
    action_btn, container_card, hairline_h, hairline_v, kit_btn, pill_tag, row_bond, row_peer,
    toolbar_bar,
};
use crate::ui::icons;
use crate::ui::motion;
use crate::ui::tokens::{
    ButtonTone, RADIUS_MD, RADIUS_PILL, S2Tokens, SP_4, SP_6, SP_8, SP_12, SurfaceLayer,
    TYPE_BODY_S, TYPE_DETAIL, TYPE_TITLE_M, TYPE_TITLE_S, WEIGHT_BOLD, WEIGHT_MEDIUM,
    parse_css_color,
};
use crate::views::blitz_pane::{
    RenderedTile, blitz_cache_key, lookup_cached_snapshot, render_static_preview_tiles,
};
use crate::views::format_bytes;

/// Events emitted by [`ComposerView`] to [`WorkspaceView`].
#[derive(Clone, Debug)]
pub enum ComposerEvent {
    Send(ComposeDraft),
    Discard,
}

const SIG_ACCENT_HEXES: [&str; 6] = [
    "#4F46E5", // Superhuman Indigo
    "#1473E6", // Spectrum Blue
    "#0F766E", // Paper Teal
    "#0369A1", // Midnight Sky
    "#C2410C", // Warm Vermilion
    "#18181B", // Obsidian Ink
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ComposerViewMode {
    #[default]
    Write,
    SplitLive,
    Preview,
}

impl ComposerViewMode {
    fn index(self) -> usize {
        match self {
            Self::Write => 0,
            Self::SplitLive => 1,
            Self::Preview => 2,
        }
    }

    fn from_index(idx: usize) -> Self {
        match idx {
            1 => Self::SplitLive,
            2 => Self::Preview,
            _ => Self::Write,
        }
    }
}

pub struct ComposerView {
    focus_handle: FocusHandle,
    store: Entity<MailStore>,
    draft_id: String,
    account_id: String,
    in_reply_to: Option<String>,
    agent_draft_id: Option<String>,
    agent_note: Option<String>,
    to_input: Entity<InputState>,
    cc_input: Entity<InputState>,
    bcc_input: Entity<InputState>,
    subject_input: Entity<InputState>,
    body_input: Entity<TextareaState>,
    mass_mode: bool,
    mass_recipients_input: Entity<TextareaState>,
    show_cc_bcc: bool,
    view_mode: ComposerViewMode,
    align: TextAlign,
    font: ComposeFont,
    font_size_px: u16,
    text_color_hex: Option<String>,
    attachments: Vec<String>,
    signature_id: Option<String>,
    show_sig_studio: bool,
    // Inline Signature Studio inputs
    sig_edit_id: String,
    sig_edit_style: SignatureStyle,
    sig_edit_accent: String,
    sig_name_input: Entity<InputState>,
    sig_full_name_input: Entity<InputState>,
    sig_role_input: Entity<InputState>,
    sig_company_input: Entity<InputState>,
    sig_website_input: Entity<InputState>,
    sig_tagline_input: Entity<InputState>,
    sig_raw_html_input: Entity<TextareaState>,
    // Inline Save-as-Reusable-Template bar
    show_tpl_save: bool,
    tpl_save_name_input: Entity<InputState>,
    tpl_save_default: bool,
    send_later: Option<SendLaterPreset>,
    show_send_later_menu: bool,
    remind_if_no_reply: bool,
    remind_custom_input: Entity<InputState>,
    remind_preset_label: Option<String>,
    remind_at_ts: Option<i64>,
    error_message: Option<String>,
    preview_rev: u64,
    preview_cache_key: u64,
    preview_tiles: Vec<RenderedTile>,
    _preview_task: Option<Task<()>>,
    _obs: Subscription,
}

impl EventEmitter<ComposerEvent> for ComposerView {}

impl ComposerView {
    pub fn new(
        draft: ComposeDraft,
        store: Entity<MailStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let show_cc_bcc = !draft.cc.trim().is_empty() || !draft.bcc.trim().is_empty();
        let to_val = draft.to.clone();
        let cc_val = draft.cc.clone();
        let bcc_val = draft.bcc.clone();
        let subj_val = draft.subject.clone();
        let body_val = draft.body.clone();

        let to_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("recipient@example.com")
                .default_value(to_val)
        });
        let cc_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Cc recipients")
                .default_value(cc_val)
        });
        let bcc_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Bcc recipients")
                .default_value(bcc_val)
        });
        let subject_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Subject")
                .default_value(subj_val)
        });
        let body_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Write your message… (Markdown supported: **bold**, *italic*, - list, [link](url))")
                .soft_wrap(true)
                .rows(11)
                .default_value(body_val)
        });

        let initial_sig = store
            .read(cx)
            .signatures()
            .iter()
            .find(|s| Some(s.id.as_str()) == draft.signature_id.as_deref())
            .cloned()
            .unwrap_or_default();

        let mass_mode = !draft.mass_recipients.is_empty();
        let mass_seed: String = draft
            .mass_recipients
            .iter()
            .map(|r| {
                if r.name.trim().is_empty() {
                    r.email.clone()
                } else {
                    format!("{}, {}", r.email, r.name)
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let mass_recipients_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("One recipient per line: alice@domain.com, Alice  (or Alice <alice@domain.com>)")
                .default_value(mass_seed)
        });
        let agent_note = draft.agent_draft_id.as_deref().and_then(|aid| {
            store
                .read(cx)
                .agent_drafts()
                .iter()
                .find(|d| d.id == aid)
                .map(|d| d.note.clone())
                .filter(|n| !n.trim().is_empty())
        });

        let sig_name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Signature preset name")
                .default_value(initial_sig.name.clone())
        });
        let sig_full_name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Full name")
                .default_value(initial_sig.full_name.clone())
        });
        let sig_role_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Role / title")
                .default_value(initial_sig.role.clone())
        });
        let sig_company_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Company / Studio")
                .default_value(initial_sig.company.clone())
        });
        let sig_website_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("website.com")
                .default_value(initial_sig.website.clone())
        });
        let sig_tagline_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Optional sign-off tagline")
                .default_value(initial_sig.tagline.clone())
        });
        let sig_raw_html_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("<table>...</table> — paste custom HTML/CSS footer (used when style = Custom HTML)")
                .default_value(initial_sig.raw_html.clone())
        });
        let tpl_save_name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Template name (e.g. Launch Outreach, Support Reply)")
        });

        if draft.to.trim().is_empty() {
            to_input.update(cx, |s, cx| s.focus(window, cx));
        } else {
            body_input.update(cx, |s, cx| s.focus(window, cx));
        }

        let remind_custom_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("e.g. next tuesday 9am")
        });
        let obs = cx.observe(&store, |_, _, cx| cx.notify());

        Self {
            focus_handle: cx.focus_handle(),
            store,
            draft_id: draft.id,
            account_id: draft.account_id,
            in_reply_to: draft.in_reply_to,
            agent_draft_id: draft.agent_draft_id,
            agent_note,
            to_input,
            cc_input,
            bcc_input,
            subject_input,
            body_input,
            mass_mode,
            mass_recipients_input,
            show_cc_bcc,
            view_mode: if mass_mode {
                ComposerViewMode::SplitLive
            } else {
                ComposerViewMode::Write
            },
            align: draft.align,
            font: draft.font,
            font_size_px: draft.font_size_px.clamp(12, 22),
            text_color_hex: draft.text_color_hex,
            attachments: draft.attachments,
            signature_id: draft.signature_id,
            show_sig_studio: false,
            sig_edit_id: initial_sig.id,
            sig_edit_style: initial_sig.style,
            sig_edit_accent: initial_sig.accent_hex,
            sig_name_input,
            sig_full_name_input,
            sig_role_input,
            sig_company_input,
            sig_website_input,
            sig_tagline_input,
            sig_raw_html_input,
            show_tpl_save: false,
            tpl_save_name_input,
            tpl_save_default: false,
            send_later: draft.send_later,
            show_send_later_menu: false,
            remind_if_no_reply: draft.remind_if_no_reply,
            remind_custom_input,
            remind_preset_label: draft.remind_if_no_reply.then(|| "3d".into()),
            remind_at_ts: draft.remind_at_ts,
            error_message: None,
            preview_rev: 1,
            preview_cache_key: 0,
            preview_tiles: Vec::new(),
            _preview_task: None,
            _obs: obs,
        }
    }

    fn load_sig_into_studio(
        &mut self,
        sig: &EmailSignature,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sig_edit_id = sig.id.clone();
        self.sig_edit_style = sig.style;
        self.sig_edit_accent = sig.accent_hex.clone();
        let name = sig.name.clone();
        let full = sig.full_name.clone();
        let role = sig.role.clone();
        let company = sig.company.clone();
        let site = sig.website.clone();
        let tag = sig.tagline.clone();
        let raw_html = sig.raw_html.clone();
        self.sig_name_input
            .update(cx, |i, cx| i.set_value(name, window, cx));
        self.sig_full_name_input
            .update(cx, |i, cx| i.set_value(full, window, cx));
        self.sig_role_input
            .update(cx, |i, cx| i.set_value(role, window, cx));
        self.sig_company_input
            .update(cx, |i, cx| i.set_value(company, window, cx));
        self.sig_website_input
            .update(cx, |i, cx| i.set_value(site, window, cx));
        self.sig_tagline_input
            .update(cx, |i, cx| i.set_value(tag, window, cx));
        self.sig_raw_html_input
            .update(cx, |i, cx| i.set_value(raw_html, window, cx));
    }

    fn studio_draft_signature(&self, cx: &Context<Self>) -> EmailSignature {
        let name = self.sig_name_input.read(cx).value().trim().to_owned();
        EmailSignature {
            id: self.sig_edit_id.clone(),
            name: if name.is_empty() {
                "Custom Signature".into()
            } else {
                name
            },
            style: self.sig_edit_style,
            full_name: self.sig_full_name_input.read(cx).value().to_string(),
            role: self.sig_role_input.read(cx).value().to_string(),
            company: self.sig_company_input.read(cx).value().to_string(),
            website: self.sig_website_input.read(cx).value().to_string(),
            tagline: self.sig_tagline_input.read(cx).value().to_string(),
            accent_hex: self.sig_edit_accent.clone(),
            raw_html: self.sig_raw_html_input.read(cx).value().to_string(),
        }
    }

    fn active_signature(&self, cx: &Context<Self>) -> Option<EmailSignature> {
        let id = self.signature_id.as_deref()?;
        self.store
            .read(cx)
            .signatures()
            .iter()
            .find(|s| s.id == id)
            .cloned()
    }

    fn append_snippet(&mut self, snippet: &str, window: &mut Window, cx: &mut Context<Self>) {
        let cur = self.body_input.read(cx).value().to_string();
        let next = if cur.is_empty() || cur.ends_with('\n') || cur.ends_with(' ') {
            format!("{cur}{snippet}")
        } else if snippet.starts_with('\n') {
            format!("{cur}{snippet}")
        } else {
            format!("{cur} {snippet}")
        };
        self.body_input
            .update(cx, |ta, cx| ta.set_value(next, window, cx));
        self.body_input.update(cx, |ta, cx| ta.focus(window, cx));
        self.preview_rev = self.preview_rev.wrapping_add(1);
        cx.notify();
    }

    fn pick_attachments(&mut self, cx: &mut Context<Self>) {
        let entity = cx.entity();
        cx.spawn(async move |_, cx| {
            let paths = cx
                .background_executor()
                .spawn(async move { pick_files_native() })
                .await;
            if !paths.is_empty() {
                let _ = entity.update(cx, |this, cx| {
                    for p in paths {
                        if !this.attachments.contains(&p) {
                            this.attachments.push(p);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn rich_options(&self) -> RichComposeOptions {
        RichComposeOptions {
            align: self.align,
            font: self.font,
            font_size_px: self.font_size_px,
            text_color_hex: self.text_color_hex.clone(),
        }
    }

    fn build_draft(&self, archive_after_send: bool, cx: &Context<Self>) -> ComposeDraft {
        let raw_body = self.body_input.read(cx).value().to_string();
        let active_sig = self.active_signature(cx);
        let opts = self.rich_options();
        let mass_recipients = if self.mass_mode {
            parse_mass_recipients(&self.mass_recipients_input.read(cx).value().to_string())
        } else {
            Vec::new()
        };
        let plain = if mass_recipients.is_empty() {
            compose_body_to_plain(&raw_body, active_sig.as_ref())
        } else {
            raw_body.clone()
        };
        let html = compose_rich_to_html(&raw_body, &opts, active_sig.as_ref());

        ComposeDraft {
            id: self.draft_id.clone(),
            account_id: self.account_id.clone(),
            to: self.to_input.read(cx).value().to_string(),
            cc: self.cc_input.read(cx).value().to_string(),
            bcc: self.bcc_input.read(cx).value().to_string(),
            subject: self.subject_input.read(cx).value().to_string(),
            body: plain,
            html_body: html,
            signature_id: self.signature_id.clone(),
            align: self.align,
            font: self.font,
            font_size_px: self.font_size_px,
            text_color_hex: self.text_color_hex.clone(),
            mass_recipients,
            agent_draft_id: self.agent_draft_id.clone(),
            archive_after_send,
            attachments: self.attachments.clone(),
            in_reply_to: self.in_reply_to.clone(),
            send_later: self.send_later,
            remind_if_no_reply: self.remind_if_no_reply,
            remind_at_ts: self.remind_at_ts,
        }
    }

    fn submit(&mut self, archive_after_send: bool, cx: &mut Context<Self>) {
        let draft = self.build_draft(archive_after_send, cx);
        if self.mass_mode {
            if draft.mass_recipients.is_empty() {
                self.error_message = Some(
                    "Paste at least one valid email recipient (one per line: email, Name).".into(),
                );
                cx.notify();
                return;
            }
        } else if draft.to.trim().is_empty() {
            self.error_message = Some("Add at least one recipient in To.".into());
            cx.notify();
            return;
        }
        self.error_message = None;
        cx.emit(ComposerEvent::Send(draft));
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            if self.show_sig_studio {
                self.show_sig_studio = false;
                cx.notify();
            } else {
                cx.emit(ComposerEvent::Discard);
            }
        } else if ev.keystroke.key == "enter"
            && (ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform)
        {
            self.submit(ev.keystroke.modifiers.shift, cx);
        }
    }
}

impl Focusable for ComposerView {
    fn focus_handle(&self, _cx: &gpui_kit::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn pick_files_native() -> Vec<String> {
    if let Ok(out) = std::process::Command::new("zenity")
        .args(["--file-selection", "--multiple", "--separator=\n"])
        .output()
        && out.status.success()
    {
        return String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect();
    }
    if let Ok(out) = std::process::Command::new("kdialog")
        .args(["--getopenfilename", "--multiple", "--separate-output"])
        .output()
        && out.status.success()
    {
        return String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect();
    }
    Vec::new()
}

fn field_row(tokens: &S2Tokens, label: &str, input: &Entity<InputState>) -> gpui_kit::Div {
    div()
        .w_full()
        .h(px((32.0 * tokens.scale()).round()))
        .px(px(tokens.pad_x() + 4.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(tokens.gap_peer()))
        .child(
            div()
                .w(px(54.0))
                .text_size(px(tokens.text(TYPE_DETAIL)))
                .font_weight(WEIGHT_MEDIUM)
                .text_color(tokens.text_muted)
                .child(label.to_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(input).appearance(false).bordered(false)),
        )
}

fn render_signature_preview(
    tokens: &S2Tokens,
    sig: &EmailSignature,
    entity: Entity<ComposerView>,
) -> gpui_kit::Div {
    let accent = parse_css_color(&sig.accent_hex).unwrap_or(tokens.accent);
    let role_line = match (sig.role.trim().is_empty(), sig.company.trim().is_empty()) {
        (false, false) => format!("{} · {}", sig.role.trim(), sig.company.trim()),
        (false, true) => sig.role.trim().to_owned(),
        (true, false) => sig.company.trim().to_owned(),
        (true, true) => String::new(),
    };

    let is_custom_html = sig.style == SignatureStyle::CustomHtml && !sig.raw_html.trim().is_empty();
    let display_title = if !sig.full_name.trim().is_empty() {
        sig.full_name.trim().to_owned()
    } else if is_custom_html {
        sig.name.clone()
    } else {
        "(Your name)".to_owned()
    };
    let custom_hint = if is_custom_html {
        Some("Rich HTML/CSS footer with brand styling (switch to Split / Preview to inspect live render)".to_owned())
    } else {
        None
    };

    let mut content = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .text_size(px(tokens.text(TYPE_TITLE_S)))
                .font_weight(WEIGHT_BOLD)
                .text_color(tokens.text_primary)
                .child(display_title),
        )
        .when(!role_line.is_empty(), |el| {
            el.child(
                div()
                    .text_size(px(tokens.text(TYPE_DETAIL)))
                    .text_color(tokens.text_secondary)
                    .child(role_line),
            )
        })
        .when(!sig.website.trim().is_empty(), |el| {
            el.child(
                div()
                    .text_size(px(tokens.text(TYPE_DETAIL)))
                    .font_weight(WEIGHT_MEDIUM)
                    .text_color(accent)
                    .child(sig.website.trim().to_owned()),
            )
        })
        .when(!sig.tagline.trim().is_empty(), |el| {
            el.child(
                div()
                    .text_size(px(tokens.text(TYPE_DETAIL)))
                    .text_color(tokens.text_muted)
                    .child(sig.tagline.trim().to_owned()),
            )
        })
        .when_some(custom_hint, |el, hint| {
            el.child(
                div()
                    .text_size(px(tokens.text(TYPE_DETAIL)))
                    .text_color(tokens.text_muted)
                    .child(hint),
            )
        });

    if sig.style == SignatureStyle::AccentBar
        || sig.style == SignatureStyle::ExecutiveCard
        || sig.style == SignatureStyle::CustomHtml
    {
        content = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_row()
            .items_stretch()
            .gap(px(10.0))
            .child(div().w(px(3.0)).rounded(px(RADIUS_PILL)).bg(accent))
            .child(content);
    }

    let sig_edit = sig.clone();
    let e_edit = entity.clone();
    let e_remove = entity;

    div()
        .w_full()
        .px(px(SP_12))
        .py(px(SP_8))
        .rounded(px(RADIUS_MD))
        .bg(if sig.style == SignatureStyle::ExecutiveCard {
            tokens.surface(SurfaceLayer::Layer1)
        } else {
            tokens.surface(SurfaceLayer::Layer2)
        })
        .border_1()
        .border_color(tokens.border)
        .flex()
        .flex_row()
        .items_start()
        .justify_between()
        .gap(px(SP_8))
        .child(content)
        .child(
            row_bond(tokens)
                .child(pill_tag(tokens, tokens.gray_100, tokens.text_muted, sig.name.clone()))
                .child(
                    kit_btn(
                        "sig-preview-edit",
                        ButtonTone::Quiet,
                        Some(icons::sliders()),
                        None,
                        Some("Customize signature"),
                    )
                    .xsmall()
                    .on_click(move |_, window, cx| {
                        let s = sig_edit.clone();
                        e_edit.update(cx, |this, cx| {
                            this.load_sig_into_studio(&s, window, cx);
                            this.show_sig_studio = true;
                            cx.notify();
                        });
                    }),
                )
                .child(
                    kit_btn(
                        "sig-preview-off",
                        ButtonTone::Quiet,
                        Some(icons::close()),
                        None,
                        Some("Remove signature from this email"),
                    )
                    .xsmall()
                    .on_click(move |_, _, cx| {
                        e_remove.update(cx, |this, cx| {
                            this.signature_id = None;
                            cx.notify();
                        });
                    }),
                ),
        )
}

impl Render for ComposerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let prefs = store.prefs().clone();
        let accounts = store.accounts().to_vec();
        let signatures = store.signatures().to_vec();
        let snippets = store.snippets().to_vec();
        let _ = store;

        let tokens = S2Tokens::from_prefs(window, &prefs);
        let entity = cx.entity();
        let active_sig = self.active_signature(cx);

        let vp = window.viewport_size();
        let max_w = if self.view_mode == ComposerViewMode::SplitLive {
            1160.0
        } else {
            860.0
        };
        let dialog_w = (f32::from(vp.width) - 40.0).clamp(600.0, max_w);
        let dialog_h = (f32::from(vp.height) - 40.0).clamp(500.0, 820.0);

        let parsed_mass = if self.mass_mode {
            parse_mass_recipients(&self.mass_recipients_input.read(cx).value().to_string())
        } else {
            Vec::new()
        };

        let active_account_label = accounts
            .iter()
            .find(|a| a.id == self.account_id)
            .map(|a| {
                if a.label.trim().is_empty() || a.label.eq_ignore_ascii_case(&a.email) {
                    a.email.clone()
                } else {
                    format!("{} <{}>", a.label, a.email)
                }
            })
            .or_else(|| accounts.first().map(|a| a.email.clone()))
            .unwrap_or_else(|| "Default Account".into());

        let send_label = if self.mass_mode {
            match self.send_later {
                Some(preset) => format!("Schedule {} · {}", parsed_mass.len(), preset.label()),
                None => format!("Send to {}", parsed_mass.len()),
            }
        } else {
            match self.send_later {
                Some(preset) => format!("Schedule · {}", preset.label()),
                None => "Send".to_owned(),
            }
        };

        let title = if self.agent_draft_id.is_some() {
            "Agent Draft Review"
        } else if self.mass_mode {
            "Mass Campaign"
        } else if self.in_reply_to.is_some() {
            "Reply"
        } else {
            "New Message"
        };

        let reduced = motion::prefers_reduced(prefs.reduced_motion, cx);

        // Formatting + Signature + Preview toolbar (tight Gestalt clusters)
        let format_toolbar = toolbar_bar(&tokens)
            .bg(tokens.surface(SurfaceLayer::Layer1))
            .child(
                row_bond(&tokens)
                    // Text emphasis cluster
                    .child({
                        let e = entity.clone();
                        kit_btn("fmt-bold", ButtonTone::Quiet, None, Some("B"), Some("Bold (**text**)"))
                            .xsmall()
                            .on_click(move |_, window, cx| {
                                e.update(cx, |this, cx| this.append_snippet("**bold**", window, cx));
                            })
                    })
                    .child({
                        let e = entity.clone();
                        kit_btn("fmt-italic", ButtonTone::Quiet, None, Some("I"), Some("Italic (*text*)"))
                            .xsmall()
                            .on_click(move |_, window, cx| {
                                e.update(cx, |this, cx| this.append_snippet("*italic*", window, cx));
                            })
                    })
                    .child({
                        let e = entity.clone();
                        kit_btn("fmt-under", ButtonTone::Quiet, None, Some("U"), Some("Underline (__text__)"))
                            .xsmall()
                            .on_click(move |_, window, cx| {
                                e.update(cx, |this, cx| this.append_snippet("__underlined__", window, cx));
                            })
                    })
                    .child({
                        let e = entity.clone();
                        kit_btn("fmt-h2", ButtonTone::Quiet, None, Some("H"), Some("Heading (## )"))
                            .xsmall()
                            .on_click(move |_, window, cx| {
                                e.update(cx, |this, cx| this.append_snippet("\n## Heading\n", window, cx));
                            })
                    })
                    .child({
                        let e = entity.clone();
                        kit_btn("fmt-code", ButtonTone::Quiet, None, Some("</>"), Some("Inline code (`code`)"))
                            .xsmall()
                            .on_click(move |_, window, cx| {
                                e.update(cx, |this, cx| this.append_snippet("`code`", window, cx));
                            })
                    })
                    .child(hairline_v(&tokens))
                    // Writing alignment cluster (Left | Center | Right | Justify)
                    .children(TextAlign::ALL.into_iter().map(|al| {
                        let e = entity.clone();
                        let active = self.align == al;
                        kit_btn(
                            ("fmt-align", al as usize),
                            if active {
                                ButtonTone::Secondary
                            } else {
                                ButtonTone::Quiet
                            },
                            None,
                            Some(al.short()),
                            Some(&format!("Align {}", al.label())),
                        )
                        .xsmall()
                        .on_click(move |_, _, cx| {
                            e.update(cx, |this, cx| {
                                this.align = al;
                                this.preview_rev = this.preview_rev.wrapping_add(1);
                                cx.notify();
                            });
                        })
                    }))
                    .child(hairline_v(&tokens))
                    // Typography & blocks cluster
                    .child({
                        let e = entity.clone();
                        let next_font = match self.font {
                            ComposeFont::Sans => ComposeFont::Serif,
                            ComposeFont::Serif => ComposeFont::Mono,
                            ComposeFont::Mono => ComposeFont::Sans,
                        };
                        kit_btn(
                            "fmt-font",
                            ButtonTone::Quiet,
                            None,
                            Some(self.font.label()),
                            Some("Cycle font (Sans / Serif / Mono)"),
                        )
                        .xsmall()
                        .on_click(move |_, _, cx| {
                            e.update(cx, |this, cx| {
                                this.font = next_font;
                                this.preview_rev = this.preview_rev.wrapping_add(1);
                                cx.notify();
                            });
                        })
                    })
                    .child({
                        let e = entity.clone();
                        let next_sz = match self.font_size_px {
                            ..=13 => 15,
                            14..=15 => 17,
                            _ => 13,
                        };
                        let sz_label = format!("{}px", self.font_size_px);
                        kit_btn(
                            "fmt-size",
                            ButtonTone::Quiet,
                            None,
                            Some(&sz_label),
                            Some("Cycle font size (13 / 15 / 17px)"),
                        )
                        .xsmall()
                        .on_click(move |_, _, cx| {
                            e.update(cx, |this, cx| {
                                this.font_size_px = next_sz;
                                this.preview_rev = this.preview_rev.wrapping_add(1);
                                cx.notify();
                            });
                        })
                    })
                    .child(hairline_v(&tokens))
                    // Structure cluster
                    .child({
                        let e = entity.clone();
                        kit_btn("fmt-list", ButtonTone::Quiet, None, Some("•"), Some("Bulleted list"))
                            .xsmall()
                            .on_click(move |_, window, cx| {
                                e.update(cx, |this, cx| this.append_snippet("\n- ", window, cx));
                            })
                    })
                    .child({
                        let e = entity.clone();
                        kit_btn("fmt-numlist", ButtonTone::Quiet, None, Some("1."), Some("Numbered list"))
                            .xsmall()
                            .on_click(move |_, window, cx| {
                                e.update(cx, |this, cx| this.append_snippet("\n1. ", window, cx));
                            })
                    })
                    .child({
                        let e = entity.clone();
                        kit_btn("fmt-quote", ButtonTone::Quiet, None, Some("❝"), Some("Block quote"))
                            .xsmall()
                            .on_click(move |_, window, cx| {
                                e.update(cx, |this, cx| this.append_snippet("\n> ", window, cx));
                            })
                    })
                    .child({
                        let e = entity.clone();
                        kit_btn("fmt-cta", ButtonTone::Quiet, None, Some("CTA"), Some("Insert styled CTA button"))
                            .xsmall()
                            .on_click(move |_, window, cx| {
                                e.update(cx, |this, cx| {
                                    this.append_snippet("\n[btn: View Details](https://example.com)\n", window, cx);
                                });
                            })
                    })
                    .child({
                        let e = entity.clone();
                        kit_btn("fmt-card", ButtonTone::Quiet, None, Some("Card"), Some("Insert styled CSS callout card (:::card)"))
                            .xsmall()
                            .on_click(move |_, window, cx| {
                                e.update(cx, |this, cx| {
                                    this.append_snippet("\n:::card\n**Highlight**\nKey details go here.\n:::\n", window, cx);
                                });
                            })
                    })
                    .child({
                        let e = entity.clone();
                        kit_btn("fmt-center-blk", ButtonTone::Quiet, None, Some("Center"), Some("Insert centered CSS section (:::center)"))
                            .xsmall()
                            .on_click(move |_, window, cx| {
                                e.update(cx, |this, cx| {
                                    this.append_snippet("\n:::center\nCentered text or CTA\n:::\n", window, cx);
                                });
                            })
                    })
                    .child({
                        let snips = snippets.clone();
                        let e_sn = entity.clone();
                        let e_save_open = entity.clone();
                        kit_btn("fmt-snippets", ButtonTone::Quiet, None, Some("Templates"), Some("Insert or save reusable email body template"))
                            .xsmall()
                            .dropdown_caret(true)
                            .dropdown_menu(move |mut menu, _window, _cx| {
                                for sn in &snips {
                                    let sn_clone = sn.clone();
                                    let e_p = e_sn.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(sn.name.clone()).on_click(
                                            move |_, window, cx| {
                                                let sn_c = sn_clone.clone();
                                                e_p.update(cx, |this, cx| {
                                                    if this.subject_input.read(cx).value().trim().is_empty()
                                                        && !sn_c.subject.trim().is_empty()
                                                    {
                                                        let subj = sn_c.subject.clone();
                                                        this.subject_input.update(cx, |i, cx| {
                                                            i.set_value(subj, window, cx);
                                                        });
                                                    }
                                                    this.align = sn_c.align;
                                                    this.font = sn_c.font;
                                                    if sn_c.font_size_px >= 11 {
                                                        this.font_size_px = sn_c.font_size_px.clamp(12, 22);
                                                    }
                                                    if sn_c.body.trim_start().starts_with('<')
                                                        && this.body_input.read(cx).value().trim().is_empty()
                                                    {
                                                        let b = sn_c.body.clone();
                                                        this.body_input.update(cx, |i, cx| {
                                                            i.set_value(b, window, cx);
                                                        });
                                                        this.view_mode = ComposerViewMode::SplitLive;
                                                        this.preview_rev = this.preview_rev.wrapping_add(1);
                                                        cx.notify();
                                                    } else {
                                                        this.append_snippet(&sn_c.body, window, cx);
                                                    }
                                                });
                                            },
                                        ),
                                    );
                                }
                                let e_so = e_save_open.clone();
                                menu.separator().item(
                                    PopupMenuItem::new("Save current body as Template…")
                                        .icon(icons::compose())
                                        .on_click(move |_, _, cx| {
                                            e_so.update(cx, |this, cx| {
                                                this.show_tpl_save = !this.show_tpl_save;
                                                cx.notify();
                                            });
                                        }),
                                )
                            })
                    })
                    .child({
                        let e = entity.clone();
                        kit_btn("fmt-link", ButtonTone::Quiet, Some(icons::external_link()), None, Some("Insert link"))
                            .xsmall()
                            .on_click(move |_, window, cx| {
                                e.update(cx, |this, cx| this.append_snippet("[link](https://)", window, cx));
                            })
                    })
                    .child(hairline_v(&tokens))
                    // Attachment picker
                    .child({
                        let e = entity.clone();
                        kit_btn(
                            "fmt-attach",
                            ButtonTone::Quiet,
                            Some(icons::attachment()),
                            Some("Attach"),
                            Some("Attach file(s)"),
                        )
                        .xsmall()
                        .on_click(move |_, _, cx| {
                            e.update(cx, |this, cx| this.pick_attachments(cx));
                        })
                    }),
            )
            // Right cluster: Signature dropdown + Write/Preview segmented toggle
            .child(
                row_peer(&tokens)
                    .child({
                        let sigs = signatures.clone();
                        let active_sig_id = self.signature_id.clone();
                        let e_sig = entity.clone();
                        let sig_btn_label = active_sig
                            .as_ref()
                            .map(|s| s.name.clone())
                            .unwrap_or_else(|| "No signature".into());
                        kit_btn(
                            "composer-sig-menu",
                            ButtonTone::Secondary,
                            Some(icons::sparkles()),
                            Some(&sig_btn_label),
                            Some("Choose or edit fancy email signature"),
                        )
                        .xsmall()
                        .dropdown_caret(true)
                        .dropdown_menu(move |mut menu, _window, _cx| {
                            let e_none = e_sig.clone();
                            menu = menu.item(
                                PopupMenuItem::new("No signature")
                                    .checked(active_sig_id.is_none())
                                    .on_click(move |_, _, cx| {
                                        e_none.update(cx, |this, cx| {
                                            this.signature_id = None;
                                            cx.notify();
                                        });
                                    }),
                            );
                            for sig in &sigs {
                                let sid = sig.id.clone();
                                let checked = active_sig_id.as_deref() == Some(sig.id.as_str());
                                let e_pick = e_sig.clone();
                                let label = format!("{} · {}", sig.name, sig.style.label());
                                menu = menu.item(
                                    PopupMenuItem::new(label)
                                        .icon(icons::sparkles())
                                        .checked(checked)
                                        .on_click(move |_, _, cx| {
                                            let id = sid.clone();
                                            e_pick.update(cx, |this, cx| {
                                                this.signature_id = Some(id);
                                                this.preview_rev = this.preview_rev.wrapping_add(1);
                                                cx.notify();
                                            });
                                        }),
                                );
                            }
                            let e_studio = e_sig.clone();
                            let first_sig = sigs.first().cloned();
                            menu.separator().item(
                                PopupMenuItem::new("Signature Studio…")
                                    .icon(icons::sliders())
                                    .on_click(move |_, window, cx| {
                                        let fallback = first_sig.clone();
                                        e_studio.update(cx, |this, cx| {
                                            if let Some(s) = this.active_signature(cx).or(fallback) {
                                                this.load_sig_into_studio(&s, window, cx);
                                            }
                                            this.show_sig_studio = !this.show_sig_studio;
                                            cx.notify();
                                        });
                                    }),
                            )
                        })
                    })
                    .child({
                        let e = entity.clone();
                        TabBar::new("composer-mode-tabs")
                            .segmented()
                            .xsmall()
                            .selected_index(self.view_mode.index())
                            .on_click(move |&idx, _, cx| {
                                e.update(cx, |this, cx| {
                                    this.view_mode = ComposerViewMode::from_index(idx);
                                    this.preview_rev = this.preview_rev.wrapping_add(1);
                                    cx.notify();
                                });
                            })
                            .children([
                                Tab::new().label("Write"),
                                Tab::new().label("Split"),
                                Tab::new().label("Preview"),
                            ])
                    }),
            );

        // Inline Signature Studio panel (create / customize / save reusable fancy signatures)
        let sig_studio = if self.show_sig_studio {
            let e_new = entity.clone();
            let e_save = entity.clone();
            let e_del = entity.clone();
            let e_close = entity.clone();
            let draft_sig = self.studio_draft_signature(cx);

            let mut style_row = row_bond(&tokens);
            for st in SignatureStyle::ALL {
                let e_st = entity.clone();
                style_row = style_row.child(action_btn(
                    ("sig-style", st as usize),
                    &tokens,
                    ButtonTone::Secondary,
                    None,
                    Some(st.label()),
                    None,
                    self.sig_edit_style == st,
                    move |_, cx| {
                        e_st.update(cx, |this, cx| {
                            this.sig_edit_style = st;
                            cx.notify();
                        });
                    },
                ));
            }

            let mut color_row = row_bond(&tokens);
            for (idx, hex_str) in SIG_ACCENT_HEXES.iter().enumerate() {
                let swatch = parse_css_color(hex_str).unwrap_or(tokens.accent);
                let active = self.sig_edit_accent.eq_ignore_ascii_case(hex_str);
                let e_col = entity.clone();
                let h = (*hex_str).to_owned();
                color_row = color_row.child(
                    div()
                        .id(("sig-color", idx))
                        .w(px(20.0))
                        .h(px(20.0))
                        .rounded(px(RADIUS_PILL))
                        .bg(swatch)
                        .border_2()
                        .border_color(if active {
                            tokens.text_primary
                        } else {
                            tokens.border
                        })
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            let h = h.clone();
                            e_col.update(cx, |this, cx| {
                                this.sig_edit_accent = h;
                                cx.notify();
                            });
                        }),
                );
            }

            Some(
                div()
                    .w_full()
                    .px(px(SP_12))
                    .py(px(SP_8))
                    .bg(tokens.surface(SurfaceLayer::Layer1))
                    .flex()
                    .flex_col()
                    .gap(px(SP_6))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                row_peer(&tokens)
                                    .child(icons::icon(icons::sparkles(), 14.0, tokens.accent))
                                    .child(
                                        div()
                                            .text_size(px(tokens.text(TYPE_TITLE_S)))
                                            .font_weight(WEIGHT_BOLD)
                                            .text_color(tokens.text_primary)
                                            .child("Signature Studio"),
                                    )
                                    .child(style_row),
                            )
                            .child(
                                row_bond(&tokens)
                                    .child(
                                        kit_btn(
                                            "sig-studio-new",
                                            ButtonTone::Secondary,
                                            Some(icons::compose()),
                                            Some("New"),
                                            Some("Create a fresh signature preset"),
                                        )
                                        .xsmall()
                                        .on_click(move |_, window, cx| {
                                            e_new.update(cx, |this, cx| {
                                                let id = format!(
                                                    "sig-{}",
                                                    std::time::SystemTime::now()
                                                        .duration_since(std::time::UNIX_EPOCH)
                                                        .map(|d| d.as_secs())
                                                        .unwrap_or(1)
                                                );
                                                let fresh = EmailSignature {
                                                    id,
                                                    name: "New Signature".into(),
                                                    ..EmailSignature::default()
                                                };
                                                this.load_sig_into_studio(&fresh, window, cx);
                                                cx.notify();
                                            });
                                        }),
                                    )
                                    .child(
                                        kit_btn(
                                            "sig-studio-close",
                                            ButtonTone::Quiet,
                                            Some(icons::close()),
                                            None,
                                            Some("Close Signature Studio"),
                                        )
                                        .xsmall()
                                        .on_click(move |_, _, cx| {
                                            e_close.update(cx, |this, cx| {
                                                this.show_sig_studio = false;
                                                cx.notify();
                                            });
                                        }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .gap(px(SP_6))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(180.0))
                                    .px(px(SP_8))
                                    .rounded(px(RADIUS_MD))
                                    .bg(tokens.surface(SurfaceLayer::Layer2))
                                    .border_1()
                                    .border_color(tokens.border)
                                    .child(Input::new(&self.sig_name_input).appearance(false).bordered(false)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(180.0))
                                    .px(px(SP_8))
                                    .rounded(px(RADIUS_MD))
                                    .bg(tokens.surface(SurfaceLayer::Layer2))
                                    .border_1()
                                    .border_color(tokens.border)
                                    .child(Input::new(&self.sig_full_name_input).appearance(false).bordered(false)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(180.0))
                                    .px(px(SP_8))
                                    .rounded(px(RADIUS_MD))
                                    .bg(tokens.surface(SurfaceLayer::Layer2))
                                    .border_1()
                                    .border_color(tokens.border)
                                    .child(Input::new(&self.sig_role_input).appearance(false).bordered(false)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(180.0))
                                    .px(px(SP_8))
                                    .rounded(px(RADIUS_MD))
                                    .bg(tokens.surface(SurfaceLayer::Layer2))
                                    .border_1()
                                    .border_color(tokens.border)
                                    .child(Input::new(&self.sig_company_input).appearance(false).bordered(false)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(180.0))
                                    .px(px(SP_8))
                                    .rounded(px(RADIUS_MD))
                                    .bg(tokens.surface(SurfaceLayer::Layer2))
                                    .border_1()
                                    .border_color(tokens.border)
                                    .child(Input::new(&self.sig_website_input).appearance(false).bordered(false)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(180.0))
                                    .px(px(SP_8))
                                    .rounded(px(RADIUS_MD))
                                    .bg(tokens.surface(SurfaceLayer::Layer2))
                                    .border_1()
                                    .border_color(tokens.border)
                                    .child(Input::new(&self.sig_tagline_input).appearance(false).bordered(false)),
                            ),
                    )
                    .when(self.sig_edit_style == SignatureStyle::CustomHtml, |el| {
                        el.child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_size(px(tokens.text(TYPE_DETAIL)))
                                        .text_color(tokens.text_muted)
                                        .child("Custom HTML/CSS Footer Source (supports inline CSS, tables, images & data-URI logos):"),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .rounded(px(RADIUS_MD))
                                        .bg(tokens.surface(SurfaceLayer::Layer2))
                                        .border_1()
                                        .border_color(tokens.border)
                                        .child(
                                            Textarea::new(&self.sig_raw_html_input)
                                                .appearance(false)
                                                .bordered(false)
                                                .h(px(96.0)),
                                        ),
                                ),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(SP_8))
                            .child(
                                row_peer(&tokens)
                                    .child(
                                        div()
                                            .text_size(px(tokens.text(TYPE_DETAIL)))
                                            .text_color(tokens.text_muted)
                                            .child("Accent:"),
                                    )
                                    .child(color_row),
                            )
                            .child(
                                row_bond(&tokens)
                                    .child(
                                        kit_btn(
                                            "sig-studio-delete",
                                            ButtonTone::Negative,
                                            Some(icons::trash()),
                                            Some("Delete"),
                                            Some("Delete this signature"),
                                        )
                                        .xsmall()
                                        .on_click(move |_, _, cx| {
                                            e_del.update(cx, |this, cx| {
                                                let id = this.sig_edit_id.clone();
                                                this.store.update(cx, |s, cx| {
                                                    s.delete_signature(&id);
                                                    cx.notify();
                                                });
                                                if this.signature_id.as_deref() == Some(id.as_str()) {
                                                    this.signature_id = this
                                                        .store
                                                        .read(cx)
                                                        .signatures()
                                                        .first()
                                                        .map(|s| s.id.clone());
                                                }
                                                this.show_sig_studio = false;
                                                cx.notify();
                                            });
                                        }),
                                    )
                                    .child(
                                        kit_btn(
                                            "sig-studio-save",
                                            ButtonTone::Accent,
                                            Some(icons::check()),
                                            Some("Save & Use"),
                                            Some("Save signature and set default for this account"),
                                        )
                                        .xsmall()
                                        .on_click(move |_, _, cx| {
                                            let sig = draft_sig.clone();
                                            e_save.update(cx, |this, cx| {
                                                let id = sig.id.clone();
                                                let acc = this.account_id.clone();
                                                this.store.update(cx, |s, cx| {
                                                    s.save_signature(sig);
                                                    s.set_default_signature(&acc, Some(id.clone()));
                                                    cx.notify();
                                                });
                                                this.signature_id = Some(id);
                                                this.show_sig_studio = false;
                                                this.preview_rev = this.preview_rev.wrapping_add(1);
                                                cx.notify();
                                            });
                                        }),
                                    ),
                            ),
                    ),
            )
        } else {
            None
        };

        // Attachment chip strip
        let attachment_strip = if self.attachments.is_empty() {
            None
        } else {
            let mut strip = div()
                .w_full()
                .px(px(tokens.pad_x() + 4.0))
                .py(px(SP_6))
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(SP_6));
            for (idx, path_str) in self.attachments.iter().enumerate() {
                let path = Path::new(path_str);
                let fname = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(path_str)
                    .to_owned();
                let size_lbl = std::fs::metadata(path)
                    .map(|m| format_bytes(m.len() as usize))
                    .unwrap_or_default();
                let e_rm = entity.clone();
                let p_rm = path_str.clone();
                strip = strip.child(
                    div()
                        .px(px(SP_8))
                        .py(px(3.0))
                        .rounded(px(RADIUS_PILL))
                        .bg(tokens.surface(SurfaceLayer::Layer1))
                        .border_1()
                        .border_color(tokens.border)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(SP_4))
                        .child(icons::icon(icons::attachment(), 12.0, tokens.text_muted))
                        .child(
                            div()
                                .text_size(px(tokens.text(TYPE_DETAIL)))
                                .font_weight(WEIGHT_MEDIUM)
                                .text_color(tokens.text_primary)
                                .child(fname),
                        )
                        .when(!size_lbl.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_size(px(tokens.text(TYPE_DETAIL)))
                                    .text_color(tokens.text_muted)
                                    .child(size_lbl),
                            )
                        })
                        .child(
                            kit_btn(
                                ("att-rm", idx),
                                ButtonTone::Quiet,
                                Some(icons::close()),
                                None,
                                Some("Remove attachment"),
                            )
                            .xsmall()
                            .on_click(move |_, _, cx| {
                                let p = p_rm.clone();
                                e_rm.update(cx, |this, cx| {
                                    this.attachments.retain(|x| x != &p);
                                    cx.notify();
                                });
                            }),
                        ),
                );
            }
            Some(strip)
        };

        // Main editor body: Write | Split Live (async off-thread debounced Blitz HTML) | Full Preview
        // Typing in Split mode stays locked at 120+ FPS because Blitz renders off the UI thread.
        let schedule_preview = |preview_w: f32, this: &mut Self, cx: &mut Context<Self>| {
            let raw_body = this.body_input.read(cx).value().to_string();
            let merged_body = if let Some(first) = parsed_mass.first() {
                apply_merge_vars(&raw_body, first)
            } else {
                raw_body
            };
            let preview_html =
                compose_rich_to_html(&merged_body, &this.rich_options(), active_sig.as_ref());
            let theme = tokens.blitz_theme();
            let scale = window.scale_factor();
            let key = blitz_cache_key(&preview_html, preview_w, scale, 1.0, true, false, theme);
            if this.preview_cache_key != key {
                this.preview_cache_key = key;
                if let Some(hit) = lookup_cached_snapshot(key) {
                    this.preview_tiles = hit.tiles;
                    this._preview_task = None;
                } else {
                    let bg = cx.background_executor().clone();
                    let debounce_ms = if this.preview_tiles.is_empty() { 0 } else { 85 };
                    this._preview_task = Some(cx.spawn(async move |entity, cx| {
                        if debounce_ms > 0 {
                            bg.timer(Duration::from_millis(debounce_ms)).await;
                        }
                        let tiles = bg
                            .spawn(async move {
                                render_static_preview_tiles(
                                    &preview_html,
                                    preview_w,
                                    scale,
                                    false,
                                    theme,
                                )
                            })
                            .await;
                        let _ = entity.update(cx, |view, cx| {
                            if view.preview_cache_key == key {
                                view.preview_tiles = tiles;
                                cx.notify();
                            }
                        });
                    }));
                }
            }
            let tiles = this.preview_tiles.clone();
            div()
                .id("composer-preview-scroll")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .p(px(SP_12))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .rounded(px(RADIUS_MD))
                        .border_1()
                        .border_color(tokens.border)
                        .overflow_hidden()
                        .children(tiles.into_iter().map(|tile| {
                            gpui_kit::img(tile.image)
                                .w(px(tile.css_w))
                                .h(px(tile.css_h))
                        })),
                )
        };

        let editor_area = match self.view_mode {
            ComposerViewMode::Preview => {
                schedule_preview((dialog_w - 48.0).clamp(360.0, 820.0), self, cx)
            }
            ComposerViewMode::SplitLive => {
                let half_w = ((dialog_w - 64.0) * 0.5).clamp(280.0, 560.0);
                let preview_pane = schedule_preview(half_w, self, cx);
                div()
                    .id("composer-split-live")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_row()
                    .child(
                        div()
                            .id("composer-write-half")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .px(px(tokens.pad_x() + 4.0))
                            .py(px(SP_8))
                            .border_r_1()
                            .border_color(tokens.border)
                            .child(
                                Textarea::new(&self.body_input)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(px(300.0)),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(preview_pane),
                    )
            }
            ComposerViewMode::Write => {
                let sig_card = active_sig
                    .as_ref()
                    .map(|sig| render_signature_preview(&tokens, sig, entity.clone()));
                div()
                    .id("composer-write-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .px(px(tokens.pad_x() + 4.0))
                    .py(px(SP_8))
                    .flex()
                    .flex_col()
                    .gap(px(SP_8))
                    .child(
                        Textarea::new(&self.body_input)
                            .appearance(false)
                            .bordered(false)
                            .h(px(230.0)),
                    )
                    .when_some(sig_card, |el, card| el.child(card))
            }
        };

        div()
            .id("composer-backdrop")
            .absolute()
            .inset_0()
            .p(px(SP_12))
            .flex()
            .items_center()
            .justify_center()
            .bg(tokens.active_bg)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::Discard)))
            .child(motion::reveal_modal(
                container_card(&tokens, SurfaceLayer::Elevated)
                    .id("composer-modal")
                    .w(px(dialog_w))
                    .h(px(dialog_h))
                    .max_h(px(dialog_h))
                    .p_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    // Header bar with Title + From account selector + Cc/Bcc + Close
                    .child(
                        toolbar_bar(&tokens)
                            .flex_shrink_0()
                            .child(
                                row_peer(&tokens)
                                    .child(
                                        div()
                                            .text_size(px(tokens.text(TYPE_TITLE_M)))
                                            .font_weight(WEIGHT_BOLD)
                                            .text_color(tokens.text_primary)
                                            .child(title),
                                    )
                                    .when(!accounts.is_empty(), |el| {
                                        let accts = accounts.clone();
                                        let cur_id = self.account_id.clone();
                                        let e_acc = entity.clone();
                                        el.child(
                                            kit_btn(
                                                "composer-from-picker",
                                                ButtonTone::Secondary,
                                                Some(icons::user()),
                                                Some(&active_account_label),
                                                Some("Choose sending account"),
                                            )
                                            .xsmall()
                                            .dropdown_caret(true)
                                            .dropdown_menu(move |mut menu, _window, _cx| {
                                                for acct in &accts {
                                                    let aid = acct.id.clone();
                                                    let checked = cur_id == acct.id;
                                                    let e_set = e_acc.clone();
                                                    let lbl = format!("{} · {}", acct.label, acct.email);
                                                    menu = menu.item(
                                                        PopupMenuItem::new(lbl)
                                                            .checked(checked)
                                                            .on_click(move |_, _, cx| {
                                                                let id = aid.clone();
                                                                e_set.update(cx, |this, cx| {
                                                                    this.account_id = id.clone();
                                                                    let store_r = this.store.read(cx);
                                                                    this.signature_id = store_r
                                                                        .default_signature_for(&id)
                                                                        .map(|s| s.id.clone());
                                                                    let default_tpl = store_r
                                                                        .default_snippet_for(&id)
                                                                        .cloned();
                                                                    let _ = store_r;
                                                                    if this.body_input.read(cx).value().trim().is_empty()
                                                                        && let Some(tpl) = default_tpl
                                                                    {
                                                                        this.align = tpl.align;
                                                                        this.font = tpl.font;
                                                                        if tpl.font_size_px >= 11 {
                                                                            this.font_size_px = tpl.font_size_px.clamp(12, 22);
                                                                        }
                                                                    }
                                                                    this.preview_rev = this.preview_rev.wrapping_add(1);
                                                                    cx.notify();
                                                                });
                                                            }),
                                                    );
                                                }
                                                menu
                                            }),
                                        )
                                    }),
                            )
                            .child(
                                row_bond(&tokens)
                                    .child({
                                        let e = entity.clone();
                                        kit_btn(
                                            "composer-cc-toggle",
                                            ButtonTone::Quiet,
                                            None,
                                            Some(if self.show_cc_bcc { "Hide Cc" } else { "Cc / Bcc" }),
                                            Some("Toggle Cc and Bcc fields"),
                                        )
                                        .xsmall()
                                        .selected(self.show_cc_bcc)
                                        .on_click(move |_, _, cx| {
                                            e.update(cx, |this, cx| {
                                                this.show_cc_bcc = !this.show_cc_bcc;
                                                cx.notify();
                                            });
                                        })
                                    })
                                    .child({
                                        let e = entity.clone();
                                        let mass = self.mass_mode;
                                        action_btn(
                                            "composer-mass-toggle",
                                            &tokens,
                                            ButtonTone::Secondary,
                                            None,
                                            Some(if mass { "Mass Send ✓" } else { "Mass Send" }),
                                            Some("Individualized 1:1 mail-merge with {{first_name}}"),
                                            mass,
                                            move |_, cx| {
                                                e.update(cx, |this, cx| {
                                                    this.mass_mode = !this.mass_mode;
                                                    if this.mass_mode {
                                                        this.view_mode = ComposerViewMode::SplitLive;
                                                    }
                                                    cx.notify();
                                                });
                                            },
                                        )
                                    })
                                    .child({
                                        let e = entity.clone();
                                        kit_btn(
                                            "composer-close",
                                            ButtonTone::Quiet,
                                            Some(icons::close()),
                                            None,
                                            Some("Discard (Esc)"),
                                        )
                                        .xsmall()
                                        .on_click(move |_, _, cx| {
                                            e.update(cx, |_, cx| cx.emit(ComposerEvent::Discard));
                                        })
                                    }),
                            ),
                    )
                    .child(hairline_h(&tokens))
                    // Optional Agent Draft Review context banner
                    .when_some(self.agent_note.clone(), |el, note| {
                        let e_disc = entity.clone();
                        let aid = self.agent_draft_id.clone();
                        el.child(
                            div()
                                .w_full()
                                .px(px(SP_12))
                                .py(px(SP_6))
                                .bg(tokens.accent_soft)
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(SP_8))
                                .child(
                                    row_peer(&tokens)
                                        .child(icons::icon(icons::sparkles(), 14.0, tokens.accent))
                                        .child(
                                            div()
                                                .text_size(px(tokens.text(TYPE_DETAIL)))
                                                .text_color(tokens.text_primary)
                                                .child(format!("Agent Draft: {note}")),
                                        ),
                                )
                                .when_some(aid, |r, id| {
                                    r.child(
                                        kit_btn(
                                            "discard-agent-draft",
                                            ButtonTone::Quiet,
                                            None,
                                            Some("Delete Draft"),
                                            None,
                                        )
                                        .xsmall()
                                        .on_click(move |_, _, cx| {
                                            let id = id.clone();
                                            e_disc.update(cx, |this, cx| {
                                                this.store.update(cx, |s, cx| {
                                                    s.discard_agent_draft(&id);
                                                    cx.notify();
                                                });
                                                cx.emit(ComposerEvent::Discard);
                                            });
                                        }),
                                    )
                                }),
                        )
                        .child(hairline_h(&tokens))
                    })
                    // Compact recipient OR Mass Mail-Merge recipients box
                    .when(!self.mass_mode, |el| {
                        el.child(field_row(&tokens, "To", &self.to_input))
                            .child(hairline_h(&tokens))
                    })
                    .when(self.mass_mode, |el| {
                        let e_var = entity.clone();
                        el.child(
                            div()
                                .w_full()
                                .px(px(SP_12))
                                .py(px(SP_6))
                                .bg(tokens.surface(SurfaceLayer::Layer1))
                                .flex()
                                .flex_col()
                                .gap(px(SP_4))
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(tokens.text(TYPE_DETAIL)))
                                                .font_weight(WEIGHT_MEDIUM)
                                                .text_color(tokens.text_secondary)
                                                .child(format!(
                                                    "Mass Recipients ({} parsed · individualized private 1:1 emails)",
                                                    parsed_mass.len()
                                                )),
                                        )
                                        .child(
                                            kit_btn(
                                                "insert-merge-name",
                                                ButtonTone::Secondary,
                                                None,
                                                Some("+ {{first_name}}"),
                                                Some("Insert recipient first-name merge variable"),
                                            )
                                            .xsmall()
                                            .on_click(move |_, window, cx| {
                                                e_var.update(cx, |this, cx| {
                                                    this.append_snippet("{{first_name}}", window, cx);
                                                });
                                            }),
                                        ),
                                )
                                .child(
                                    Textarea::new(&self.mass_recipients_input)
                                        .h(px(68.0)),
                                ),
                        )
                        .child(hairline_h(&tokens))
                    })
                    .when(self.show_cc_bcc, |el| {
                        el.child(field_row(&tokens, "Cc", &self.cc_input))
                            .child(hairline_h(&tokens))
                            .child(field_row(&tokens, "Bcc", &self.bcc_input))
                            .child(hairline_h(&tokens))
                    })
                    .child(field_row(&tokens, "Subject", &self.subject_input))
                    .child(hairline_h(&tokens))
                    // Formatting + Signature + Preview bar
                    .child(format_toolbar)
                    .child(hairline_h(&tokens))
                    .when_some(sig_studio, |el, panel| {
                        el.child(panel).child(hairline_h(&tokens))
                    })
                    .when(self.show_tpl_save, |el| {
                        let e_def = entity.clone();
                        let e_save_tpl = entity.clone();
                        let e_cancel_tpl = entity.clone();
                        let make_def = self.tpl_save_default;
                        el.child(
                            div()
                                .w_full()
                                .px(px(SP_12))
                                .py(px(SP_8))
                                .bg(tokens.surface(SurfaceLayer::Layer1))
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(px(SP_8))
                                .child(
                                    div()
                                        .text_size(px(tokens.text(TYPE_DETAIL)))
                                        .font_weight(WEIGHT_BOLD)
                                        .text_color(tokens.text_primary)
                                        .child("Save Reusable Body:"),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(200.0))
                                        .px(px(SP_8))
                                        .rounded(px(RADIUS_MD))
                                        .bg(tokens.surface(SurfaceLayer::Layer2))
                                        .border_1()
                                        .border_color(tokens.border)
                                        .child(
                                            Input::new(&self.tpl_save_name_input)
                                                .appearance(false)
                                                .bordered(false),
                                        ),
                                )
                                .child(action_btn(
                                    "tpl-save-default-toggle",
                                    &tokens,
                                    ButtonTone::Secondary,
                                    None,
                                    Some(if make_def {
                                        "Auto-fill for this account ✓"
                                    } else {
                                        "Auto-fill on Compose"
                                    }),
                                    Some("Automatically pre-fill this body every time you compose from this account"),
                                    make_def,
                                    move |_, cx| {
                                        e_def.update(cx, |this, cx| {
                                            this.tpl_save_default = !this.tpl_save_default;
                                            cx.notify();
                                        });
                                    },
                                ))
                                .child(
                                    kit_btn(
                                        "tpl-save-commit",
                                        ButtonTone::Accent,
                                        Some(icons::check()),
                                        Some("Save Template"),
                                        Some("Save current body + formatting as reusable template"),
                                    )
                                    .xsmall()
                                    .on_click(move |_, window, cx| {
                                        e_save_tpl.update(cx, |this, cx| {
                                            let raw_name = this
                                                .tpl_save_name_input
                                                .read(cx)
                                                .value()
                                                .trim()
                                                .to_owned();
                                            let name = if raw_name.is_empty() {
                                                "Reusable Body".to_owned()
                                            } else {
                                                raw_name
                                            };
                                            let id = format!(
                                                "tpl-{}",
                                                std::time::SystemTime::now()
                                                    .duration_since(std::time::UNIX_EPOCH)
                                                    .map(|d| d.as_secs())
                                                    .unwrap_or(1)
                                            );
                                            let tpl = QuickSnippet {
                                                id: id.clone(),
                                                name,
                                                subject: this.subject_input.read(cx).value().to_string(),
                                                body: this.body_input.read(cx).value().to_string(),
                                                align: this.align,
                                                font: this.font,
                                                font_size_px: this.font_size_px,
                                                text_color_hex: this.text_color_hex.clone(),
                                            };
                                            let acc = this.account_id.clone();
                                            let set_def = this.tpl_save_default;
                                            this.store.update(cx, |s, cx| {
                                                s.save_snippet(tpl);
                                                if set_def {
                                                    s.set_default_snippet(&acc, Some(id));
                                                }
                                                cx.notify();
                                            });
                                            this.tpl_save_name_input
                                                .update(cx, |i, cx| i.set_value("", window, cx));
                                            this.show_tpl_save = false;
                                            this.tpl_save_default = false;
                                            cx.notify();
                                        });
                                    }),
                                )
                                .child(
                                    kit_btn(
                                        "tpl-save-cancel",
                                        ButtonTone::Quiet,
                                        Some(icons::close()),
                                        None,
                                        Some("Cancel"),
                                    )
                                    .xsmall()
                                    .on_click(move |_, _, cx| {
                                        e_cancel_tpl.update(cx, |this, cx| {
                                            this.show_tpl_save = false;
                                            cx.notify();
                                        });
                                    }),
                                ),
                        )
                        .child(hairline_h(&tokens))
                    })
                    .when_some(attachment_strip, |el, strip| {
                        el.child(strip).child(hairline_h(&tokens))
                    })
                    // Scrollable body / live preview
                    .child(editor_area)
                    // Inline validation banner
                    .when_some(self.error_message.as_ref(), |el, msg| {
                        el.child(
                            div()
                                .mx(px(SP_12))
                                .mb(px(SP_6))
                                .px(px(SP_12))
                                .py(px(SP_6))
                                .rounded(px(RADIUS_MD))
                                .bg(tokens.negative_soft)
                                .text_color(tokens.negative)
                                .text_size(px(tokens.text(TYPE_BODY_S)))
                                .child(msg.clone()),
                        )
                    })
                    // Optional Send Later preset strip
                    .when(self.show_send_later_menu, |el| {
                        let mut strip = div()
                            .w_full()
                            .px(px(SP_12))
                            .py(px(SP_6))
                            .bg(tokens.surface(SurfaceLayer::Layer1))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(SP_6))
                            .child(
                                div()
                                    .text_size(px(tokens.text(TYPE_DETAIL)))
                                    .font_weight(WEIGHT_MEDIUM)
                                    .text_color(tokens.text_muted)
                                    .child("Send later:"),
                            );

                        let e_now = entity.clone();
                        strip = strip.child(action_btn(
                            "send-later-now",
                            &tokens,
                            ButtonTone::Secondary,
                            None,
                            Some("Send now"),
                            None,
                            self.send_later.is_none(),
                            move |_, cx| {
                                e_now.update(cx, |this, cx| {
                                    this.send_later = None;
                                    this.show_send_later_menu = false;
                                    cx.notify();
                                });
                            },
                        ));

                        for preset in SendLaterPreset::ALL {
                            let e_p = entity.clone();
                            let active = self.send_later == Some(preset);
                            strip = strip.child(action_btn(
                                ("send-later-preset", preset as usize),
                                &tokens,
                                ButtonTone::Secondary,
                                None,
                                Some(preset.label()),
                                None,
                                active,
                                move |_, cx| {
                                    e_p.update(cx, |this, cx| {
                                        this.send_later = Some(preset);
                                        this.show_send_later_menu = false;
                                        cx.notify();
                                    });
                                },
                            ));
                        }
                        el.child(hairline_h(&tokens)).child(strip)
                    })
                    .child(hairline_h(&tokens))
                    // Footer actions (Rule of One: Send is sole Accent CTA)
                    .child(
                        div()
                            .w_full()
                            .flex_shrink_0()
                            .px(px(SP_12))
                            .py(px(SP_8))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(SP_8))
                            .child(
                                row_peer(&tokens)
                                    .child({
                                        let e = entity.clone();
                                        action_btn(
                                            "composer-send",
                                            &tokens,
                                            ButtonTone::Accent,
                                            Some(icons::send()),
                                            Some(&send_label),
                                            Some("Ctrl+Enter"),
                                            false,
                                            move |_, cx| {
                                                e.update(cx, |this, cx| this.submit(false, cx));
                                            },
                                        )
                                    })
                                    .when(!self.mass_mode && self.in_reply_to.is_some(), |row| {
                                        let e = entity.clone();
                                        row.child(action_btn(
                                            "composer-send-archive",
                                            &tokens,
                                            ButtonTone::Secondary,
                                            Some(icons::archive()),
                                            Some("Send & Archive"),
                                            Some("Ctrl+Shift+Enter"),
                                            false,
                                            move |_, cx| {
                                                e.update(cx, |this, cx| this.submit(true, cx));
                                            },
                                        ))
                                    })
                                    .child({
                                        let e = entity.clone();
                                        action_btn(
                                            "composer-send-later",
                                            &tokens,
                                            ButtonTone::Secondary,
                                            Some(icons::clock()),
                                            Some("Send Later"),
                                            None,
                                            self.send_later.is_some() || self.show_send_later_menu,
                                            move |_, cx| {
                                                e.update(cx, |this, cx| {
                                                    this.show_send_later_menu =
                                                        !this.show_send_later_menu;
                                                    cx.notify();
                                                });
                                            },
                                        )
                                    })
                                    .child({
                                        let e = entity.clone();
                                        let active = self.remind_if_no_reply;
                                        let label = if let Some(lbl) = &self.remind_preset_label
                                            && active
                                        {
                                            format!("Remind ({lbl})")
                                        } else if active {
                                            "Remind (3d)".into()
                                        } else {
                                            "Remind if no reply".into()
                                        };
                                        kit_btn(
                                            "composer-remind-pill",
                                            ButtonTone::Secondary,
                                            Some(icons::bell()),
                                            Some(&label),
                                            Some("Auto-bump to Inbox if no reply arrives"),
                                        )
                                        .selected(active)
                                        .dropdown_caret(true)
                                        .dropdown_menu(move |mut menu, _window, _cx| {
                                            let presets: [(&str, &str); 5] = [
                                                ("In 1 day", "in 1 day"),
                                                ("In 3 days", "in 3 days"),
                                                ("In 1 week", "in 1 week"),
                                                ("Tomorrow 9am", "tomorrow 9am"),
                                                ("Next Monday 9am", "next monday 9am"),
                                            ];
                                            for (title, expr) in presets {
                                                let e_p = e.clone();
                                                let expr_s = expr.to_owned();
                                                let title_s = title.to_owned();
                                                menu = menu.item(
                                                    PopupMenuItem::new(title)
                                                        .icon(icons::bell())
                                                        .on_click(move |_, _, cx| {
                                                            let now = crate::store::triage::unix_now();
                                                            let parsed = crate::store::triage::parse_natural_datetime(&expr_s, now);
                                                            e_p.update(cx, |this, cx| {
                                                                this.remind_if_no_reply = true;
                                                                this.remind_at_ts = parsed.map(|(ts, _)| ts);
                                                                this.remind_preset_label = Some(title_s.clone());
                                                                cx.notify();
                                                            });
                                                        }),
                                                );
                                            }
                                            let e_off = e.clone();
                                            menu.separator().item(
                                                PopupMenuItem::new("Turn off reminder")
                                                    .icon(icons::close())
                                                    .on_click(move |_, _, cx| {
                                                        e_off.update(cx, |this, cx| {
                                                            this.remind_if_no_reply = false;
                                                            this.remind_at_ts = None;
                                                            this.remind_preset_label = None;
                                                            cx.notify();
                                                        });
                                                    }),
                                            )
                                        })
                                    })
                                    .when(self.remind_if_no_reply, |el| {
                                        let e = entity.clone();
                                        let custom_in = self.remind_custom_input.clone();
                                        el.child(
                                            div()
                                                .w(px(155.0))
                                                .child(
                                                    Input::new(&self.remind_custom_input)
                                                        .xsmall()
                                                        .appearance(true)
                                                        .bordered(true),
                                                ),
                                        )
                                        .child(
                                            kit_btn(
                                                "composer-remind-apply",
                                                ButtonTone::Quiet,
                                                Some(icons::check()),
                                                None,
                                                Some("Parse natural date (e.g. 'next tuesday 9am')"),
                                            )
                                            .xsmall()
                                            .on_click(move |_, _, cx| {
                                                let raw = custom_in.read(cx).value().to_string();
                                                let now = crate::store::triage::unix_now();
                                                if let Some((ts, nice)) = crate::store::triage::parse_natural_datetime(&raw, now) {
                                                    e.update(cx, |this, cx| {
                                                        this.remind_if_no_reply = true;
                                                        this.remind_at_ts = Some(ts);
                                                        this.remind_preset_label = Some(nice);
                                                        this.error_message = None;
                                                        cx.notify();
                                                    });
                                                } else {
                                                    e.update(cx, |this, cx| {
                                                        this.error_message = Some(
                                                            "Try e.g. 'next tuesday 9am', 'in 2 days', or 'tomorrow 8am'".into(),
                                                        );
                                                        cx.notify();
                                                    });
                                                }
                                            }),
                                        )
                                    }),
                            )
                            .child({
                                let e = entity.clone();
                                action_btn(
                                    "composer-discard",
                                    &tokens,
                                    ButtonTone::Quiet,
                                    Some(icons::trash()),
                                    Some("Discard"),
                                    None,
                                    false,
                                    move |_, cx| {
                                        e.update(cx, |_, cx| cx.emit(ComposerEvent::Discard));
                                    },
                                )
                            }),
                    ),
                "composer-modal-reveal",
                reduced,
            ))
    }
}
