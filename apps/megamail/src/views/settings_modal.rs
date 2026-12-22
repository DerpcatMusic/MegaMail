//! Spectrum 2 Settings modal (`Elevated`) with General (Theme, Density, Scale, Layout,
//! Reader, Privacy, Shortcuts), Spark-style per-account Signatures (including custom HTML
//! footers), and Reusable Email Body Templates — fully viewport-safe via intrinsic flex
//! + `min_h_0()` scrolling.

use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::Sizable as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};

use crate::store::{
    ComposeFont, Density, EmailSignature, LayoutMode, MailStore, QuickSnippet, ReaderMode,
    SignatureStyle, TextAlign, ThemePreset, UiScale,
};
use crate::ui::atoms::{
    action_btn, container_card, hairline_h, kbd_hint, kit_btn, pill_tag, row_bond, section_header,
};
use crate::ui::icons;
use crate::ui::motion;
use crate::ui::tokens::{
    ButtonTone, RADIUS_MD, RADIUS_PILL, S2Tokens, SP_4, SP_6, SP_8, SP_12, SP_16, SurfaceLayer,
    TYPE_BODY_S, TYPE_DETAIL, TYPE_TITLE_M, TYPE_TITLE_S, WEIGHT_BOLD, WEIGHT_MEDIUM,
    parse_css_color,
};

/// Events emitted by [`SettingsModal`].
#[derive(Clone, Debug)]
pub enum SettingsEvent {
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsTab {
    General,
    Signatures,
    Templates,
}

impl SettingsTab {
    fn index(self) -> usize {
        match self {
            SettingsTab::General => 0,
            SettingsTab::Signatures => 1,
            SettingsTab::Templates => 2,
        }
    }

    fn from_index(i: usize) -> Self {
        match i {
            1 => SettingsTab::Signatures,
            2 => SettingsTab::Templates,
            _ => SettingsTab::General,
        }
    }
}

pub struct SettingsModal {
    focus_handle: FocusHandle,
    store: Entity<MailStore>,
    tab: SettingsTab,
    // Spark-style Signature Editor state
    editing_sig_id: Option<String>,
    sig_style: SignatureStyle,
    sig_accent: String,
    sig_name_input: Entity<InputState>,
    sig_full_name_input: Entity<InputState>,
    sig_role_input: Entity<InputState>,
    sig_company_input: Entity<InputState>,
    sig_website_input: Entity<InputState>,
    sig_tagline_input: Entity<InputState>,
    sig_raw_html_input: Entity<TextareaState>,
    // Reusable Email Body Template Editor state
    editing_tpl_id: Option<String>,
    tpl_align: TextAlign,
    tpl_font: ComposeFont,
    tpl_name_input: Entity<InputState>,
    tpl_subject_input: Entity<InputState>,
    tpl_body_input: Entity<TextareaState>,
    _obs: Subscription,
}

impl EventEmitter<SettingsEvent> for SettingsModal {}

impl SettingsModal {
    pub fn new(store: Entity<MailStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let obs = cx.observe(&store, |_, _, cx| cx.notify());

        let sig_name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Signature name"));
        let sig_full_name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Full name"));
        let sig_role_input = cx.new(|cx| InputState::new(window, cx).placeholder("Role / title"));
        let sig_company_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Company / Studio"));
        let sig_website_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("website.com"));
        let sig_tagline_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Optional tagline"));
        let sig_raw_html_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("<table>...</table> — paste full HTML/CSS footer with logos")
        });

        let tpl_name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Template name"));
        let tpl_subject_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Default subject (optional)"));
        let tpl_body_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Write reusable Markdown, :::center / :::card blocks, or full HTML/CSS…")
        });

        Self {
            focus_handle,
            store,
            tab: SettingsTab::General,
            editing_sig_id: None,
            sig_style: SignatureStyle::AccentBar,
            sig_accent: "#4F46E5".into(),
            sig_name_input,
            sig_full_name_input,
            sig_role_input,
            sig_company_input,
            sig_website_input,
            sig_tagline_input,
            sig_raw_html_input,
            editing_tpl_id: None,
            tpl_align: TextAlign::Left,
            tpl_font: ComposeFont::Sans,
            tpl_name_input,
            tpl_subject_input,
            tpl_body_input,
            _obs: obs,
        }
    }

    fn load_sig_editor(&mut self, sig: &EmailSignature, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_sig_id = Some(sig.id.clone());
        self.sig_style = sig.style;
        self.sig_accent = sig.accent_hex.clone();
        let (n, f, r, c, w, t, h) = (
            sig.name.clone(),
            sig.full_name.clone(),
            sig.role.clone(),
            sig.company.clone(),
            sig.website.clone(),
            sig.tagline.clone(),
            sig.raw_html.clone(),
        );
        self.sig_name_input.update(cx, |i, cx| i.set_value(n, window, cx));
        self.sig_full_name_input.update(cx, |i, cx| i.set_value(f, window, cx));
        self.sig_role_input.update(cx, |i, cx| i.set_value(r, window, cx));
        self.sig_company_input.update(cx, |i, cx| i.set_value(c, window, cx));
        self.sig_website_input.update(cx, |i, cx| i.set_value(w, window, cx));
        self.sig_tagline_input.update(cx, |i, cx| i.set_value(t, window, cx));
        self.sig_raw_html_input.update(cx, |i, cx| i.set_value(h, window, cx));
    }

    fn load_tpl_editor(&mut self, tpl: &QuickSnippet, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_tpl_id = Some(tpl.id.clone());
        self.tpl_align = tpl.align;
        self.tpl_font = tpl.font;
        let (n, s, b) = (tpl.name.clone(), tpl.subject.clone(), tpl.body.clone());
        self.tpl_name_input.update(cx, |i, cx| i.set_value(n, window, cx));
        self.tpl_subject_input.update(cx, |i, cx| i.set_value(s, window, cx));
        self.tpl_body_input.update(cx, |i, cx| i.set_value(b, window, cx));
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            cx.emit(SettingsEvent::Close);
        }
    }
}

impl Focusable for SettingsModal {
    fn focus_handle(&self, _cx: &gpui_kit::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn setting_row(
    tokens: &S2Tokens,
    title: &str,
    description: &str,
    control: impl IntoElement,
) -> gpui_kit::Div {
    div()
        .w_full()
        .py(px(tokens.sp(SP_8)))
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(SP_12))
        .child(
            div()
                .flex_1()
                .min_w(px(220.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(tokens.text(TYPE_BODY_S)))
                        .font_weight(WEIGHT_MEDIUM)
                        .text_color(tokens.text_primary)
                        .child(title.to_owned()),
                )
                .child(
                    div()
                        .text_size(px(tokens.text(TYPE_DETAIL)))
                        .text_color(tokens.text_muted)
                        .child(description.to_owned()),
                ),
        )
        .child(div().flex_shrink_0().child(control))
}

impl Render for SettingsModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store_r = self.store.read(cx);
        let prefs = store_r.prefs().clone();
        let accounts = store_r.accounts().to_vec();
        let signatures = store_r.signatures().to_vec();
        let snippets = store_r.snippets().to_vec();
        let acct_sig_defaults: Vec<(String, Option<String>)> = accounts
            .iter()
            .map(|a| {
                (
                    a.id.clone(),
                    store_r.default_signature_for(&a.id).map(|s| s.id.clone()),
                )
            })
            .collect();
        let acct_tpl_defaults: Vec<(String, Option<String>)> = accounts
            .iter()
            .map(|a| {
                (
                    a.id.clone(),
                    store_r.default_snippet_for(&a.id).map(|s| s.id.clone()),
                )
            })
            .collect();
        let _ = store_r;

        let tokens = S2Tokens::from_prefs(window, &prefs);
        let store_handle = self.store.clone();
        let modal = cx.entity();

        // Viewport-responsive dialog size so Settings is NEVER cropped on small or large windows.
        let vp = window.viewport_size();
        let dialog_w = (f32::from(vp.width) - 64.0).clamp(480.0, 780.0);
        let dialog_max_h = (f32::from(vp.height) - 64.0).clamp(400.0, 840.0);

        // Theme Preset swatch cards (Spectrum / Superhuman / Paper / Midnight)
        let theme_cards = {
            let mut row = div()
                .w_full()
                .py(px(SP_6))
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(SP_8));
            for preset in ThemePreset::ALL {
                let active = prefs.theme_preset == preset;
                let (l1, l2, acc) = S2Tokens::preset_swatch(tokens.mode, preset);
                let sh = store_handle.clone();
                let hover_bg = tokens.hover_bg;
                row = row.child(
                    div()
                        .id(("settings-preset", preset as usize))
                        .flex_1()
                        .min_w(px(130.0))
                        .p(px(SP_8))
                        .rounded(px(RADIUS_MD))
                        .border_1()
                        .border_color(if active { tokens.accent } else { tokens.border })
                        .bg(if active {
                            tokens.selected_bg
                        } else {
                            tokens.surface(SurfaceLayer::Layer1)
                        })
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(move |_, _, cx| {
                            sh.update(cx, |s, cx| {
                                s.set_theme_preset(preset);
                                cx.notify();
                            });
                        })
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
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .w(px(14.0))
                                                .h(px(14.0))
                                                .rounded(px(RADIUS_PILL))
                                                .bg(l1)
                                                .border_1()
                                                .border_color(tokens.border_strong),
                                        )
                                        .child(
                                            div()
                                                .w(px(14.0))
                                                .h(px(14.0))
                                                .rounded(px(RADIUS_PILL))
                                                .bg(l2)
                                                .border_1()
                                                .border_color(tokens.border_strong),
                                        )
                                        .child(
                                            div()
                                                .w(px(14.0))
                                                .h(px(14.0))
                                                .rounded(px(RADIUS_PILL))
                                                .bg(acc),
                                        ),
                                )
                                .when(active, |el| {
                                    el.child(icons::icon(icons::check(), 13.0, tokens.accent))
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(1.0))
                                .child(
                                    div()
                                        .text_size(px(tokens.text(TYPE_BODY_S)))
                                        .font_weight(WEIGHT_BOLD)
                                        .text_color(tokens.text_primary)
                                        .child(preset.label()),
                                )
                                .child(
                                    div()
                                        .text_size(px(tokens.text(TYPE_DETAIL)))
                                        .text_color(tokens.text_muted)
                                        .child(preset.subtitle()),
                                ),
                        ),
                );
            }
            row
        };

        // Appearance segmented pills (System / Light / Dark)
        let appearance_control = {
            let mut row = div().flex().flex_row().items_center().gap(px(SP_4));
            for (idx, (label, target)) in [
                ("System", None),
                ("Light", Some(false)),
                ("Dark", Some(true)),
            ]
            .into_iter()
            .enumerate()
            {
                let sh = store_handle.clone();
                row = row.child(action_btn(
                    ("settings-theme", idx),
                    &tokens,
                    ButtonTone::Secondary,
                    None,
                    Some(label),
                    None,
                    prefs.dark_mode == target,
                    move |_, cx| {
                        sh.update(cx, |s, cx| {
                            s.set_dark_mode(target);
                            cx.notify();
                        });
                    },
                ));
            }
            row
        };

        // Density segmented pills (Compact / Comfortable / Spacious)
        let density_control = {
            let mut row = div().flex().flex_row().items_center().gap(px(SP_4));
            for density in Density::ALL {
                let sh = store_handle.clone();
                row = row.child(action_btn(
                    ("settings-density", density as usize),
                    &tokens,
                    ButtonTone::Secondary,
                    None,
                    Some(density.label()),
                    None,
                    prefs.density == density,
                    move |_, cx| {
                        sh.update(cx, |s, cx| {
                            s.set_density(density);
                            cx.notify();
                        });
                    },
                ));
            }
            row
        };

        // UI Scale segmented pills (90% / 100% / 112%)
        let scale_control = {
            let mut row = div().flex().flex_row().items_center().gap(px(SP_4));
            for scale in UiScale::ALL {
                let sh = store_handle.clone();
                row = row.child(action_btn(
                    ("settings-scale", scale as usize),
                    &tokens,
                    ButtonTone::Secondary,
                    None,
                    Some(scale.short_label()),
                    None,
                    prefs.ui_scale == scale,
                    move |_, cx| {
                        sh.update(cx, |s, cx| {
                            s.set_ui_scale(scale);
                            cx.notify();
                        });
                    },
                ));
            }
            row
        };

        // Layout segmented pills (Full / Right / Below)
        let layout_control = {
            let mut row = div().flex().flex_row().items_center().gap(px(SP_4));
            for mode in [LayoutMode::Full, LayoutMode::Right, LayoutMode::Below] {
                let sh = store_handle.clone();
                row = row.child(action_btn(
                    ("settings-layout", mode as usize),
                    &tokens,
                    ButtonTone::Secondary,
                    None,
                    Some(mode.label()),
                    None,
                    prefs.layout == mode,
                    move |_, cx| {
                        sh.update(cx, |s, cx| {
                            s.set_layout(mode);
                            cx.notify();
                        });
                    },
                ));
            }
            row
        };

        // Reader default mode (Original / Clean / Text)
        let reader_control = {
            let mut row = div().flex().flex_row().items_center().gap(px(SP_4));
            for mode in [ReaderMode::Original, ReaderMode::Clean, ReaderMode::Text] {
                let sh = store_handle.clone();
                row = row.child(action_btn(
                    ("settings-reader", mode as usize),
                    &tokens,
                    ButtonTone::Secondary,
                    None,
                    Some(mode.label()),
                    None,
                    prefs.reader_mode == mode,
                    move |_, cx| {
                        sh.update(cx, |s, cx| {
                            s.set_reader_mode(mode);
                            cx.notify();
                        });
                    },
                ));
            }
            row
        };

        // Keyboard shortcuts reference grid
        let shortcuts: [(&str, &str); 14] = [
            ("Next / Previous thread", "J / K"),
            ("Select all visible threads", "Ctrl+A"),
            ("Open / Clear selection / Back", "Enter / Esc"),
            ("Archive thread(s)", "E"),
            ("Move to Trash", "#"),
            ("Toggle Star / Read", "S / U"),
            ("Screener: Allow / Block sender", "Y / N"),
            ("Compose new message", "C"),
            ("Reply / Reply All / Forward", "R / A / F"),
            ("Cycle layout (Full/Right/Below)", "F8"),
            ("Cycle reader mode", "V"),
            ("Toggle navigation rail", "Ctrl+B"),
            ("Command palette", "Ctrl+K"),
            ("Undo last triage action", "Z"),
        ];

        let mut kbd_grid = div()
            .w_full()
            .p(px(SP_8))
            .rounded(px(RADIUS_MD))
            .bg(tokens.surface(SurfaceLayer::Layer1))
            .border_1()
            .border_color(tokens.border)
            .flex()
            .flex_col()
            .gap(px(SP_6));

        for (desc, keys) in shortcuts {
            kbd_grid = kbd_grid.child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(tokens.text(TYPE_DETAIL)))
                            .text_color(tokens.text_secondary)
                            .child(desc),
                    )
                    .child(kbd_hint(&tokens, keys)),
            );
        }

        let reduced = motion::prefers_reduced(prefs.reduced_motion, cx);

        // --- Spark-style Signatures Tab Content ---
        let signatures_tab_body = {
            let mut body = div()
                .flex()
                .flex_col()
                .gap(px(SP_8))
                .child(section_header(&tokens, "Signatures by Email Account (Spark-style)"))
                .child(
                    div()
                        .text_size(px(tokens.text(TYPE_DETAIL)))
                        .text_color(tokens.text_muted)
                        .child("Choose the default signature for each email address. Switching From: in the Composer swaps automatically."),
                );

            for (idx, acct) in accounts.iter().enumerate() {
                let assigned_id = acct_sig_defaults
                    .iter()
                    .find(|(aid, _)| aid == &acct.id)
                    .and_then(|(_, sid)| sid.clone());
                let assigned_label = assigned_id
                    .as_deref()
                    .and_then(|id| signatures.iter().find(|s| s.id == id))
                    .map(|s| s.name.clone())
                    .unwrap_or_else(|| "No signature".to_owned());
                let sigs_menu = signatures.clone();
                let aid = acct.id.clone();
                let sh = store_handle.clone();
                let picker = kit_btn(
                    ("settings-acct-sig", idx),
                    ButtonTone::Secondary,
                    Some(icons::sparkles()),
                    Some(&assigned_label),
                    Some("Swap default signature for this account"),
                )
                .xsmall()
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _window, _cx| {
                    let aid_none = aid.clone();
                    let sh_none = sh.clone();
                    menu = menu.item(
                        PopupMenuItem::new("No signature")
                            .checked(assigned_id.is_none())
                            .on_click(move |_, _, cx| {
                                let a = aid_none.clone();
                                sh_none.update(cx, |s, cx| {
                                    s.set_default_signature(&a, None);
                                    cx.notify();
                                });
                            }),
                    );
                    for sig in &sigs_menu {
                        let sid = sig.id.clone();
                        let a_pick = aid.clone();
                        let sh_pick = sh.clone();
                        let is_cur = assigned_id.as_deref() == Some(sig.id.as_str());
                        let lbl = format!("{} · {}", sig.name, sig.style.label());
                        menu = menu.item(
                            PopupMenuItem::new(lbl)
                                .checked(is_cur)
                                .on_click(move |_, _, cx| {
                                    let a = a_pick.clone();
                                    let id = sid.clone();
                                    sh_pick.update(cx, |s, cx| {
                                        s.set_default_signature(&a, Some(id));
                                        cx.notify();
                                    });
                                }),
                        );
                    }
                    menu
                });
                body = body.child(setting_row(
                    &tokens,
                    &acct.email,
                    if acct.label.is_empty() {
                        "Connected email account"
                    } else {
                        &acct.label
                    },
                    picker,
                ));
            }

            let m_new = modal.clone();
            body = body
                .child(hairline_h(&tokens))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(section_header(&tokens, "Saved Signatures Library"))
                        .child(
                            kit_btn(
                                "settings-sig-new",
                                ButtonTone::Accent,
                                Some(icons::compose()),
                                Some("New Signature"),
                                Some("Create a structured or custom HTML signature"),
                            )
                            .xsmall()
                            .on_click(move |_, window, cx| {
                                m_new.update(cx, |this, cx| {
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
                                    this.load_sig_editor(&fresh, window, cx);
                                    cx.notify();
                                });
                            }),
                        ),
                );

            if let Some(edit_id) = self.editing_sig_id.clone() {
                let mut style_row = row_bond(&tokens);
                for st in SignatureStyle::ALL {
                    let m_st = modal.clone();
                    style_row = style_row.child(action_btn(
                        ("settings-sig-style", st as usize),
                        &tokens,
                        ButtonTone::Secondary,
                        None,
                        Some(st.label()),
                        None,
                        self.sig_style == st,
                        move |_, cx| {
                            m_st.update(cx, |this, cx| {
                                this.sig_style = st;
                                cx.notify();
                            });
                        },
                    ));
                }
                let m_save = modal.clone();
                let m_cancel = modal.clone();
                let id_save = edit_id;
                body = body.child(
                    div()
                        .w_full()
                        .p(px(SP_12))
                        .rounded(px(RADIUS_MD))
                        .bg(tokens.surface(SurfaceLayer::Layer1))
                        .border_1()
                        .border_color(tokens.accent)
                        .flex()
                        .flex_col()
                        .gap(px(SP_8))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap(px(SP_6))
                                .child(
                                    div()
                                        .text_size(px(tokens.text(TYPE_TITLE_S)))
                                        .font_weight(WEIGHT_BOLD)
                                        .text_color(tokens.text_primary)
                                        .child("Edit Signature"),
                                )
                                .child(style_row),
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
                        .when(self.sig_style == SignatureStyle::CustomHtml, |el| {
                            el.child(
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
                                            .h(px(120.0)),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_row()
                                .justify_end()
                                .gap(px(SP_6))
                                .child(
                                    kit_btn("settings-sig-cancel", ButtonTone::Quiet, None, Some("Cancel"), None)
                                        .xsmall()
                                        .on_click(move |_, _, cx| {
                                            m_cancel.update(cx, |this, cx| {
                                                this.editing_sig_id = None;
                                                cx.notify();
                                            });
                                        }),
                                )
                                .child(
                                    kit_btn("settings-sig-save", ButtonTone::Accent, Some(icons::check()), Some("Save Signature"), None)
                                        .xsmall()
                                        .on_click(move |_, _, cx| {
                                            let sid = id_save.clone();
                                            m_save.update(cx, |this, cx| {
                                                let name = this.sig_name_input.read(cx).value().trim().to_owned();
                                                let sig = EmailSignature {
                                                    id: sid,
                                                    name: if name.is_empty() { "Custom Signature".into() } else { name },
                                                    style: this.sig_style,
                                                    full_name: this.sig_full_name_input.read(cx).value().to_string(),
                                                    role: this.sig_role_input.read(cx).value().to_string(),
                                                    company: this.sig_company_input.read(cx).value().to_string(),
                                                    website: this.sig_website_input.read(cx).value().to_string(),
                                                    tagline: this.sig_tagline_input.read(cx).value().to_string(),
                                                    accent_hex: this.sig_accent.clone(),
                                                    raw_html: this.sig_raw_html_input.read(cx).value().to_string(),
                                                };
                                                this.store.update(cx, |s, cx| {
                                                    s.save_signature(sig);
                                                    cx.notify();
                                                });
                                                this.editing_sig_id = None;
                                                cx.notify();
                                            });
                                        }),
                                ),
                        ),
                );
            }

            for (idx, sig) in signatures.iter().enumerate() {
                let accent = parse_css_color(&sig.accent_hex).unwrap_or(tokens.accent);
                let sig_edit = sig.clone();
                let m_edit = modal.clone();
                let sh_del = store_handle.clone();
                let del_id = sig.id.clone();
                let subtitle = if !sig.full_name.trim().is_empty() {
                    let mut parts = vec![sig.full_name.trim().to_owned()];
                    if !sig.role.trim().is_empty() {
                        parts.push(sig.role.trim().to_owned());
                    }
                    if !sig.company.trim().is_empty() {
                        parts.push(sig.company.trim().to_owned());
                    }
                    if !sig.website.trim().is_empty() {
                        parts.push(sig.website.trim().to_owned());
                    }
                    parts.join(" · ")
                } else {
                    sig.to_plain_text().replace('\n', " · ")
                };
                body = body.child(
                    div()
                        .id(("settings-sig-card", idx))
                        .w_full()
                        .p(px(SP_8))
                        .rounded(px(RADIUS_MD))
                        .bg(tokens.surface(SurfaceLayer::Layer1))
                        .border_1()
                        .border_color(tokens.border)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(SP_8))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_stretch()
                                .gap(px(SP_8))
                                .child(div().w(px(3.0)).rounded(px(RADIUS_PILL)).bg(accent))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            row_bond(&tokens)
                                                .child(
                                                    div()
                                                        .text_size(px(tokens.text(TYPE_BODY_S)))
                                                        .font_weight(WEIGHT_BOLD)
                                                        .text_color(tokens.text_primary)
                                                        .child(sig.name.clone()),
                                                )
                                                .child(pill_tag(
                                                    &tokens,
                                                    tokens.accent_soft,
                                                    tokens.accent,
                                                    sig.style.label(),
                                                )),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(tokens.text(TYPE_DETAIL)))
                                                .text_color(tokens.text_muted)
                                                .child(subtitle),
                                        ),
                                ),
                        )
                        .child(
                            row_bond(&tokens)
                                .child(
                                    kit_btn(("settings-sig-edit", idx), ButtonTone::Secondary, None, Some("Edit"), None)
                                        .xsmall()
                                        .on_click(move |_, window, cx| {
                                            let s = sig_edit.clone();
                                            m_edit.update(cx, |this, cx| {
                                                this.load_sig_editor(&s, window, cx);
                                                cx.notify();
                                            });
                                        }),
                                )
                                .child(
                                    kit_btn(("settings-sig-del", idx), ButtonTone::Quiet, Some(icons::trash()), None, Some("Delete signature"))
                                        .xsmall()
                                        .on_click(move |_, _, cx| {
                                            let id = del_id.clone();
                                            sh_del.update(cx, |s, cx| {
                                                s.delete_signature(&id);
                                                cx.notify();
                                            });
                                        }),
                                ),
                        ),
                );
            }
            body
        };

        // --- Reusable Email Body Templates Tab Content ---
        let templates_tab_body = {
            let mut body = div()
                .flex()
                .flex_col()
                .gap(px(SP_8))
                .child(section_header(&tokens, "Default Reusable Body by Account"))
                .child(
                    div()
                        .text_size(px(tokens.text(TYPE_DETAIL)))
                        .text_color(tokens.text_muted)
                        .child("Pick a reusable email body (Markdown, aligned CSS, or HTML card) to auto-fill every time you hit Compose for an account."),
                );

            for (idx, acct) in accounts.iter().enumerate() {
                let assigned_id = acct_tpl_defaults
                    .iter()
                    .find(|(aid, _)| aid == &acct.id)
                    .and_then(|(_, tid)| tid.clone());
                let assigned_label = assigned_id
                    .as_deref()
                    .and_then(|id| snippets.iter().find(|s| s.id == id))
                    .map(|s| s.name.clone())
                    .unwrap_or_else(|| "Blank email".to_owned());
                let tpls_menu = snippets.clone();
                let aid = acct.id.clone();
                let sh = store_handle.clone();
                let picker = kit_btn(
                    ("settings-acct-tpl", idx),
                    ButtonTone::Secondary,
                    None,
                    Some(&assigned_label),
                    Some("Choose default reusable body for this account"),
                )
                .xsmall()
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _window, _cx| {
                    let aid_none = aid.clone();
                    let sh_none = sh.clone();
                    menu = menu.item(
                        PopupMenuItem::new("Blank email")
                            .checked(assigned_id.is_none())
                            .on_click(move |_, _, cx| {
                                let a = aid_none.clone();
                                sh_none.update(cx, |s, cx| {
                                    s.set_default_snippet(&a, None);
                                    cx.notify();
                                });
                            }),
                    );
                    for tpl in &tpls_menu {
                        let tid = tpl.id.clone();
                        let a_pick = aid.clone();
                        let sh_pick = sh.clone();
                        let is_cur = assigned_id.as_deref() == Some(tpl.id.as_str());
                        menu = menu.item(
                            PopupMenuItem::new(tpl.name.clone())
                                .checked(is_cur)
                                .on_click(move |_, _, cx| {
                                    let a = a_pick.clone();
                                    let id = tid.clone();
                                    sh_pick.update(cx, |s, cx| {
                                        s.set_default_snippet(&a, Some(id));
                                        cx.notify();
                                    });
                                }),
                        );
                    }
                    menu
                });
                body = body.child(setting_row(
                    &tokens,
                    &acct.email,
                    if acct.label.is_empty() {
                        "Auto-filled on new Compose"
                    } else {
                        &acct.label
                    },
                    picker,
                ));
            }

            let m_new = modal.clone();
            body = body
                .child(hairline_h(&tokens))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(section_header(&tokens, "Reusable Email Body Library"))
                        .child(
                            kit_btn(
                                "settings-tpl-new",
                                ButtonTone::Accent,
                                Some(icons::compose()),
                                Some("New Template"),
                                Some("Create a reusable email body template"),
                            )
                            .xsmall()
                            .on_click(move |_, window, cx| {
                                m_new.update(cx, |this, cx| {
                                    let id = format!(
                                        "tpl-{}",
                                        std::time::SystemTime::now()
                                            .duration_since(std::time::UNIX_EPOCH)
                                            .map(|d| d.as_secs())
                                            .unwrap_or(1)
                                    );
                                    let fresh = QuickSnippet {
                                        id,
                                        name: "New Template".into(),
                                        ..QuickSnippet::default()
                                    };
                                    this.load_tpl_editor(&fresh, window, cx);
                                    cx.notify();
                                });
                            }),
                        ),
                );

            if let Some(edit_id) = self.editing_tpl_id.clone() {
                let mut align_row = row_bond(&tokens);
                for al in TextAlign::ALL {
                    let m_al = modal.clone();
                    align_row = align_row.child(action_btn(
                        ("settings-tpl-align", al as usize),
                        &tokens,
                        ButtonTone::Secondary,
                        None,
                        Some(al.short()),
                        Some(al.label()),
                        self.tpl_align == al,
                        move |_, cx| {
                            m_al.update(cx, |this, cx| {
                                this.tpl_align = al;
                                cx.notify();
                            });
                        },
                    ));
                }
                let mut font_row = row_bond(&tokens);
                for fnt in [ComposeFont::Sans, ComposeFont::Serif, ComposeFont::Mono] {
                    let m_f = modal.clone();
                    font_row = font_row.child(action_btn(
                        ("settings-tpl-font", fnt as usize),
                        &tokens,
                        ButtonTone::Secondary,
                        None,
                        Some(fnt.label()),
                        None,
                        self.tpl_font == fnt,
                        move |_, cx| {
                            m_f.update(cx, |this, cx| {
                                this.tpl_font = fnt;
                                cx.notify();
                            });
                        },
                    ));
                }
                let m_save = modal.clone();
                let m_cancel = modal.clone();
                let id_save = edit_id;
                body = body.child(
                    div()
                        .w_full()
                        .p(px(SP_12))
                        .rounded(px(RADIUS_MD))
                        .bg(tokens.surface(SurfaceLayer::Layer1))
                        .border_1()
                        .border_color(tokens.accent)
                        .flex()
                        .flex_col()
                        .gap(px(SP_8))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap(px(SP_6))
                                .child(
                                    div()
                                        .text_size(px(tokens.text(TYPE_TITLE_S)))
                                        .font_weight(WEIGHT_BOLD)
                                        .text_color(tokens.text_primary)
                                        .child("Edit Reusable Body"),
                                )
                                .child(row_bond(&tokens).child(align_row).child(font_row)),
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
                                        .child(Input::new(&self.tpl_name_input).appearance(false).bordered(false)),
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
                                        .child(Input::new(&self.tpl_subject_input).appearance(false).bordered(false)),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .rounded(px(RADIUS_MD))
                                .bg(tokens.surface(SurfaceLayer::Layer2))
                                .border_1()
                                .border_color(tokens.border)
                                .child(
                                    Textarea::new(&self.tpl_body_input)
                                        .appearance(false)
                                        .bordered(false)
                                        .h(px(130.0)),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_row()
                                .justify_end()
                                .gap(px(SP_6))
                                .child(
                                    kit_btn("settings-tpl-cancel", ButtonTone::Quiet, None, Some("Cancel"), None)
                                        .xsmall()
                                        .on_click(move |_, _, cx| {
                                            m_cancel.update(cx, |this, cx| {
                                                this.editing_tpl_id = None;
                                                cx.notify();
                                            });
                                        }),
                                )
                                .child(
                                    kit_btn("settings-tpl-save", ButtonTone::Accent, Some(icons::check()), Some("Save Template"), None)
                                        .xsmall()
                                        .on_click(move |_, _, cx| {
                                            let tid = id_save.clone();
                                            m_save.update(cx, |this, cx| {
                                                let name = this.tpl_name_input.read(cx).value().trim().to_owned();
                                                let tpl = QuickSnippet {
                                                    id: tid,
                                                    name: if name.is_empty() { "Reusable Body".into() } else { name },
                                                    subject: this.tpl_subject_input.read(cx).value().to_string(),
                                                    body: this.tpl_body_input.read(cx).value().to_string(),
                                                    align: this.tpl_align,
                                                    font: this.tpl_font,
                                                    font_size_px: 15,
                                                    text_color_hex: None,
                                                };
                                                this.store.update(cx, |s, cx| {
                                                    s.save_snippet(tpl);
                                                    cx.notify();
                                                });
                                                this.editing_tpl_id = None;
                                                cx.notify();
                                            });
                                        }),
                                ),
                        ),
                );
            }

            for (idx, tpl) in snippets.iter().enumerate() {
                let tpl_edit = tpl.clone();
                let m_edit = modal.clone();
                let sh_del = store_handle.clone();
                let del_id = tpl.id.clone();
                let preview_line: String = tpl.body.lines().next().unwrap_or("").chars().take(90).collect();
                body = body.child(
                    div()
                        .id(("settings-tpl-card", idx))
                        .w_full()
                        .p(px(SP_8))
                        .rounded(px(RADIUS_MD))
                        .bg(tokens.surface(SurfaceLayer::Layer1))
                        .border_1()
                        .border_color(tokens.border)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(SP_8))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    row_bond(&tokens)
                                        .child(
                                            div()
                                                .text_size(px(tokens.text(TYPE_BODY_S)))
                                                .font_weight(WEIGHT_BOLD)
                                                .text_color(tokens.text_primary)
                                                .child(tpl.name.clone()),
                                        )
                                        .child(pill_tag(
                                            &tokens,
                                            tokens.gray_100,
                                            tokens.text_muted,
                                            format!("{} · {}", tpl.align.label(), tpl.font.label()),
                                        )),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(tokens.text(TYPE_DETAIL)))
                                        .text_color(tokens.text_muted)
                                        .child(if tpl.subject.trim().is_empty() {
                                            preview_line
                                        } else {
                                            format!("Subject: {} — {}", tpl.subject.trim(), preview_line)
                                        }),
                                ),
                        )
                        .child(
                            row_bond(&tokens)
                                .child(
                                    kit_btn(("settings-tpl-edit", idx), ButtonTone::Secondary, None, Some("Edit"), None)
                                        .xsmall()
                                        .on_click(move |_, window, cx| {
                                            let t = tpl_edit.clone();
                                            m_edit.update(cx, |this, cx| {
                                                this.load_tpl_editor(&t, window, cx);
                                                cx.notify();
                                            });
                                        }),
                                )
                                .child(
                                    kit_btn(("settings-tpl-del", idx), ButtonTone::Quiet, Some(icons::trash()), None, Some("Delete template"))
                                        .xsmall()
                                        .on_click(move |_, _, cx| {
                                            let id = del_id.clone();
                                            sh_del.update(cx, |s, cx| {
                                                s.delete_snippet(&id);
                                                cx.notify();
                                            });
                                        }),
                                ),
                        ),
                );
            }
            body
        };

        let active_tab = self.tab;
        let m_tabs = modal.clone();

        div()
            .id("settings-backdrop")
            .absolute()
            .inset_0()
            .p(px(SP_16))
            .flex()
            .items_center()
            .justify_center()
            .bg(tokens.active_bg)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Close)))
            .child(motion::reveal_modal(
                container_card(&tokens, SurfaceLayer::Elevated)
                    .id("settings-dialog")
                    .w(px(dialog_w))
                    .h(px(dialog_max_h))
                    .max_h(px(dialog_max_h))
                    .p_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    // Header + Spark-style segmented tabs (General | Signatures | Templates)
                    .child(
                        div()
                            .w_full()
                            .h(px(52.0))
                            .flex_shrink_0()
                            .px(px(SP_16))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(SP_12))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(SP_8))
                                    .child(icons::icon(icons::settings(), 16.0, tokens.text_primary))
                                    .child(
                                        div()
                                            .text_size(px(tokens.text(TYPE_TITLE_M)))
                                            .font_weight(WEIGHT_BOLD)
                                            .text_color(tokens.text_primary)
                                            .child("Settings"),
                                    ),
                            )
                            .child(
                                TabBar::new("settings-tabs")
                                    .segmented()
                                    .xsmall()
                                    .selected_index(active_tab.index())
                                    .on_click(move |&idx, _, cx| {
                                        m_tabs.update(cx, |this, cx| {
                                            this.tab = SettingsTab::from_index(idx);
                                            cx.notify();
                                        });
                                    })
                                    .children([
                                        Tab::new().label("General"),
                                        Tab::new().label("Signatures"),
                                        Tab::new().label("Templates"),
                                    ]),
                            )
                            .child({
                                let m = modal.clone();
                                action_btn(
                                    "settings-close",
                                    &tokens,
                                    ButtonTone::Quiet,
                                    Some(icons::close()),
                                    None,
                                    Some("Esc"),
                                    false,
                                    move |_, cx| {
                                        m.update(cx, |_, cx| cx.emit(SettingsEvent::Close));
                                    },
                                )
                            }),
                    )
                    .child(hairline_h(&tokens))
                    // Scrollable settings body with `min_h_0()` so flexbox shrinks & scrolls cleanly
                    .child(
                        div()
                            .id("settings-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(SP_16))
                            .py(px(SP_12))
                            .flex()
                            .flex_col()
                            .gap(px(SP_4))
                            .when(active_tab == SettingsTab::Signatures, |el| {
                                el.child(signatures_tab_body)
                            })
                            .when(active_tab == SettingsTab::Templates, |el| {
                                el.child(templates_tab_body)
                            })
                            .when(active_tab == SettingsTab::General, |el| {
                                el.child(section_header(&tokens, "Theme & Palette"))
                                    .child(theme_cards)
                                    .child(setting_row(
                                        &tokens,
                                        "Color mode",
                                        "Follow system appearance or force Light / Dark mode.",
                                        appearance_control,
                                    ))
                                    .child(hairline_h(&tokens))
                                    .child(section_header(&tokens, "Density, Sizing & Layout"))
                                    .child(setting_row(
                                        &tokens,
                                        "Information density",
                                        "Adjust row height and spacing across the sidebar, list, and reader.",
                                        density_control,
                                    ))
                                    .child(setting_row(
                                        &tokens,
                                        "Interface scale",
                                        "Scale typography, icons, and reading column width.",
                                        scale_control,
                                    ))
                                    .child(setting_row(
                                        &tokens,
                                        "Reading pane layout",
                                        "Full list, Right split, or Below split (F8).",
                                        layout_control,
                                    ))
                                    .child(setting_row(
                                        &tokens,
                                        "Default reader mode",
                                        "Original rich HTML, Clean formatted view, or selectable Plain Text (V).",
                                        reader_control,
                                    ))
                                    .child(hairline_h(&tokens))
                                    .child(section_header(&tokens, "Reader & Privacy"))
                                    .child(setting_row(
                                        &tokens,
                                        "Remote images",
                                        "Auto-load remote images for all messages, or require manual trust per sender.",
                                        {
                                            let sh = store_handle.clone();
                                            action_btn(
                                                "settings-auto-load-images",
                                                &tokens,
                                                ButtonTone::Secondary,
                                                None,
                                                Some(if prefs.auto_load_images {
                                                    "Allow all"
                                                } else {
                                                    "Manual only"
                                                }),
                                                None,
                                                prefs.auto_load_images,
                                                move |_, cx| {
                                                    sh.update(cx, |s, cx| {
                                                        s.toggle_auto_load_images();
                                                        cx.notify();
                                                    });
                                                },
                                            )
                                        },
                                    ))
                                    .child(setting_row(
                                        &tokens,
                                        "Sender context panel",
                                        "Show sender avatar, DMARC verification, and recent threads.",
                                        {
                                            let sh = store_handle.clone();
                                            action_btn(
                                                "settings-sender-panel",
                                                &tokens,
                                                ButtonTone::Secondary,
                                                None,
                                                Some(if prefs.show_sender_panel { "On" } else { "Off" }),
                                                None,
                                                prefs.show_sender_panel,
                                                move |_, cx| {
                                                    sh.update(cx, |s, cx| {
                                                        s.toggle_sender_panel();
                                                        cx.notify();
                                                    });
                                                },
                                            )
                                        },
                                    ))
                                    .child(setting_row(
                                        &tokens,
                                        "Reduced motion",
                                        "Minimize UI transitions and motion effects.",
                                        {
                                            let sh = store_handle.clone();
                                            action_btn(
                                                "settings-reduced-motion",
                                                &tokens,
                                                ButtonTone::Secondary,
                                                None,
                                                Some(if prefs.reduced_motion { "On" } else { "Off" }),
                                                None,
                                                prefs.reduced_motion,
                                                move |_, cx| {
                                                    sh.update(cx, |s, cx| {
                                                        s.toggle_reduced_motion();
                                                        cx.notify();
                                                    });
                                                },
                                            )
                                        },
                                    ))
                                    .child(hairline_h(&tokens))
                                    .child(section_header(&tokens, "Keyboard Shortcuts"))
                                    .child(kbd_grid)
                            }),
                    ),
                "settings-modal-reveal",
                reduced,
            ))
    }
}
