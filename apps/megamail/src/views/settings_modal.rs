//! Spectrum 2 Settings modal (`Elevated`) with General (Theme, Density, Scale, Layout,
//! Reader, Privacy, Shortcuts), Spark-style per-account Signatures (including custom HTML
//! footers), and Reusable Email Body Templates — backed by shared [`dialog_shell`],
//! [`SignatureForm`], [`TemplateForm`], and [`STATIC_COMMANDS`].

use gpui_kit::component::Sizable as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Render, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px,
};

use crate::store::{Density, LayoutMode, MailStore, ReaderMode, ThemePreset, UiScale};
use crate::ui::atoms::{
    DialogAlign, DialogBodyMode, DialogConfig, DialogHeight, account_default_row, action_btn,
    dialog_shell, hairline_h, kbd_hint, kit_btn, library_item_card, row_bond, section_header,
    setting_row,
};
use crate::ui::icons;
use crate::ui::motion;
use crate::ui::tokens::{
    ButtonTone, RADIUS_MD, RADIUS_PILL, S2Tokens, SP_4, SP_6, SP_8, SP_12, SP_16, SurfaceLayer,
    TYPE_BODY_S, TYPE_DETAIL, TYPE_TITLE_M, TYPE_TITLE_S, WEIGHT_BOLD, parse_css_color,
};
use crate::views::command_palette::STATIC_COMMANDS;
use crate::views::signature_editor::{SignatureForm, TemplateForm, signature_subtitle};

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
    sig_form: SignatureForm,
    tpl_form: TemplateForm,
    _obs: Subscription,
}

impl EventEmitter<SettingsEvent> for SettingsModal {}

impl SettingsModal {
    pub fn new(store: Entity<MailStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let obs = cx.observe(&store, |_, _, cx| cx.notify());
        let sig_form = SignatureForm::new(window, cx);
        let tpl_form = TemplateForm::new(window, cx);

        Self {
            focus_handle,
            store,
            tab: SettingsTab::General,
            sig_form,
            tpl_form,
            _obs: obs,
        }
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            cx.emit(SettingsEvent::Close);
        }
    }
}

impl Focusable for SettingsModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn segmented_pills<T: Copy + PartialEq + 'static>(
    id_prefix: &'static str,
    tokens: &S2Tokens,
    current: T,
    options: &[(&'static str, T)],
    on_pick: impl Fn(T, &mut App) + Clone + 'static,
) -> Div {
    let mut row = div().flex().flex_row().items_center().gap(px(SP_4));
    for (idx, &(label, val)) in options.iter().enumerate() {
        let cb = on_pick.clone();
        row = row.child(action_btn(
            (id_prefix, idx),
            tokens,
            ButtonTone::Secondary,
            None,
            Some(label),
            None,
            current == val,
            move |_, cx| cb(val, cx),
        ));
    }
    row
}

fn library_header(
    tokens: &S2Tokens,
    title: &str,
    btn_id: &'static str,
    btn_label: &str,
    btn_tooltip: &str,
    on_new: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .child(section_header(tokens, title))
        .child(
            kit_btn(
                btn_id,
                ButtonTone::Accent,
                Some(icons::compose()),
                Some(btn_label),
                Some(btn_tooltip),
            )
            .xsmall()
            .on_click(move |_, window, cx| on_new(window, cx)),
        )
}

#[allow(clippy::too_many_arguments)]
fn inline_editor_card(
    tokens: &S2Tokens,
    title: &str,
    header_controls: impl IntoElement,
    fields: impl IntoElement,
    footer_left: Option<gpui_kit::AnyElement>,
    cancel_id: &'static str,
    save_id: &'static str,
    save_label: &str,
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    on_save: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let actions = row_bond(tokens)
        .child(
            kit_btn(cancel_id, ButtonTone::Quiet, None, Some("Cancel"), None)
                .xsmall()
                .on_click(move |_, window, cx| on_cancel(window, cx)),
        )
        .child(
            kit_btn(
                save_id,
                ButtonTone::Accent,
                Some(icons::check()),
                Some(save_label),
                None,
            )
            .xsmall()
            .on_click(move |_, window, cx| on_save(window, cx)),
        );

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
                        .child(title.to_owned()),
                )
                .child(header_controls),
        )
        .child(fields)
        .child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .when(footer_left.is_some(), |el| el.justify_between())
                .when(footer_left.is_none(), |el| el.justify_end())
                .gap(px(SP_6))
                .when_some(footer_left, |el, left| el.child(left))
                .child(actions),
        )
}

fn render_shortcuts_grid(tokens: &S2Tokens) -> Div {
    // Include navigation keys not represented as single-fire palette commands alongside STATIC_COMMANDS.
    let mut rows: Vec<(&'static str, &'static str)> = vec![
        ("Next / Previous thread", "J / K"),
        ("Open / Clear selection / Back", "Enter / Esc"),
        ("Command palette", "Ctrl+K"),
    ];
    for spec in STATIC_COMMANDS {
        if let Some(kbd) = spec.shortcut {
            rows.push((spec.label, kbd));
        }
    }

    let mut grid = div()
        .w_full()
        .p(px(SP_8))
        .rounded(px(RADIUS_MD))
        .bg(tokens.surface(SurfaceLayer::Layer1))
        .border_1()
        .border_color(tokens.border)
        .flex()
        .flex_col()
        .gap(px(SP_6));

    for (desc, keys) in rows {
        grid = grid.child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(SP_8))
                .child(
                    div()
                        .text_size(px(tokens.text(TYPE_DETAIL)))
                        .text_color(tokens.text_secondary)
                        .child(desc),
                )
                .child(kbd_hint(tokens, keys)),
        );
    }
    grid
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
        let reduced = motion::prefers_reduced(prefs.reduced_motion, cx);
        let active_tab = self.tab;

        let tab_body = match active_tab {
            SettingsTab::General => {
                // Theme Preset swatch cards (Spectrum / Superhuman / Paper / Midnight)
                let mut theme_cards = div()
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
                    theme_cards = theme_cards.child(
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
                                        row_bond(&tokens)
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

                let sh_mode = store_handle.clone();
                let appearance_control = segmented_pills(
                    "settings-theme",
                    &tokens,
                    prefs.dark_mode,
                    &[
                        ("System", None),
                        ("Light", Some(false)),
                        ("Dark", Some(true)),
                    ],
                    move |target, cx| {
                        sh_mode.update(cx, |s, cx| {
                            s.set_dark_mode(target);
                            cx.notify();
                        });
                    },
                );
                let sh_den = store_handle.clone();
                let density_control = segmented_pills(
                    "settings-density",
                    &tokens,
                    prefs.density,
                    &[
                        (Density::Compact.label(), Density::Compact),
                        (Density::Comfortable.label(), Density::Comfortable),
                        (Density::Spacious.label(), Density::Spacious),
                    ],
                    move |d, cx| {
                        sh_den.update(cx, |s, cx| {
                            s.set_density(d);
                            cx.notify();
                        });
                    },
                );
                let sh_sc = store_handle.clone();
                let scale_control = segmented_pills(
                    "settings-scale",
                    &tokens,
                    prefs.ui_scale,
                    &[
                        (UiScale::Small.short_label(), UiScale::Small),
                        (UiScale::Default.short_label(), UiScale::Default),
                        (UiScale::Large.short_label(), UiScale::Large),
                    ],
                    move |sc, cx| {
                        sh_sc.update(cx, |s, cx| {
                            s.set_ui_scale(sc);
                            cx.notify();
                        });
                    },
                );
                let sh_lay = store_handle.clone();
                let layout_control = segmented_pills(
                    "settings-layout",
                    &tokens,
                    prefs.layout,
                    &[
                        (LayoutMode::Full.label(), LayoutMode::Full),
                        (LayoutMode::Right.label(), LayoutMode::Right),
                        (LayoutMode::Below.label(), LayoutMode::Below),
                    ],
                    move |m, cx| {
                        sh_lay.update(cx, |s, cx| {
                            s.set_layout(m);
                            cx.notify();
                        });
                    },
                );
                let sh_rdr = store_handle.clone();
                let reader_control = segmented_pills(
                    "settings-reader",
                    &tokens,
                    prefs.reader_mode,
                    &[
                        (ReaderMode::Original.label(), ReaderMode::Original),
                        (ReaderMode::Clean.label(), ReaderMode::Clean),
                        (ReaderMode::Text.label(), ReaderMode::Text),
                    ],
                    move |m, cx| {
                        sh_rdr.update(cx, |s, cx| {
                            s.set_reader_mode(m);
                            cx.notify();
                        });
                    },
                );

                let sh_img = store_handle.clone();
                let sh_pnl = store_handle.clone();
                let sh_mot = store_handle.clone();

                div()
                    .flex()
                    .flex_col()
                    .gap(px(SP_4))
                    .child(section_header(&tokens, "Theme & Palette"))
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
                        action_btn(
                            "settings-auto-load-images",
                            &tokens,
                            ButtonTone::Secondary,
                            None,
                            Some(if prefs.auto_load_images { "Allow all" } else { "Manual only" }),
                            None,
                            prefs.auto_load_images,
                            move |_, cx| {
                                sh_img.update(cx, |s, cx| {
                                    s.toggle_auto_load_images();
                                    cx.notify();
                                });
                            },
                        ),
                    ))
                    .child(setting_row(
                        &tokens,
                        "Sender context panel",
                        "Show sender avatar, DMARC verification, and recent threads.",
                        action_btn(
                            "settings-sender-panel",
                            &tokens,
                            ButtonTone::Secondary,
                            None,
                            Some(if prefs.show_sender_panel { "On" } else { "Off" }),
                            None,
                            prefs.show_sender_panel,
                            move |_, cx| {
                                sh_pnl.update(cx, |s, cx| {
                                    s.toggle_sender_panel();
                                    cx.notify();
                                });
                            },
                        ),
                    ))
                    .child(setting_row(
                        &tokens,
                        "Reduced motion",
                        "Minimize UI transitions and motion effects.",
                        action_btn(
                            "settings-reduced-motion",
                            &tokens,
                            ButtonTone::Secondary,
                            None,
                            Some(if prefs.reduced_motion { "On" } else { "Off" }),
                            None,
                            prefs.reduced_motion,
                            move |_, cx| {
                                sh_mot.update(cx, |s, cx| {
                                    s.toggle_reduced_motion();
                                    cx.notify();
                                });
                            },
                        ),
                    ))
                    .child(hairline_h(&tokens))
                    .child(section_header(&tokens, "Keyboard Shortcuts"))
                    .child(render_shortcuts_grid(&tokens))
            }

            SettingsTab::Signatures => {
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

                let sig_options: Vec<(String, String)> = signatures
                    .iter()
                    .map(|s| (s.id.clone(), format!("{} · {}", s.name, s.style.label())))
                    .collect();

                for (idx, acct) in accounts.iter().enumerate() {
                    let assigned = acct_sig_defaults
                        .iter()
                        .find(|(aid, _)| aid == &acct.id)
                        .and_then(|(_, sid)| sid.clone());
                    let aid = acct.id.clone();
                    let sh = store_handle.clone();
                    let subtitle = if acct.label.is_empty() {
                        "Connected email account"
                    } else {
                        &acct.label
                    };
                    body = body.child(account_default_row(
                        ("settings-acct-sig", idx),
                        &tokens,
                        &acct.email,
                        subtitle,
                        Some(icons::sparkles()),
                        "No signature",
                        "Swap default signature for this account",
                        assigned,
                        sig_options.clone(),
                        move |picked, cx| {
                            let a = aid.clone();
                            sh.update(cx, |s, cx| {
                                s.set_default_signature(&a, picked);
                                cx.notify();
                            });
                        },
                    ));
                }

                let m_new = modal.clone();
                body = body.child(hairline_h(&tokens)).child(library_header(
                    &tokens,
                    "Saved Signatures Library",
                    "settings-sig-new",
                    "New Signature",
                    "Create a structured or custom HTML signature",
                    move |window, cx| {
                        m_new.update(cx, |this, cx| {
                            this.sig_form.start_new(window, cx);
                            cx.notify();
                        });
                    },
                ));

                if self.sig_form.sig_edit_id.is_some() {
                    let m_st = modal.clone();
                    let m_col = modal.clone();
                    let m_save = modal.clone();
                    let m_cancel = modal.clone();
                    body = body.child(inline_editor_card(
                        &tokens,
                        "Edit Signature",
                        self.sig_form.render_style_picker(
                            "settings-sig-style",
                            &tokens,
                            move |st, cx| {
                                m_st.update(cx, |this, cx| {
                                    this.sig_form.style = st;
                                    cx.notify();
                                });
                            },
                        ),
                        self.sig_form.render_fields(&tokens, 120.0),
                        Some(
                            self.sig_form
                                .render_accent_picker(
                                    "settings-sig-accent",
                                    &tokens,
                                    move |hex, cx| {
                                        m_col.update(cx, |this, cx| {
                                            this.sig_form.accent_hex = hex;
                                            cx.notify();
                                        });
                                    },
                                )
                                .into_any_element(),
                        ),
                        "settings-sig-cancel",
                        "settings-sig-save",
                        "Save Signature",
                        move |_, cx| {
                            m_cancel.update(cx, |this, cx| {
                                this.sig_form.sig_edit_id = None;
                                cx.notify();
                            });
                        },
                        move |_, cx| {
                            m_save.update(cx, |this, cx| {
                                let sig = this.sig_form.to_signature(cx);
                                this.store.update(cx, |s, cx| {
                                    s.save_signature(sig);
                                    cx.notify();
                                });
                                this.sig_form.sig_edit_id = None;
                                cx.notify();
                            });
                        },
                    ));
                }

                for (idx, sig) in signatures.iter().enumerate() {
                    let accent = parse_css_color(&sig.accent_hex).unwrap_or(tokens.accent);
                    let sig_edit = sig.clone();
                    let m_edit = modal.clone();
                    let sh_del = store_handle.clone();
                    let del_id = sig.id.clone();
                    let subtitle = signature_subtitle(sig);
                    body = body.child(library_item_card(
                        "settings-sig-card",
                        idx,
                        &tokens,
                        Some(accent),
                        &sig.name,
                        (sig.style.label(), tokens.accent_soft, tokens.accent),
                        &subtitle,
                        "Delete signature",
                        move |window, cx| {
                            let s = sig_edit.clone();
                            m_edit.update(cx, |this, cx| {
                                this.sig_form.load(&s, window, cx);
                                cx.notify();
                            });
                        },
                        move |_, cx| {
                            let id = del_id.clone();
                            sh_del.update(cx, |s, cx| {
                                s.delete_signature(&id);
                                cx.notify();
                            });
                        },
                    ));
                }
                body
            }

            SettingsTab::Templates => {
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

                let tpl_options: Vec<(String, String)> = snippets
                    .iter()
                    .map(|t| (t.id.clone(), t.name.clone()))
                    .collect();

                for (idx, acct) in accounts.iter().enumerate() {
                    let assigned = acct_tpl_defaults
                        .iter()
                        .find(|(aid, _)| aid == &acct.id)
                        .and_then(|(_, tid)| tid.clone());
                    let aid = acct.id.clone();
                    let sh = store_handle.clone();
                    let subtitle = if acct.label.is_empty() {
                        "Auto-filled on new Compose"
                    } else {
                        &acct.label
                    };
                    body = body.child(account_default_row(
                        ("settings-acct-tpl", idx),
                        &tokens,
                        &acct.email,
                        subtitle,
                        None,
                        "Blank email",
                        "Choose default reusable body for this account",
                        assigned,
                        tpl_options.clone(),
                        move |picked, cx| {
                            let a = aid.clone();
                            sh.update(cx, |s, cx| {
                                s.set_default_snippet(&a, picked);
                                cx.notify();
                            });
                        },
                    ));
                }

                let m_new = modal.clone();
                body = body.child(hairline_h(&tokens)).child(library_header(
                    &tokens,
                    "Reusable Email Body Library",
                    "settings-tpl-new",
                    "New Template",
                    "Create a reusable email body template",
                    move |window, cx| {
                        m_new.update(cx, |this, cx| {
                            this.tpl_form.start_new(window, cx);
                            cx.notify();
                        });
                    },
                ));

                if self.tpl_form.tpl_edit_id.is_some() {
                    let m_al = modal.clone();
                    let m_fnt = modal.clone();
                    let m_save = modal.clone();
                    let m_cancel = modal.clone();
                    body = body.child(inline_editor_card(
                        &tokens,
                        "Edit Reusable Body",
                        self.tpl_form.render_style_controls(
                            "settings-tpl-ctrl",
                            &tokens,
                            move |al, cx| {
                                m_al.update(cx, |this, cx| {
                                    this.tpl_form.align = al;
                                    cx.notify();
                                });
                            },
                            move |fnt, cx| {
                                m_fnt.update(cx, |this, cx| {
                                    this.tpl_form.font = fnt;
                                    cx.notify();
                                });
                            },
                        ),
                        self.tpl_form.render_fields(&tokens, 130.0),
                        None,
                        "settings-tpl-cancel",
                        "settings-tpl-save",
                        "Save Template",
                        move |_, cx| {
                            m_cancel.update(cx, |this, cx| {
                                this.tpl_form.tpl_edit_id = None;
                                cx.notify();
                            });
                        },
                        move |_, cx| {
                            m_save.update(cx, |this, cx| {
                                let tpl = this.tpl_form.to_snippet(cx);
                                this.store.update(cx, |s, cx| {
                                    s.save_snippet(tpl);
                                    cx.notify();
                                });
                                this.tpl_form.tpl_edit_id = None;
                                cx.notify();
                            });
                        },
                    ));
                }

                for (idx, tpl) in snippets.iter().enumerate() {
                    let tpl_edit = tpl.clone();
                    let m_edit = modal.clone();
                    let sh_del = store_handle.clone();
                    let del_id = tpl.id.clone();
                    let preview_line: String = tpl
                        .body
                        .lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(90)
                        .collect();
                    let subtitle = if tpl.subject.trim().is_empty() {
                        preview_line
                    } else {
                        format!("Subject: {} — {preview_line}", tpl.subject.trim())
                    };
                    let badge_text = format!("{} · {}", tpl.align.label(), tpl.font.label());
                    body = body.child(library_item_card(
                        "settings-tpl-card",
                        idx,
                        &tokens,
                        None,
                        &tpl.name,
                        (&badge_text, tokens.gray_100, tokens.text_muted),
                        &subtitle,
                        "Delete template",
                        move |window, cx| {
                            let t = tpl_edit.clone();
                            m_edit.update(cx, |this, cx| {
                                this.tpl_form.load(&t, window, cx);
                                cx.notify();
                            });
                        },
                        move |_, cx| {
                            let id = del_id.clone();
                            sh_del.update(cx, |s, cx| {
                                s.delete_snippet(&id);
                                cx.notify();
                            });
                        },
                    ));
                }
                body
            }
        };

        let m_tabs = modal.clone();
        let m_close = modal;
        let header = div()
            .w_full()
            .min_h(px(52.0))
            .px(px(SP_16))
            .py(px(SP_6))
            .flex()
            .flex_row()
            .flex_wrap()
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
            .child(action_btn(
                "settings-close",
                &tokens,
                ButtonTone::Quiet,
                Some(icons::close()),
                None,
                Some("Esc"),
                false,
                move |_, cx| m_close.update(cx, |_, cx| cx.emit(SettingsEvent::Close)),
            ));

        dialog_shell(
            &tokens,
            window,
            &self.focus_handle,
            DialogConfig {
                id: "settings-modal",
                max_w: 780.0,
                max_h: 840.0,
                align: DialogAlign::Center,
                height: DialogHeight::Intrinsic,
                body_mode: DialogBodyMode::Scroll,
                reduced_motion: reduced,
            },
            header,
            div().w_full().px(px(SP_16)).py(px(SP_12)).child(tab_body),
            None,
            cx.listener(Self::on_key_down),
            cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Close)),
        )
    }
}
