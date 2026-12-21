//! Spectrum 2 Thread Reader (`Layer2`) with idiomatic one-row toolbar (Snooze dropdown,
//! segmented `TabBar` reader modes, More `...` menu), real PFP/logo avatars, draggable
//! Sender Profile split (`h_resizable`), smooth GPU reveal motion, and non-locking `HtmlPane`.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash as _, Hasher as _};

use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, px,
};

use crate::store::{
    DmarcStatus, FolderKind, LayoutMode, MailStore, MessageItem, ReaderMode, SnoozePreset,
    ThreadDetail, UserPrefs,
};
use crate::ui::atoms::{
    container_card, empty_state, hairline_h, hairline_v, kit_btn, pill_tag, row_bond, row_peer,
    section_header, sender_avatar, surface, toolbar_bar, trust_badge,
};
use crate::ui::icons;
use crate::ui::motion;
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

const READER_MODES: [ReaderMode; 3] = [ReaderMode::Original, ReaderMode::Clean, ReaderMode::Text];

pub struct ThreadReaderView {
    store: Entity<MailStore>,
    html_pane: Entity<HtmlPane>,
    sender_split_state: Entity<ResizableState>,
    last_synced_detail_version: u64,
    last_synced_mode: ReaderMode,
    last_synced_prefs_key: Option<(Option<bool>, crate::store::ThemePreset, crate::store::Density, crate::store::UiScale)>,
    _obs: Subscription,
}

impl EventEmitter<ReaderEvent> for ThreadReaderView {}

impl ThreadReaderView {
    pub fn new(store: Entity<MailStore>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let html_pane = cx.new(HtmlPane::new);
        let sender_split_state = cx.new(|_| ResizableState::default());
        let obs = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            html_pane,
            sender_split_state,
            last_synced_detail_version: u64::MAX,
            last_synced_mode: ReaderMode::Original,
            last_synced_prefs_key: None,
            _obs: obs,
        }
    }
}

fn thread_id_hash(id: &str) -> u64 {
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    h.finish()
}

impl Render for ThreadReaderView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let prefs: UserPrefs = store.prefs().clone();
        let tokens = S2Tokens::from_prefs(window, &prefs);
        let reduced = motion::prefers_reduced(prefs.reduced_motion, cx);
        let detail_version = store.detail_version();
        let detail = store.active_detail().cloned();
        let move_targets = store.available_move_targets();
        let selected_row = store
            .selected_thread_id()
            .and_then(|id| store.visible_threads().iter().find(|t| t.id == id));
        let selected_starred = selected_row.map(|t| t.starred).unwrap_or(false);
        let selected_unread = selected_row.map(|t| t.unread).unwrap_or(false);
        let selected_pinned = detail
            .as_ref()
            .is_some_and(|d| store.is_pinned(&d.thread_id));
        let selected_vip = detail
            .as_ref()
            .is_some_and(|d| store.is_vip(&d.sender_email));
        let sender_active_count = detail
            .as_ref()
            .map(|d| store.count_threads_from_sender(&d.sender_email))
            .unwrap_or(0);
        let prefs_key = (prefs.dark_mode, prefs.theme_preset, prefs.density, prefs.ui_scale);
        let needs_pane_sync = self.last_synced_detail_version != detail_version
            || self.last_synced_mode != prefs.reader_mode
            || self.last_synced_prefs_key != Some(prefs_key);

        let Some(detail) = detail else {
            if needs_pane_sync {
                self.last_synced_detail_version = detail_version;
                self.last_synced_mode = prefs.reader_mode;
                self.last_synced_prefs_key = Some(prefs_key);
                self.html_pane.update(cx, |pane, cx| {
                    pane.set_content(
                        None,
                        String::new(),
                        String::new(),
                        prefs.reader_mode,
                        false,
                        prefs.clone(),
                        cx,
                    );
                });
            }
            return surface(&tokens, SurfaceLayer::Layer2)
                .size_full()
                .child(empty_state(
                    &tokens,
                    icons::mail(),
                    "Select a conversation",
                    "Choose a thread from the list or press J / K to navigate.",
                ));
        };

        // Sync HtmlPane ONLY when the active message, reader mode, or theme/density/scale changed.
        let primary_msg_idx = detail
            .messages
            .iter()
            .rposition(|m| !m.collapsed)
            .or_else(|| detail.messages.len().checked_sub(1));

        let primary_has_html = primary_msg_idx
            .and_then(|idx| detail.messages.get(idx))
            .is_some_and(|m| m.html.is_some());

        if needs_pane_sync {
            self.last_synced_detail_version = detail_version;
            self.last_synced_mode = prefs.reader_mode;
            self.last_synced_prefs_key = Some(prefs_key);
            if let Some(idx) = primary_msg_idx {
                let msg = &detail.messages[idx];
                self.html_pane.update(cx, |pane, cx| {
                    pane.set_content(
                        msg.html.clone(),
                        msg.text.clone(),
                        msg.clean_markdown.clone(),
                        prefs.reader_mode,
                        detail.images_allowed,
                        prefs.clone(),
                        cx,
                    );
                });
            }
        }

        let store_handle = self.store.clone();
        let reader_entity = cx.entity();
        let show_back = prefs.layout == LayoutMode::Full;
        let has_unsub = detail
            .messages
            .iter()
            .any(|m| m.unsubscribe_url.is_some() || m.unsubscribe_mailto.is_some());

        // Clean one-row reader toolbar with Gestalt-separated clusters:
        // [Triage: Archive/Trash/Star/Read] | [Organize: Move/Snooze]  <-->  [View: Original/Clean/Text | Browser/Profile/More]
        let toolbar = toolbar_bar(&tokens)
            .child(
                row_bond(&tokens)
                    .when(show_back, |el| {
                        let re = reader_entity.clone();
                        el.child(
                            kit_btn(
                                "reader-back",
                                ButtonTone::Quiet,
                                Some(icons::back()),
                                Some("Back"),
                                Some("Back to list (Esc)"),
                            )
                            .on_click(move |_, _, cx| {
                                re.update(cx, |_, cx| cx.emit(ReaderEvent::BackToList));
                            }),
                        )
                    })
                    .child({
                        let sh = store_handle.clone();
                        kit_btn(
                            "reader-archive",
                            ButtonTone::Quiet,
                            Some(icons::archive()),
                            None,
                            Some("Archive (E)"),
                        )
                        .on_click(move |_, _, cx| {
                            sh.update(cx, |s, cx| {
                                s.archive_selected();
                                cx.notify();
                            });
                        })
                    })
                    .child({
                        let sh = store_handle.clone();
                        kit_btn(
                            "reader-trash",
                            ButtonTone::Quiet,
                            Some(icons::trash()),
                            None,
                            Some("Move to Trash (#)"),
                        )
                        .on_click(move |_, _, cx| {
                            sh.update(cx, |s, cx| {
                                s.trash_selected();
                                cx.notify();
                            });
                        })
                    })
                    .child({
                        let sh = store_handle.clone();
                        kit_btn(
                            "reader-star",
                            ButtonTone::Quiet,
                            Some(if selected_starred {
                                icons::star_filled()
                            } else {
                                icons::star()
                            }),
                            None,
                            Some(if selected_starred {
                                "Unstar (S)"
                            } else {
                                "Star (S)"
                            }),
                        )
                        .selected(selected_starred)
                        .on_click(move |_, _, cx| {
                            sh.update(cx, |s, cx| {
                                s.toggle_star_selected();
                                cx.notify();
                            });
                        })
                    })
                    .child({
                        let sh = store_handle.clone();
                        kit_btn(
                            "reader-unread",
                            ButtonTone::Quiet,
                            Some(if selected_unread {
                                icons::eye()
                            } else {
                                icons::eye_off()
                            }),
                            None,
                            Some(if selected_unread {
                                "Mark as read (U)"
                            } else {
                                "Mark as unread (U)"
                            }),
                        )
                        .on_click(move |_, _, cx| {
                            sh.update(cx, |s, cx| {
                                s.toggle_read_selected();
                                cx.notify();
                            });
                        })
                    })
                    .child(hairline_v(&tokens))
                    // Move / Relabel dropdown
                    .child({
                        let sh = store_handle.clone();
                        let targets = move_targets.clone();
                        let tid_mv = detail.thread_id.clone();
                        kit_btn(
                            "reader-move",
                            ButtonTone::Quiet,
                            Some(icons::folder()),
                            None,
                            Some("Move / Relabel conversation"),
                        )
                        .px(px(6.0))
                        .dropdown_caret(true)
                        .dropdown_menu(move |mut menu, _window, _cx| {
                            for dest in &targets {
                                let sh_d = sh.clone();
                                let dest_c = dest.clone();
                                let tid_c = tid_mv.clone();
                                let label = format!("Move to {}", dest.label());
                                let ic = match dest {
                                    FolderKind::Inbox => icons::inbox(),
                                    FolderKind::Important => icons::sparkles(),
                                    FolderKind::Archive => icons::archive(),
                                    FolderKind::Spam => icons::shield_alert(),
                                    FolderKind::Trash => icons::trash(),
                                    _ => icons::folder(),
                                };
                                menu = menu.item(
                                    PopupMenuItem::new(label)
                                        .icon(ic)
                                        .on_click(move |_, _, cx| {
                                            sh_d.update(cx, |s, cx| {
                                                s.move_thread_to(&tid_c, dest_c.clone());
                                                cx.notify();
                                            });
                                        }),
                                );
                            }
                            menu
                        })
                    })
                    // Snooze Dropdown
                    .child({
                        let sh = store_handle.clone();
                        kit_btn(
                            "reader-snooze",
                            ButtonTone::Quiet,
                            Some(icons::clock()),
                            None,
                            Some("Snooze conversation"),
                        )
                        .px(px(6.0))
                        .dropdown_caret(true)
                        .dropdown_menu(move |mut menu, _window, _cx| {
                            for preset in SnoozePreset::ALL {
                                let sh_p = sh.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(preset.label())
                                        .icon(icons::clock())
                                        .on_click(move |_, _, cx| {
                                            sh_p.update(cx, |s, cx| {
                                                s.snooze_selected(preset);
                                                cx.notify();
                                            });
                                        }),
                                );
                            }
                            let sh_r3 = sh.clone();
                            let sh_r7 = sh.clone();
                            menu.separator()
                                .item(
                                    PopupMenuItem::new("Remind if no reply (3 days)")
                                        .icon(icons::bell())
                                        .on_click(move |_, _, cx| {
                                            sh_r3.update(cx, |s, cx| {
                                                let _ = s.remind_selected_natural("in 3 days");
                                                cx.notify();
                                            });
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new("Remind if no reply (1 week)")
                                        .icon(icons::bell())
                                        .on_click(move |_, _, cx| {
                                            sh_r7.update(cx, |s, cx| {
                                                let _ = s.remind_selected_natural("in 1 week");
                                                cx.notify();
                                            });
                                        }),
                                )
                        })
                    }),
            )
            // Right cluster: Idiomatic Segmented TabBar (Original | Clean | Text) | Browser + Profile + More
            .child(
                row_peer(&tokens)
                    .flex_shrink_0()
                    .child({
                        let sh = store_handle.clone();
                        TabBar::new("reader-mode-tabs")
                            .segmented()
                            .xsmall()
                            .selected_index(prefs.reader_mode as usize)
                            .on_click(move |&idx, _, cx| {
                                if let Some(&mode) = READER_MODES.get(idx) {
                                    sh.update(cx, |s, cx| {
                                        s.set_reader_mode(mode);
                                        cx.notify();
                                    });
                                }
                            })
                            .children(READER_MODES.into_iter().map(|m| Tab::new().label(m.label())))
                    })
                    .when(primary_has_html, |el| {
                        let hp = self.html_pane.clone();
                        el.child(
                            kit_btn(
                                "reader-open-browser",
                                ButtonTone::Quiet,
                                Some(icons::external_link()),
                                None,
                                Some("Open full HTML in browser"),
                            )
                            .on_click(move |_, _, cx| {
                                hp.read(cx).open_in_browser();
                            }),
                        )
                    })
                    .child({
                        let sh = store_handle.clone();
                        let show_sender = prefs.show_sender_panel;
                        kit_btn(
                            "reader-sender-toggle",
                            ButtonTone::Quiet,
                            Some(icons::user()),
                            None,
                            Some("Toggle sender profile panel"),
                        )
                        .selected(show_sender)
                        .on_click(move |_, _, cx| {
                            sh.update(cx, |s, cx| {
                                s.toggle_sender_panel();
                                cx.notify();
                            });
                        })
                    })
                    .child({
                        let sh_panel = store_handle.clone();
                        let sh_clean = store_handle.clone();
                        let sh_text = store_handle.clone();
                        let sh_orig = store_handle.clone();
                        let sh_trust = store_handle.clone();
                        let sh_pin = store_handle.clone();
                        let sh_vip = store_handle.clone();
                        let re_unsub = reader_entity.clone();
                        let sender_email_trust = detail.sender_email.clone();
                        let sender_email_vip = detail.sender_email.clone();
                        let show_sender = prefs.show_sender_panel;
                        let active_mode = prefs.reader_mode;
                        let images_allowed = detail.images_allowed;

                        kit_btn(
                            "reader-more",
                            ButtonTone::Quiet,
                            Some(icons::more()),
                            None,
                            Some("More actions"),
                        )
                        .dropdown_menu(move |mut menu, _window, _cx| {
                            let re_u = re_unsub.clone();
                            let sh_p = sh_pin.clone();
                            let sh_v = sh_vip.clone();
                            let email_v = sender_email_vip.clone();
                            menu = menu
                                .item(
                                    PopupMenuItem::new(if selected_pinned {
                                        "Unpin Thread (P)"
                                    } else {
                                        "Pin to Top (P)"
                                    })
                                    .icon(icons::sparkles())
                                    .on_click(move |_, _, cx| {
                                        sh_p.update(cx, |s, cx| {
                                            s.toggle_pin_selected();
                                            cx.notify();
                                        });
                                    }),
                                )
                                .item(
                                    PopupMenuItem::new(if selected_vip {
                                        "Remove VIP Sender"
                                    } else {
                                        "Mark Sender as VIP"
                                    })
                                    .icon(icons::star())
                                    .on_click(move |_, _, cx| {
                                        sh_v.update(cx, |s, cx| {
                                            s.toggle_vip_sender(&email_v);
                                            cx.notify();
                                        });
                                    }),
                                )
                                .separator()
                                .item(
                                    PopupMenuItem::new("Unsubscribe (Ctrl+U)")
                                        .icon(icons::bell())
                                        .disabled(!has_unsub)
                                        .on_click(move |_, _, cx| {
                                            re_u.update(cx, |_, cx| {
                                                cx.emit(ReaderEvent::Unsubscribe);
                                            });
                                        }),
                                )
                                .item({
                                    let sh = sh_panel.clone();
                                    PopupMenuItem::new("Sender Profile Panel")
                                        .icon(icons::user())
                                        .checked(show_sender)
                                        .on_click(move |_, _, cx| {
                                            sh.update(cx, |s, cx| {
                                                s.toggle_sender_panel();
                                                cx.notify();
                                            });
                                        })
                                })
                                .separator()
                                .item({
                                    let sh = sh_orig.clone();
                                    PopupMenuItem::new("View Original HTML")
                                        .checked(active_mode == ReaderMode::Original)
                                        .on_click(move |_, _, cx| {
                                            sh.update(cx, |s, cx| {
                                                s.set_reader_mode(ReaderMode::Original);
                                                cx.notify();
                                            });
                                        })
                                })
                                .item({
                                    let sh = sh_clean.clone();
                                    PopupMenuItem::new("View Clean Markdown")
                                        .checked(active_mode == ReaderMode::Clean)
                                        .on_click(move |_, _, cx| {
                                            sh.update(cx, |s, cx| {
                                                s.set_reader_mode(ReaderMode::Clean);
                                                cx.notify();
                                            });
                                        })
                                })
                                .item({
                                    let sh = sh_text.clone();
                                    PopupMenuItem::new("View Plain Text")
                                        .checked(active_mode == ReaderMode::Text)
                                        .on_click(move |_, _, cx| {
                                            sh.update(cx, |s, cx| {
                                                s.set_reader_mode(ReaderMode::Text);
                                                cx.notify();
                                            });
                                        })
                                });

                            if !images_allowed {
                                let sh = sh_trust.clone();
                                let email = sender_email_trust.clone();
                                menu = menu.separator().item(
                                    PopupMenuItem::new("Trust Sender Images")
                                        .icon(icons::eye())
                                        .on_click(move |_, _, cx| {
                                            sh.update(cx, |s, cx| {
                                                s.allow_images_for_sender(&email);
                                                cx.notify();
                                            });
                                        }),
                                );
                            }
                            menu
                        })
                    }),
            );

        // DMARC advisory / manual image-blocking banner
        let dmarc_warning = matches!(detail.dmarc, DmarcStatus::Fail | DmarcStatus::Suspicious)
            || !detail.images_allowed;

        let warning_banner = if dmarc_warning {
            let sender_email = detail.sender_email.clone();
            let sh = store_handle.clone();
            let (bg, fg, msg_text) = match (detail.dmarc, detail.images_allowed) {
                (DmarcStatus::Suspicious, true) => (
                    tokens.negative_soft,
                    tokens.negative,
                    "Suspicious sender authentication (DMARC failed).",
                ),
                (DmarcStatus::Suspicious, false) => (
                    tokens.negative_soft,
                    tokens.negative,
                    "Suspicious sender authentication. Remote images are hidden.",
                ),
                (DmarcStatus::Fail, true) => (
                    tokens.notice_soft,
                    tokens.notice,
                    "Unverified sender authentication (DMARC failed).",
                ),
                (DmarcStatus::Fail, false) => (
                    tokens.notice_soft,
                    tokens.notice,
                    "DMARC verification failed for this sender. Remote images are hidden.",
                ),
                (_, false) => (
                    tokens.gray_100,
                    tokens.text_secondary,
                    "Remote images are hidden (manual mode).",
                ),
                _ => unreachable!(),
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
                        el.child(
                            kit_btn(
                                "trust-sender-images",
                                ButtonTone::Secondary,
                                Some(icons::eye()),
                                Some("Trust & load images"),
                                Some("Allow remote images from this sender"),
                            )
                            .on_click(move |_, _, cx| {
                                sh.update(cx, |s, cx| {
                                    s.allow_images_for_sender(&sender_email);
                                    cx.notify();
                                });
                            }),
                        )
                    }),
            )
        } else {
            None
        };

        // Message stack wrapped in GPU upward reveal transition when switching conversations
        let mut msg_inner = div()
            .w_full()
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
                            .min_w_0()
                            .text_size(px(tokens.text(TYPE_HEADING)))
                            .font_weight(WEIGHT_BOLD)
                            .text_color(tokens.text_primary)
                            .child(detail.subject.clone()),
                    )
                    .child(div().flex_shrink_0().child(trust_badge(&tokens, dmarc_to_trust(detail.dmarc)))),
            )
            .when_some(warning_banner, |el, banner| el.child(banner));

        for (idx, msg) in detail.messages.iter().enumerate() {
            if msg.collapsed {
                msg_inner = msg_inner.child(render_collapsed_message(
                    idx,
                    msg,
                    &tokens,
                    store_handle.clone(),
                ));
            } else {
                let is_primary = primary_msg_idx == Some(idx);
                msg_inner = msg_inner.child(render_expanded_message(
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

        let reveal_id = ("reader-reveal", thread_id_hash(&detail.thread_id));
        let msg_stack = div()
            .id("reader-message-stack")
            .size_full()
            .overflow_y_scroll()
            .px(px(SP_16))
            .py(px(SP_16))
            .child(motion::reveal_up(msg_inner, reveal_id, reduced));

        // Main content row: draggable h_resizable when Sender Profile Pane is visible
        let content_row: gpui_kit::AnyElement = if prefs.show_sender_panel {
            h_resizable("reader-sender-split")
                .with_state(&self.sender_split_state)
                .child(
                    resizable_panel()
                        .size_range(px(320.0)..Pixels::MAX)
                        .child(msg_stack),
                )
                .child(
                    resizable_panel()
                        .size(px(240.0))
                        .size_range(px(200.0)..px(320.0))
                        .fixed()
                        .flex_none()
                        .child(render_sender_context_pane(
                            &tokens,
                            &detail,
                            sender_active_count,
                            store_handle.clone(),
                        )),
                )
                .into_any_element()
        } else {
            msg_stack.into_any_element()
        };

        surface(&tokens, SurfaceLayer::Layer2)
            .size_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(hairline_h(&tokens))
            .child(div().flex_1().min_h_0().w_full().child(content_row))
    }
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
            msg.avatar_path.as_deref(),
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
            .flex()
            .flex_col()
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

    let invite_card = msg.invite.as_ref().map(|inv| {
        render_calendar_invite_card(idx, inv, msg.rsvp_status, tokens, store.clone())
    });

    container_card(tokens, SurfaceLayer::Layer2)
        .w_full()
        .min_w_0()
        .overflow_hidden()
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
                        .flex_1()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(SP_8))
                        .min_w_0()
                        .child(sender_avatar(
                            tokens,
                            &msg.sender_name,
                            &msg.sender_email,
                            msg.avatar_path.as_deref(),
                            32.0,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(SP_6))
                                        .min_w_0()
                                        .child(
                                            div()
                                                .flex_shrink_0()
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
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(TYPE_DETAIL))
                                                .text_color(tokens.text_muted)
                                                .child(format!("<{}>", msg.sender_email)),
                                        ),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(TYPE_DETAIL))
                                        .text_color(tokens.text_muted)
                                        .child(format!("To {recipients}")),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(TYPE_DETAIL))
                        .text_color(tokens.text_muted)
                        .child(msg.date.clone()),
                ),
        )
        .child(hairline_h(tokens))
        .when_some(invite_card, |el, card| el.child(card))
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
                .child(
                    kit_btn(
                        ("msg-reply", idx),
                        ButtonTone::Secondary,
                        Some(icons::reply()),
                        Some("Reply"),
                        Some("Reply to sender (R)"),
                    )
                    .on_click(move |_, _, cx| {
                        let m = msg_reply.clone();
                        re1.update(cx, |_, cx| {
                            cx.emit(ReaderEvent::Reply {
                                message: Some(m),
                                reply_all: false,
                                forward: false,
                            });
                        });
                    }),
                )
                .child(
                    kit_btn(
                        ("msg-reply-all", idx),
                        ButtonTone::Quiet,
                        Some(icons::reply()),
                        Some("Reply All"),
                        Some("Reply to all recipients (A)"),
                    )
                    .on_click(move |_, _, cx| {
                        let m = msg_reply_all.clone();
                        re2.update(cx, |_, cx| {
                            cx.emit(ReaderEvent::Reply {
                                message: Some(m),
                                reply_all: true,
                                forward: false,
                            });
                        });
                    }),
                )
                .child(
                    kit_btn(
                        ("msg-forward", idx),
                        ButtonTone::Quiet,
                        Some(icons::forward()),
                        Some("Forward"),
                        Some("Forward message (F)"),
                    )
                    .on_click(move |_, _, cx| {
                        let m = msg_forward.clone();
                        re3.update(cx, |_, cx| {
                            cx.emit(ReaderEvent::Reply {
                                message: Some(m),
                                reply_all: false,
                                forward: true,
                            });
                        });
                    }),
                ),
        )
}

fn render_calendar_invite_card(
    msg_idx: usize,
    inv: &megamail_core::models::Invite,
    current_rsvp: Option<megamail_core::models::Rsvp>,
    tokens: &S2Tokens,
    store: Entity<MailStore>,
) -> gpui_kit::Div {
    use megamail_core::models::Rsvp;

    let title = if inv.summary.trim().is_empty() {
        "Calendar Invitation".to_owned()
    } else {
        inv.summary.clone()
    };
    let when = if inv.start > 0 {
        let start_s = megamail_core::datefmt::date_time(inv.start);
        if inv.end > inv.start {
            format!("{start_s} → {}", megamail_core::datefmt::date_time(inv.end))
        } else {
            start_s
        }
    } else {
        "Time unspecified".to_owned()
    };
    let organizer = inv
        .organizer
        .as_ref()
        .map(|o| o.label().to_owned())
        .unwrap_or_default();
    let guest_count = inv.guests().count();
    let status_pill = if inv.cancelled {
        Some(pill_tag(tokens, tokens.negative_soft, tokens.negative, "Cancelled"))
    } else {
        current_rsvp.map(|r| match r {
            Rsvp::Accepted => pill_tag(tokens, tokens.positive_soft, tokens.positive, "Going"),
            Rsvp::Tentative => pill_tag(tokens, tokens.notice_soft, tokens.notice, "Maybe"),
            Rsvp::Declined => pill_tag(tokens, tokens.negative_soft, tokens.negative, "Declined"),
        })
    };

    let sh_yes = store.clone();
    let sh_maybe = store.clone();
    let sh_no = store;

    div()
        .w_full()
        .p(px(SP_12))
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(tokens.accent)
        .bg(tokens.surface(SurfaceLayer::Layer1))
        .flex()
        .flex_col()
        .gap(px(SP_8))
        .child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(SP_8))
                .child(
                    row_bond(tokens)
                        .min_w_0()
                        .child(icons::icon(icons::clock(), 15.0, tokens.accent))
                        .child(
                            div()
                                .text_size(px(TYPE_TITLE_S))
                                .font_weight(WEIGHT_BOLD)
                                .text_color(tokens.text_primary)
                                .truncate()
                                .child(title),
                        ),
                )
                .when_some(status_pill, |el, pill| el.child(pill)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .text_size(px(TYPE_DETAIL))
                .text_color(tokens.text_secondary)
                .child(when)
                .when(!inv.location.trim().is_empty(), |el| {
                    el.child(format!("Location: {}", inv.location.trim()))
                })
                .when(!organizer.is_empty() || guest_count > 0, |el| {
                    el.child(format!(
                        "Organizer: {organizer}{}",
                        if guest_count > 0 {
                            format!(" · {guest_count} guests")
                        } else {
                            String::new()
                        }
                    ))
                }),
        )
        .when(!inv.cancelled, |el| {
            el.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(SP_6))
                    .child(
                        kit_btn(
                            ("rsvp-accept", msg_idx),
                            if current_rsvp == Some(Rsvp::Accepted) {
                                ButtonTone::Accent
                            } else {
                                ButtonTone::Secondary
                            },
                            Some(icons::check()),
                            Some("Accept"),
                            Some("Send iCalendar Accept RSVP"),
                        )
                        .xsmall()
                        .on_click(move |_, _, cx| {
                            sh_yes.update(cx, |s, cx| {
                                let _ = s.respond_to_invite(msg_idx, Rsvp::Accepted);
                                cx.notify();
                            });
                        }),
                    )
                    .child(
                        kit_btn(
                            ("rsvp-maybe", msg_idx),
                            if current_rsvp == Some(Rsvp::Tentative) {
                                ButtonTone::Accent
                            } else {
                                ButtonTone::Secondary
                            },
                            Some(icons::clock()),
                            Some("Maybe"),
                            Some("Send iCalendar Tentative RSVP"),
                        )
                        .xsmall()
                        .on_click(move |_, _, cx| {
                            sh_maybe.update(cx, |s, cx| {
                                let _ = s.respond_to_invite(msg_idx, Rsvp::Tentative);
                                cx.notify();
                            });
                        }),
                    )
                    .child(
                        kit_btn(
                            ("rsvp-decline", msg_idx),
                            if current_rsvp == Some(Rsvp::Declined) {
                                ButtonTone::Negative
                            } else {
                                ButtonTone::Secondary
                            },
                            Some(icons::close()),
                            Some("Decline"),
                            Some("Send iCalendar Decline RSVP"),
                        )
                        .xsmall()
                        .on_click(move |_, _, cx| {
                            sh_no.update(cx, |s, cx| {
                                let _ = s.respond_to_invite(msg_idx, Rsvp::Declined);
                                cx.notify();
                            });
                        }),
                    ),
            )
        })
}

fn render_sender_context_pane(
    tokens: &S2Tokens,
    detail: &ThreadDetail,
    sender_active_count: usize,
    store: Entity<MailStore>,
) -> gpui_kit::Div {
    let hover_bg = tokens.hover_bg;
    let mut recent = div().w_full().flex().flex_col().gap(px(SP_6));
    if detail.recent_from_sender.is_empty() {
        recent = recent.child(
            div()
                .text_size(px(TYPE_DETAIL))
                .text_color(tokens.text_muted)
                .child("No other recent threads."),
        );
    } else {
        for (idx, subject) in detail.recent_from_sender.iter().enumerate() {
            let subj_click = subject.clone();
            let sh = store.clone();
            recent = recent.child(
                div()
                    .id(("sender-recent-thread", idx))
                    .w_full()
                    .px(px(SP_8))
                    .py(px(SP_6))
                    .rounded(px(RADIUS_MD))
                    .bg(tokens.surface(SurfaceLayer::Layer2))
                    .border_1()
                    .border_color(tokens.border)
                    .text_size(px(TYPE_DETAIL))
                    .text_color(tokens.text_secondary)
                    .truncate()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(move |_, _, cx| {
                        sh.update(cx, |s, cx| {
                            if let Some(tid) = s
                                .visible_threads()
                                .iter()
                                .find(|t| t.subject == subj_click)
                                .map(|t| t.id.clone())
                            {
                                s.select_thread(Some(tid));
                            } else {
                                s.set_search_query(subj_click.clone());
                            }
                            cx.notify();
                        });
                    })
                    .child(subject.clone()),
            );
        }
    }

    surface(tokens, SurfaceLayer::Layer1)
        .w_full()
        .h_full()
        .p(px(SP_12))
        .flex()
        .flex_col()
        .gap(px(SP_12))
        .overflow_hidden()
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
                    detail.avatar_path.as_deref(),
                    56.0,
                ))
                .child(
                    div()
                        .max_w_full()
                        .truncate()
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
                        .max_w_full()
                        .truncate()
                        .text_size(px(TYPE_DETAIL))
                        .text_color(tokens.text_muted)
                        .child(detail.sender_email.clone()),
                )
                .child(
                    div()
                        .max_w_full()
                        .truncate()
                        .text_size(px(TYPE_DETAIL))
                        .text_color(tokens.text_muted)
                        .child(detail.sender_domain.clone()),
                )
                .child(trust_badge(tokens, dmarc_to_trust(detail.dmarc))),
        )
        .child(hairline_h(tokens))
        .child(section_header(
            tokens,
            &format!("Sender Sweep ({sender_active_count})"),
        ))
        .child({
            let sh_all = store.clone();
            let sh_keep = store.clone();
            let sh_trash = store.clone();
            let email1 = detail.sender_email.clone();
            let email2 = detail.sender_email.clone();
            let email3 = detail.sender_email.clone();
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(SP_4))
                .child(
                    kit_btn(
                        "sender-sweep-archive",
                        ButtonTone::Secondary,
                        Some(icons::archive()),
                        Some(&format!("Archive all ({sender_active_count})")),
                        Some("Archive every active thread from this sender (with Undo)"),
                    )
                    .xsmall()
                    .w_full()
                    .on_click(move |_, _, cx| {
                        sh_all.update(cx, |s, cx| {
                            s.sweep_sender(&email1, false, false);
                            cx.notify();
                        });
                    }),
                )
                .child(
                    kit_btn(
                        "sender-sweep-keep",
                        ButtonTone::Quiet,
                        Some(icons::archive()),
                        Some("Keep latest, archive older"),
                        Some("Keep newest thread and archive older ones from this sender"),
                    )
                    .xsmall()
                    .w_full()
                    .on_click(move |_, _, cx| {
                        sh_keep.update(cx, |s, cx| {
                            s.sweep_sender(&email2, true, false);
                            cx.notify();
                        });
                    }),
                )
                .child(
                    kit_btn(
                        "sender-sweep-trash",
                        ButtonTone::Negative,
                        Some(icons::trash()),
                        Some("Trash all from sender"),
                        Some("Move all active threads from this sender to Trash (with Undo)"),
                    )
                    .xsmall()
                    .w_full()
                    .on_click(move |_, _, cx| {
                        sh_trash.update(cx, |s, cx| {
                            s.sweep_sender(&email3, false, true);
                            cx.notify();
                        });
                    }),
                )
        })
        .child(hairline_h(tokens))
        .child(section_header(tokens, "Recent Threads"))
        .child(
            div()
                .id("sender-recent-scroll")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .child(recent),
        )
}
