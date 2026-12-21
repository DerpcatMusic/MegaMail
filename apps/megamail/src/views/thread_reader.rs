//! Spectrum 2 Thread Reader (`Layer2`) with collapsible message stack, WebView HTML pane,
//! DMARC trust banner, Snooze presets, and toggleable Sender Context panel.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, px,
};

use crate::store::{
    DmarcStatus, LayoutMode, MailStore, MessageItem, ReaderMode, SnoozePreset, ThreadDetail,
};
use crate::ui::atoms::{
    action_btn, container_card, empty_state, hairline_h, hairline_v, section_header, sender_avatar,
    surface, trust_badge,
};
use crate::ui::icons;
use crate::ui::tokens::{
    ButtonTone, RADIUS_MD, RADIUS_PILL, S2Tokens, SP_4, SP_6, SP_8, SP_12, SP_16, SurfaceLayer,
    TYPE_BODY_S, TYPE_DETAIL, TYPE_HEADING, TYPE_TITLE_S, WEIGHT_BOLD, WEIGHT_MEDIUM,
};
use crate::views::html_pane::HtmlPane;
use crate::views::{dmarc_to_trust, format_bytes};

/// Events emitted from [`ThreadReaderView`] to [`WorkspaceView`].
#[derive(Clone, Debug)]
pub enum ReaderEvent {
    BackToList,
    Reply {
        message: Option<MessageItem>,
        reply_all: bool,
        forward: bool,
    },
    Unsubscribe,
}

const SENDER_PANEL_WIDTH_PX: f32 = 220.0;

pub struct ThreadReaderView {
    store: Entity<MailStore>,
    html_pane: Entity<HtmlPane>,
    show_snooze_menu: bool,
    _obs: Subscription,
}

impl EventEmitter<ReaderEvent> for ThreadReaderView {}

impl ThreadReaderView {
    pub fn new(store: Entity<MailStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let html_pane = cx.new(|cx| HtmlPane::new(window, cx));
        let obs = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            html_pane,
            show_snooze_menu: false,
            _obs: obs,
        }
    }

    /// Hide or restore the native WebView when floating overlays (palette/modals) are open.
    pub fn set_overlay_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        self.html_pane.update(cx, |pane, cx| {
            pane.set_overlay_hidden(hidden, cx);
        });
    }
}

impl Render for ThreadReaderView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let prefs = store.prefs().clone();
        let tokens = S2Tokens::from_window(window, prefs.dark_mode);
        let is_dark = tokens.mode == crate::ui::tokens::ThemeMode::Dark;
        let detail = store.active_detail().cloned();
        let selected_starred = store
            .selected_thread_id()
            .and_then(|id| store.visible_threads().iter().find(|t| t.id == id))
            .map(|t| t.starred)
            .unwrap_or(false);

        let Some(detail) = detail else {
            self.html_pane.update(cx, |pane, cx| {
                pane.set_content(None, String::new(), prefs.reader_mode, false, is_dark, cx);
            });
            return surface(&tokens, SurfaceLayer::Layer2)
                .size_full()
                .child(empty_state(
                    &tokens,
                    icons::mail(),
                    "Select a conversation",
                    "Choose a thread from the list or press J / K to navigate.",
                ));
        };

        // Sync HtmlPane to the latest expanded message (typically the last message).
        let primary_msg_idx = detail
            .messages
            .iter()
            .rposition(|m| !m.collapsed)
            .or_else(|| detail.messages.len().checked_sub(1));

        if let Some(idx) = primary_msg_idx {
            let msg = &detail.messages[idx];
            self.html_pane.update(cx, |pane, cx| {
                pane.set_content(
                    msg.html.clone(),
                    msg.text.clone(),
                    prefs.reader_mode,
                    detail.images_allowed,
                    is_dark,
                    cx,
                );
            });
        }

        let store_handle = self.store.clone();
        let reader_entity = cx.entity();
        let show_back = prefs.layout == LayoutMode::Full;
        let has_unsub = detail
            .messages
            .iter()
            .any(|m| m.unsubscribe_url.is_some() || m.unsubscribe_mailto.is_some());

        // Clean one-row reader toolbar
        let toolbar = div()
            .w_full()
            .h(px(44.0))
            .px(px(SP_12))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(SP_8))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(SP_4))
                    .when(show_back, |el| {
                        let re = reader_entity.clone();
                        el.child(action_btn(
                            "reader-back",
                            &tokens,
                            ButtonTone::Quiet,
                            Some(icons::back()),
                            Some("Back"),
                            Some("Esc"),
                            false,
                            move |_, cx| {
                                re.update(cx, |_, cx| cx.emit(ReaderEvent::BackToList));
                            },
                        ))
                    })
                    .child({
                        let sh = store_handle.clone();
                        action_btn(
                            "reader-archive",
                            &tokens,
                            ButtonTone::Quiet,
                            Some(icons::archive()),
                            Some("Archive"),
                            Some("E"),
                            false,
                            move |_, cx| {
                                sh.update(cx, |s, cx| {
                                    s.archive_selected();
                                    cx.notify();
                                });
                            },
                        )
                    })
                    .child({
                        let sh = store_handle.clone();
                        action_btn(
                            "reader-trash",
                            &tokens,
                            ButtonTone::Quiet,
                            Some(icons::trash()),
                            None,
                            Some("#"),
                            false,
                            move |_, cx| {
                                sh.update(cx, |s, cx| {
                                    s.trash_selected();
                                    cx.notify();
                                });
                            },
                        )
                    })
                    .child({
                        let sh = store_handle.clone();
                        action_btn(
                            "reader-star",
                            &tokens,
                            ButtonTone::Quiet,
                            Some(if selected_starred {
                                icons::star_filled()
                            } else {
                                icons::star()
                            }),
                            None,
                            Some("S"),
                            selected_starred,
                            move |_, cx| {
                                sh.update(cx, |s, cx| {
                                    s.toggle_star_selected();
                                    cx.notify();
                                });
                            },
                        )
                    })
                    .child({
                        let re = reader_entity.clone();
                        action_btn(
                            "reader-snooze",
                            &tokens,
                            ButtonTone::Quiet,
                            Some(icons::clock()),
                            Some("Snooze"),
                            None,
                            self.show_snooze_menu,
                            move |_, cx| {
                                re.update(cx, |this, cx| {
                                    this.show_snooze_menu = !this.show_snooze_menu;
                                    cx.notify();
                                });
                            },
                        )
                    })
                    .when(has_unsub, |el| {
                        let re = reader_entity.clone();
                        el.child(action_btn(
                            "reader-unsub",
                            &tokens,
                            ButtonTone::Secondary,
                            Some(icons::bell()),
                            Some("Unsubscribe"),
                            Some("Ctrl+U"),
                            false,
                            move |_, cx| {
                                re.update(cx, |_, cx| cx.emit(ReaderEvent::Unsubscribe));
                            },
                        ))
                    }),
            )
            // Right cluster: Reader mode segmented control (Original | Clean | Text) + Sender panel toggle
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(SP_8))
                    .child(reader_mode_segmented(
                        &tokens,
                        prefs.reader_mode,
                        store_handle.clone(),
                    ))
                    .child({
                        let sh = store_handle.clone();
                        action_btn(
                            "reader-sender-panel-toggle",
                            &tokens,
                            ButtonTone::Quiet,
                            Some(icons::user()),
                            None,
                            None,
                            prefs.show_sender_panel,
                            move |_, cx| {
                                sh.update(cx, |s, cx| {
                                    s.toggle_sender_panel();
                                    cx.notify();
                                });
                            },
                        )
                    }),
            );

        // Snooze presets strip (inline popover row when opened)
        let snooze_bar = if self.show_snooze_menu {
            let mut bar = div()
                .w_full()
                .px(px(SP_16))
                .py(px(SP_6))
                .bg(tokens.surface(SurfaceLayer::Layer1))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(SP_6))
                .child(
                    div()
                        .text_size(px(TYPE_DETAIL))
                        .font_weight(WEIGHT_MEDIUM)
                        .text_color(tokens.text_muted)
                        .child("Snooze until:"),
                );
            for preset in SnoozePreset::ALL {
                let sh = store_handle.clone();
                let re = reader_entity.clone();
                bar = bar.child(action_btn(
                    ("snooze-preset", preset as usize),
                    &tokens,
                    ButtonTone::Secondary,
                    None,
                    Some(preset.label()),
                    None,
                    false,
                    move |_, cx| {
                        sh.update(cx, |s, cx| {
                            s.snooze_selected(preset);
                            cx.notify();
                        });
                        re.update(cx, |this, cx| {
                            this.show_snooze_menu = false;
                            cx.notify();
                        });
                    },
                ));
            }
            Some(bar)
        } else {
            None
        };

        // DMARC warning / untrusted images banner
        let dmarc_warning = matches!(detail.dmarc, DmarcStatus::Fail | DmarcStatus::Suspicious)
            || !detail.images_allowed;

        let warning_banner = if dmarc_warning {
            let sender_email = detail.sender_email.clone();
            let sh = store_handle.clone();
            let (bg, fg, msg_text) = match detail.dmarc {
                DmarcStatus::Suspicious => (
                    tokens.negative_soft,
                    tokens.negative,
                    "Suspicious sender authentication. Remote images are blocked to protect your privacy.",
                ),
                DmarcStatus::Fail => (
                    tokens.notice_soft,
                    tokens.notice,
                    "DMARC verification failed for this sender. Remote images are blocked.",
                ),
                _ => (
                    tokens.gray_100,
                    tokens.text_secondary,
                    "Remote images are hidden for this sender.",
                ),
            };
            Some(
                div()
                    .w_full()
                    .px(px(SP_12))
                    .py(px(SP_8))
                    .rounded(px(RADIUS_MD))
                    .bg(bg)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(SP_8))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(SP_8))
                            .child(icons::icon(icons::shield_alert(), 15.0, fg))
                            .child(
                                div()
                                    .text_size(px(TYPE_BODY_S))
                                    .font_weight(WEIGHT_MEDIUM)
                                    .text_color(fg)
                                    .child(msg_text),
                            ),
                    )
                    .when(!detail.images_allowed, |el| {
                        el.child(action_btn(
                            "trust-sender-images",
                            &tokens,
                            ButtonTone::Secondary,
                            Some(icons::eye()),
                            Some("Trust & load images"),
                            None,
                            false,
                            move |_, cx| {
                                sh.update(cx, |s, cx| {
                                    s.allow_images_for_sender(&sender_email);
                                    cx.notify();
                                });
                            },
                        ))
                    }),
            )
        } else {
            None
        };

        // Message stack
        let mut msg_stack = div()
            .id("reader-message-stack")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .px(px(SP_16))
            .py(px(SP_16))
            .flex()
            .flex_col()
            .gap(px(SP_12))
            // Subject heading
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(SP_8))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(TYPE_HEADING))
                            .font_weight(WEIGHT_BOLD)
                            .text_color(tokens.text_primary)
                            .child(detail.subject.clone()),
                    )
                    .child(trust_badge(&tokens, dmarc_to_trust(detail.dmarc))),
            )
            .when_some(warning_banner, |el, banner| el.child(banner));

        for (idx, msg) in detail.messages.iter().enumerate() {
            if msg.collapsed {
                msg_stack = msg_stack.child(render_collapsed_message(
                    idx,
                    msg,
                    &tokens,
                    store_handle.clone(),
                ));
            } else {
                let is_primary = primary_msg_idx == Some(idx);
                msg_stack = msg_stack.child(render_expanded_message(
                    idx,
                    msg,
                    is_primary,
                    &self.html_pane,
                    &tokens,
                    store_handle.clone(),
                    reader_entity.clone(),
                ));
            }
        }

        // Main content row (Message stack + optional right-hand SenderContextPane)
        let content_row = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_row()
            .child(msg_stack)
            .when(prefs.show_sender_panel, |el| {
                el.child(hairline_v(&tokens))
                    .child(render_sender_context_pane(&tokens, &detail))
            });

        surface(&tokens, SurfaceLayer::Layer2)
            .size_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .when_some(snooze_bar, |el, bar| {
                el.child(hairline_h(&tokens)).child(bar)
            })
            .child(hairline_h(&tokens))
            .child(content_row)
    }
}

fn reader_mode_segmented(
    tokens: &S2Tokens,
    active_mode: ReaderMode,
    store: Entity<MailStore>,
) -> gpui_kit::Div {
    let mut seg = div()
        .h(px(28.0))
        .p(px(2.0))
        .rounded(px(RADIUS_MD))
        .bg(tokens.surface(SurfaceLayer::Layer1))
        .border_1()
        .border_color(tokens.border)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.0));

    for mode in [ReaderMode::Original, ReaderMode::Clean, ReaderMode::Text] {
        let selected = active_mode == mode;
        let sh = store.clone();
        let hover_bg = tokens.hover_bg;
        seg = seg.child(
            div()
                .id(("reader-mode", mode as usize))
                .h(px(22.0))
                .px(px(SP_8))
                .rounded(px(RADIUS_MD - 2.0))
                .flex()
                .items_center()
                .text_size(px(TYPE_DETAIL))
                .font_weight(if selected { WEIGHT_BOLD } else { WEIGHT_MEDIUM })
                .bg(if selected {
                    tokens.selected_bg
                } else {
                    tokens.surface(SurfaceLayer::Layer1)
                })
                .text_color(if selected {
                    tokens.selected_fg
                } else {
                    tokens.text_secondary
                })
                .cursor_pointer()
                .when(!selected, |el| el.hover(move |s| s.bg(hover_bg)))
                .on_click(move |_, _, cx| {
                    sh.update(cx, |s, cx| {
                        s.set_reader_mode(mode);
                        cx.notify();
                    });
                })
                .child(mode.label()),
        );
    }
    seg
}

fn render_collapsed_message(
    idx: usize,
    msg: &MessageItem,
    tokens: &S2Tokens,
    store: Entity<MailStore>,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let preview = msg
        .text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim()
        .to_owned();
    let hover_bg = tokens.hover_bg;

    div()
        .id(("collapsed-msg", idx))
        .w_full()
        .px(px(SP_12))
        .py(px(SP_8))
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(tokens.border)
        .bg(tokens.surface(SurfaceLayer::Layer1))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(SP_8))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .on_click(move |_, _, cx| {
            store.update(cx, |s, cx| {
                s.toggle_message_collapse(idx);
                cx.notify();
            });
        })
        .child(icons::icon(icons::chevron_right(), 14.0, tokens.text_muted))
        .child(sender_avatar(
            tokens,
            &msg.sender_name,
            &msg.sender_email,
            22.0,
        ))
        .child(
            div()
                .text_size(px(TYPE_BODY_S))
                .font_weight(WEIGHT_MEDIUM)
                .text_color(tokens.text_primary)
                .child(if msg.sender_name.is_empty() {
                    msg.sender_email.clone()
                } else {
                    msg.sender_name.clone()
                }),
        )
        .child(
            div()
                .flex_1()
                .truncate()
                .text_size(px(TYPE_DETAIL))
                .text_color(tokens.text_muted)
                .child(preview),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(TYPE_DETAIL))
                .text_color(tokens.text_muted)
                .child(msg.date.clone()),
        )
}

fn render_expanded_message(
    idx: usize,
    msg: &MessageItem,
    is_primary: bool,
    html_pane: &Entity<HtmlPane>,
    tokens: &S2Tokens,
    store: Entity<MailStore>,
    reader_entity: Entity<ThreadReaderView>,
) -> gpui_kit::Div {
    let recipients = if msg.to.is_empty() {
        "me".to_owned()
    } else {
        msg.to.join(", ")
    };

    let msg_reply = msg.clone();
    let msg_reply_all = msg.clone();
    let msg_forward = msg.clone();
    let re1 = reader_entity.clone();
    let re2 = reader_entity.clone();
    let re3 = reader_entity;

    let body_el: gpui_kit::AnyElement = if is_primary {
        div()
            .w_full()
            .min_h(px(280.0))
            .child(html_pane.clone())
            .into_any_element()
    } else {
        let mut lines = div()
            .w_full()
            .p(px(SP_12))
            .flex()
            .flex_col()
            .gap(px(SP_4))
            .text_size(px(TYPE_BODY_S))
            .text_color(tokens.text_primary);
        for line in msg.text.lines().take(60) {
            lines = lines.child(if line.is_empty() {
                " ".to_owned()
            } else {
                line.to_owned()
            });
        }
        lines.into_any_element()
    };

    let attachments = if msg.attachments.is_empty() {
        None
    } else {
        let mut strip = div()
            .w_full()
            .pt(px(SP_8))
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(SP_6));
        for att in &msg.attachments {
            strip = strip.child(
                div()
                    .px(px(SP_8))
                    .py(px(SP_4))
                    .rounded(px(RADIUS_PILL))
                    .border_1()
                    .border_color(tokens.border)
                    .bg(tokens.surface(SurfaceLayer::Layer1))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(SP_6))
                    .child(icons::icon(icons::attachment(), 12.0, tokens.text_muted))
                    .child(
                        div()
                            .text_size(px(TYPE_DETAIL))
                            .font_weight(WEIGHT_MEDIUM)
                            .text_color(tokens.text_primary)
                            .child(att.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(TYPE_DETAIL))
                            .text_color(tokens.text_muted)
                            .child(format_bytes(att.size_bytes)),
                    ),
            );
        }
        Some(strip)
    };

    container_card(tokens, SurfaceLayer::Layer2)
        .w_full()
        .p(px(SP_12))
        .flex()
        .flex_col()
        .gap(px(SP_8))
        // Message header (clickable to collapse)
        .child(
            div()
                .id(("expanded-msg-hdr", idx))
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(SP_8))
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.toggle_message_collapse(idx);
                        cx.notify();
                    });
                })
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(SP_8))
                        .child(sender_avatar(
                            tokens,
                            &msg.sender_name,
                            &msg.sender_email,
                            32.0,
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(SP_6))
                                        .child(
                                            div()
                                                .text_size(px(TYPE_TITLE_S))
                                                .font_weight(WEIGHT_BOLD)
                                                .text_color(tokens.text_primary)
                                                .child(if msg.sender_name.is_empty() {
                                                    msg.sender_email.clone()
                                                } else {
                                                    msg.sender_name.clone()
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(TYPE_DETAIL))
                                                .text_color(tokens.text_muted)
                                                .child(format!("<{}>", msg.sender_email)),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(TYPE_DETAIL))
                                        .text_color(tokens.text_muted)
                                        .child(format!("To {recipients}")),
                                ),
                        ),
                )
                .child(
                    div()
                        .text_size(px(TYPE_DETAIL))
                        .text_color(tokens.text_muted)
                        .child(msg.date.clone()),
                ),
        )
        .child(hairline_h(tokens))
        .child(body_el)
        .when_some(attachments, |el, strip| el.child(strip))
        .child(hairline_h(tokens))
        // Inline Reply / Reply All / Forward actions
        .child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(SP_6))
                .child(action_btn(
                    ("msg-reply", idx),
                    tokens,
                    ButtonTone::Secondary,
                    Some(icons::reply()),
                    Some("Reply"),
                    Some("R"),
                    false,
                    move |_, cx| {
                        let m = msg_reply.clone();
                        re1.update(cx, |_, cx| {
                            cx.emit(ReaderEvent::Reply {
                                message: Some(m),
                                reply_all: false,
                                forward: false,
                            });
                        });
                    },
                ))
                .child(action_btn(
                    ("msg-reply-all", idx),
                    tokens,
                    ButtonTone::Quiet,
                    Some(icons::reply()),
                    Some("Reply All"),
                    Some("A"),
                    false,
                    move |_, cx| {
                        let m = msg_reply_all.clone();
                        re2.update(cx, |_, cx| {
                            cx.emit(ReaderEvent::Reply {
                                message: Some(m),
                                reply_all: true,
                                forward: false,
                            });
                        });
                    },
                ))
                .child(action_btn(
                    ("msg-forward", idx),
                    tokens,
                    ButtonTone::Quiet,
                    Some(icons::forward()),
                    Some("Forward"),
                    Some("F"),
                    false,
                    move |_, cx| {
                        let m = msg_forward.clone();
                        re3.update(cx, |_, cx| {
                            cx.emit(ReaderEvent::Reply {
                                message: Some(m),
                                reply_all: false,
                                forward: true,
                            });
                        });
                    },
                )),
        )
}

fn render_sender_context_pane(tokens: &S2Tokens, detail: &ThreadDetail) -> gpui_kit::Div {
    let mut recent = div().w_full().flex().flex_col().gap(px(SP_6));
    if detail.recent_from_sender.is_empty() {
        recent = recent.child(
            div()
                .text_size(px(TYPE_DETAIL))
                .text_color(tokens.text_muted)
                .child("No other recent threads."),
        );
    } else {
        for subject in &detail.recent_from_sender {
            recent = recent.child(
                div()
                    .w_full()
                    .px(px(SP_8))
                    .py(px(SP_6))
                    .rounded(px(RADIUS_MD))
                    .bg(tokens.surface(SurfaceLayer::Layer1))
                    .text_size(px(TYPE_DETAIL))
                    .text_color(tokens.text_secondary)
                    .truncate()
                    .child(subject.clone()),
            );
        }
    }

    surface(tokens, SurfaceLayer::Layer1)
        .w(px(SENDER_PANEL_WIDTH_PX))
        .h_full()
        .flex_shrink_0()
        .p(px(SP_12))
        .flex()
        .flex_col()
        .gap(px(SP_12))
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(SP_6))
                .pt(px(SP_8))
                .child(sender_avatar(
                    tokens,
                    &detail.sender_name,
                    &detail.sender_email,
                    48.0,
                ))
                .child(
                    div()
                        .text_size(px(TYPE_TITLE_S))
                        .font_weight(WEIGHT_BOLD)
                        .text_color(tokens.text_primary)
                        .child(if detail.sender_name.is_empty() {
                            detail.sender_email.clone()
                        } else {
                            detail.sender_name.clone()
                        }),
                )
                .child(
                    div()
                        .text_size(px(TYPE_DETAIL))
                        .text_color(tokens.text_muted)
                        .child(detail.sender_email.clone()),
                )
                .child(
                    div()
                        .text_size(px(TYPE_DETAIL))
                        .text_color(tokens.text_muted)
                        .child(detail.sender_domain.clone()),
                )
                .child(trust_badge(tokens, dmarc_to_trust(detail.dmarc))),
        )
        .child(hairline_h(tokens))
        .child(section_header(tokens, "Recent Threads"))
        .child(recent)
}
