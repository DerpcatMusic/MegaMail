//! Organized, date-grouped Spectrum 2 thread list (`Layer2`) backed by `v_virtual_list`
//! with Filter/Sort/Layout dropdowns, pill `TabBar` splits, real avatars, and row context menus.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    Selectable as _, Sizable as _, VirtualListScrollHandle, v_virtual_list,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, ScrollStrategy, SharedString, Size,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px, size,
};

use crate::store::{
    Density, DmarcStatus, FilterMode, FolderKind, LayoutMode, MailStore, SnoozePreset, SortMode,
    SplitKind, ThreadRow, UiScale,
};
use crate::ui::atoms::{
    date_group_header, empty_state, hairline_h, hairline_v, kit_btn, pill_tag, row_bond, row_peer,
    sender_avatar, status_dot, surface, toolbar_bar,
};
use crate::ui::icons;
use crate::ui::tokens::{
    ButtonTone, RADIUS_MD, RADIUS_PILL, S2Tokens, SP_4, SP_6, SP_8, SP_12, SurfaceLayer,
    TYPE_BODY_S, TYPE_DETAIL, TYPE_TITLE_S, WEIGHT_BOLD, WEIGHT_MEDIUM, WEIGHT_REGULAR,
};

/// Events emitted by [`ThreadListView`] to [`WorkspaceView`].
#[derive(Clone, Debug)]
pub enum ThreadListEvent {
    OpenThread(String),
    RequestSync,
    ReplyThread {
        thread_id: String,
        reply_all: bool,
        forward: bool,
    },
}

#[derive(Clone, Debug)]
enum ListEntry {
    Header { label: String, count: usize },
    Thread(usize),
}

fn build_list_entries(
    threads: &[ThreadRow],
    header_h: f32,
    row_h: f32,
) -> (Vec<ListEntry>, Rc<Vec<Size<Pixels>>>) {
    let mut entries = Vec::with_capacity(threads.len() + 4);
    let mut sizes = Vec::with_capacity(threads.len() + 4);

    let mut i = 0;
    while i < threads.len() {
        let group = if threads[i].date_group.is_empty() {
            "Earlier"
        } else {
            threads[i].date_group.as_str()
        };
        let mut end = i + 1;
        while end < threads.len() {
            let next_group = if threads[end].date_group.is_empty() {
                "Earlier"
            } else {
                threads[end].date_group.as_str()
            };
            if next_group != group {
                break;
            }
            end += 1;
        }
        let count = end - i;
        entries.push(ListEntry::Header {
            label: group.to_owned(),
            count,
        });
        sizes.push(size(px(1.0), px(header_h)));
        for idx in i..end {
            entries.push(ListEntry::Thread(idx));
            sizes.push(size(px(1.0), px(row_h)));
        }
        i = end;
    }

    (entries, Rc::new(sizes))
}

pub struct ThreadListView {
    store: Entity<MailStore>,
    search_input: Entity<InputState>,
    scroll_handle: VirtualListScrollHandle,
    cached_version: u64,
    cached_density: Density,
    cached_scale: UiScale,
    entries: Vec<ListEntry>,
    item_sizes: Rc<Vec<Size<Pixels>>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ThreadListEvent> for ThreadListView {}

impl ThreadListView {
    pub fn new(store: Entity<MailStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial_q = store.read(cx).search_query().to_owned();
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search mail… (/)")
                .clean_on_escape()
                .default_value(initial_q)
        });

        let sub_input = cx.subscribe_in(&search_input, window, {
            let store = store.clone();
            move |_, input, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    let q = input.read(cx).value().to_string();
                    store.update(cx, |s, cx| {
                        s.set_search_query(q);
                        cx.notify();
                    });
                }
            }
        });

        let sub_store = cx.observe(&store, |_, _, cx| cx.notify());

        Self {
            store,
            search_input,
            scroll_handle: VirtualListScrollHandle::new(),
            cached_version: u64::MAX,
            cached_density: Density::Comfortable,
            cached_scale: UiScale::Default,
            entries: Vec::new(),
            item_sizes: Rc::new(Vec::new()),
            _subscriptions: vec![sub_input, sub_store],
        }
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input
            .update(cx, |input, cx| input.focus(window, cx));
    }

    pub fn scroll_selected_into_view(&self, cx: &Context<Self>) {
        let store = self.store.read(cx);
        let Some(sel_id) = store.selected_thread_id() else {
            return;
        };
        let threads = store.visible_threads();
        let Some(thread_idx) = threads.iter().position(|t| t.id == sel_id) else {
            return;
        };
        if let Some(entry_idx) = self
            .entries
            .iter()
            .position(|e| matches!(e, ListEntry::Thread(i) if *i == thread_idx))
        {
            self.scroll_handle
                .scroll_to_item(entry_idx, ScrollStrategy::Nearest);
        }
    }

    fn render_entries(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let store = self.store.read(cx);
        let tokens = S2Tokens::from_prefs(window, store.prefs());
        let selected_id = store.selected_thread_id();
        let is_screener = store.active_split() == SplitKind::Screener;
        let any_checked = store.checked_count() > 0;
        let move_targets = store.available_move_targets();
        let threads = store.visible_threads();

        let store_handle = self.store.clone();
        let list_entity = cx.entity();

        range
            .filter_map(|entry_idx| {
                let entry = self.entries.get(entry_idx)?;
                match entry {
                    ListEntry::Header { label, count } => {
                        Some(date_group_header(&tokens, label, *count).into_any_element())
                    }
                    ListEntry::Thread(thread_idx) => {
                        let row = threads.get(*thread_idx)?;
                        let selected = selected_id == Some(row.id.as_str());
                        let checked = store.is_checked(&row.id);
                        let pinned = store.is_pinned(&row.id);
                        let is_vip = store.is_vip(&row.sender_email);
                        Some(
                            render_thread_row(
                                *thread_idx,
                                row,
                                selected,
                                checked,
                                pinned,
                                is_vip,
                                any_checked,
                                is_screener,
                                &move_targets,
                                &tokens,
                                store_handle.clone(),
                                list_entity.clone(),
                            )
                            .into_any_element(),
                        )
                    }
                }
            })
            .collect()
    }
}

#[allow(clippy::too_many_arguments)]
fn render_thread_row(
    idx: usize,
    row: &ThreadRow,
    selected: bool,
    checked: bool,
    pinned: bool,
    is_vip: bool,
    any_checked: bool,
    is_screener: bool,
    move_targets: &[FolderKind],
    tokens: &S2Tokens,
    store: Entity<MailStore>,
    list_entity: Entity<ThreadListView>,
) -> impl IntoElement {
    let tid = row.id.clone();
    let tid_click = tid.clone();
    let hover_bg = tokens.hover_bg;
    let group_name: gpui_kit::SharedString = format!("thread-row-{idx}").into();

    let sender_display = if row.sender_name.is_empty() {
        row.sender_email.clone()
    } else {
        row.sender_name.clone()
    };

    let dmarc_bad = matches!(row.dmarc, DmarcStatus::Fail | DmarcStatus::Suspicious);

    // Compact hover quick-actions using idiomatic GPUI Kit Buttons with tooltips
    let quick_actions = {
        let s_arch = store.clone();
        let tid_arch = tid.clone();
        let s_star = store.clone();
        let tid_star = tid.clone();
        let s_read = store.clone();
        let tid_read = tid.clone();
        let s_trash = store.clone();
        let tid_trash = tid.clone();
        let starred = row.starred;
        let unread = row.unread;

        div()
            .absolute()
            .right(px(SP_8))
            .bottom(px(SP_6))
            .px(px(SP_4))
            .py(px(2.0))
            .rounded(px(RADIUS_MD))
            .bg(tokens.surface(SurfaceLayer::Elevated))
            .border_1()
            .border_color(tokens.border)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .opacity(0.0)
            .group_hover(group_name.clone(), |s| s.opacity(1.0))
            .child(
                kit_btn(
                    ("row-archive", idx),
                    ButtonTone::Quiet,
                    Some(icons::archive()),
                    None,
                    Some("Archive (E)"),
                )
                .xsmall()
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    s_arch.update(cx, |s, cx| {
                        s.select_thread(Some(tid_arch.clone()));
                        s.archive_selected();
                        cx.notify();
                    });
                }),
            )
            .child(
                kit_btn(
                    ("row-star", idx),
                    ButtonTone::Quiet,
                    Some(if starred {
                        icons::star_filled()
                    } else {
                        icons::star()
                    }),
                    None,
                    Some(if starred { "Unstar (S)" } else { "Star (S)" }),
                )
                .xsmall()
                .selected(starred)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    s_star.update(cx, |s, cx| {
                        s.select_thread(Some(tid_star.clone()));
                        s.toggle_star_selected();
                        cx.notify();
                    });
                }),
            )
            .child(
                kit_btn(
                    ("row-read", idx),
                    ButtonTone::Quiet,
                    Some(if unread {
                        icons::eye()
                    } else {
                        icons::eye_off()
                    }),
                    None,
                    Some(if unread {
                        "Mark as read (U)"
                    } else {
                        "Mark as unread (U)"
                    }),
                )
                .xsmall()
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    s_read.update(cx, |s, cx| {
                        s.select_thread(Some(tid_read.clone()));
                        s.toggle_read_selected();
                        cx.notify();
                    });
                }),
            )
            .child(
                kit_btn(
                    ("row-trash", idx),
                    ButtonTone::Quiet,
                    Some(icons::trash()),
                    None,
                    Some("Move to Trash (#)"),
                )
                .xsmall()
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    s_trash.update(cx, |s, cx| {
                        s.select_thread(Some(tid_trash.clone()));
                        s.trash_selected();
                        cx.notify();
                    });
                }),
            )
    };

    let screener_pills = if is_screener {
        let s_allow = store.clone();
        let tid_allow = tid.clone();
        let s_block = store.clone();
        let tid_block = tid.clone();
        Some(
            div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(SP_4))
                .child(
                    kit_btn(
                        ("screener-allow", idx),
                        ButtonTone::Secondary,
                        Some(icons::check()),
                        Some("Allow"),
                        Some("Allow sender into Inbox (Y)"),
                    )
                    .xsmall()
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        s_allow.update(cx, |s, cx| {
                            s.select_thread(Some(tid_allow.clone()));
                            s.screener_decision(true);
                            cx.notify();
                        });
                    }),
                )
                .child(
                    kit_btn(
                        ("screener-block", idx),
                        ButtonTone::Negative,
                        Some(icons::close()),
                        Some("Block"),
                        Some("Block sender (N)"),
                    )
                    .xsmall()
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        s_block.update(cx, |s, cx| {
                            s.select_thread(Some(tid_block.clone()));
                            s.screener_decision(false);
                            cx.notify();
                        });
                    }),
                ),
        )
    } else {
        None
    };

    let row_bg = if checked {
        tokens.accent_soft
    } else if selected {
        tokens.selected_bg
    } else {
        tokens.surface(SurfaceLayer::Layer2)
    };

    let store_click = store.clone();
    let store_check = store.clone();
    let tid_check = tid.clone();
    let list_click = list_entity.clone();
    let store_ctx = store;
    let list_ctx = list_entity;
    let tid_ctx = tid;
    let sender_email_ctx = row.sender_email.clone();
    let move_targets_ctx = move_targets.to_vec();
    let starred_ctx = row.starred;
    let unread_ctx = row.unread;
    let pinned_ctx = pinned;
    let vip_ctx = is_vip;

    let snippet_tail = if row.snippet.trim().is_empty() {
        String::new()
    } else {
        format!(" — {}", row.snippet.trim())
    };

    // Avatar/Logo <-> Checkbox morph: checkbox stays completely hidden until the user
    // hovers directly over the sender avatar/logo (or the row is checked / bulk-select active).
    let avatar_sz = tokens.avatar_row_size();
    let avatar_group: SharedString = format!("row-avatar-{idx}").into();
    let show_checkbox_always = checked || any_checked;
    let avatar_checkbox_slot = div()
        .id(("row-check", idx))
        .group(avatar_group.clone())
        .relative()
        .w(px(avatar_sz))
        .h(px(avatar_sz))
        .flex_shrink_0()
        .cursor_pointer()
        .on_click(move |ev, _, cx| {
            cx.stop_propagation();
            let shift = ev.modifiers().shift;
            store_check.update(cx, |s, cx| {
                if shift {
                    s.check_range_to(&tid_check);
                } else {
                    s.toggle_check_thread(&tid_check);
                }
                cx.notify();
            });
        })
        // Underlying sender logo / avatar (fades out when checkbox takes over)
        .child(
            div()
                .w_full()
                .h_full()
                .when(show_checkbox_always, |el| el.opacity(0.0))
                .when(!show_checkbox_always, |el| {
                    el.group_hover(avatar_group.clone(), |s| s.opacity(0.0))
                })
                .child(sender_avatar(
                    tokens,
                    &row.sender_name,
                    &row.sender_email,
                    row.avatar_path.as_deref(),
                    avatar_sz,
                )),
        )
        // Checkbox overlay: 0% opacity by default, reveals cleanly on avatar hover or when active
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(RADIUS_PILL))
                .bg(if checked {
                    tokens.accent
                } else {
                    tokens.surface(SurfaceLayer::Layer2)
                })
                .border_1()
                .border_color(if checked {
                    tokens.accent
                } else {
                    tokens.border_strong
                })
                .flex()
                .items_center()
                .justify_center()
                .when(!show_checkbox_always, |el| {
                    el.opacity(0.0)
                        .group_hover(avatar_group.clone(), |s| s.opacity(1.0))
                })
                .when(checked, |el| {
                    el.child(icons::icon(icons::check(), 13.0, tokens.on_accent))
                }),
        );

    div()
        .id(("thread-row", idx))
        .group(group_name)
        .relative()
        .w_full()
        .h(px(tokens.row_height()))
        .px(px(tokens.pad_x()))
        .py(px(tokens.pad_y()))
        .bg(row_bg)
        .border_b_1()
        .border_color(tokens.border)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(tokens.gap_peer()))
        .cursor_pointer()
        .when(!selected && !checked, |el| el.hover(move |s| s.bg(hover_bg)))
        .on_click(move |ev, _, cx| {
            if ev.modifiers().shift {
                store_click.update(cx, |s, cx| {
                    s.check_range_to(&tid_click);
                    cx.notify();
                });
                return;
            }
            if ev.modifiers().control {
                store_click.update(cx, |s, cx| {
                    s.toggle_check_thread(&tid_click);
                    cx.notify();
                });
                return;
            }
            store_click.update(cx, |s, cx| {
                s.select_thread(Some(tid_click.clone()));
                cx.notify();
            });
            list_click.update(cx, |_, cx| {
                cx.emit(ThreadListEvent::OpenThread(tid_click.clone()));
            });
        })
        // Gestalt leading group: conditional unread dot (no dead gap on read rows!) + avatar/checkbox morph
        .child(
            row_bond(tokens)
                .flex_shrink_0()
                .when(row.unread, |el| el.child(status_dot(tokens)))
                .child(avatar_checkbox_slot),
        )
        // Tightly bonded 2-line content column (sender+meta tightly coupled to subject+snippet)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                // Line 1: Sender + semantic pills + timestamp
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(tokens.gap_peer()))
                        .child(
                            row_bond(tokens)
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(tokens.text(TYPE_TITLE_S)))
                                        .font_weight(if row.unread {
                                            WEIGHT_BOLD
                                        } else {
                                            WEIGHT_MEDIUM
                                        })
                                        .text_color(if selected {
                                            tokens.selected_fg
                                        } else {
                                            tokens.text_primary
                                        })
                                        .child(sender_display),
                                )
                                .when(dmarc_bad, |el| {
                                    let (bg, fg, lbl) = if row.dmarc == DmarcStatus::Suspicious {
                                        (tokens.negative_soft, tokens.negative, "Suspicious")
                                    } else {
                                        (tokens.notice_soft, tokens.notice, "Unverified")
                                    };
                                    el.child(pill_tag(tokens, bg, fg, lbl))
                                })
                                .when(pinned, |el| {
                                    el.child(pill_tag(
                                        tokens,
                                        tokens.accent_soft,
                                        tokens.accent,
                                        "Pinned",
                                    ))
                                })
                                .when(is_vip, |el| {
                                    el.child(pill_tag(
                                        tokens,
                                        tokens.notice_soft,
                                        tokens.notice,
                                        "VIP",
                                    ))
                                })
                                .when(row.starred, |el| {
                                    el.child(icons::icon(icons::star_filled(), 12.0, tokens.notice))
                                })
                                .when(row.has_attachments, |el| {
                                    el.child(icons::icon(
                                        icons::attachment(),
                                        12.0,
                                        tokens.text_muted,
                                    ))
                                })
                                .when(row.message_count > 1, |el| {
                                    el.child(pill_tag(
                                        tokens,
                                        tokens.gray_100,
                                        tokens.text_muted,
                                        row.message_count.to_string(),
                                    ))
                                })
                                .when(row.needs_reply, |el| {
                                    el.child(pill_tag(
                                        tokens,
                                        tokens.notice_soft,
                                        tokens.notice,
                                        "Follow up",
                                    ))
                                }),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(tokens.text(TYPE_DETAIL)))
                                .text_color(tokens.text_muted)
                                .child(row.timestamp.clone()),
                        ),
                )
                // Line 2: Subject + subtle — snippet + hover quick actions / screener pills
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(SP_6))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_baseline()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .max_w(px(260.0))
                                        .truncate()
                                        .text_size(px(tokens.text(TYPE_BODY_S)))
                                        .font_weight(if row.unread {
                                            WEIGHT_MEDIUM
                                        } else {
                                            WEIGHT_REGULAR
                                        })
                                        .text_color(tokens.text_primary)
                                        .child(row.subject.clone()),
                                )
                                .when(!snippet_tail.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(tokens.text(TYPE_DETAIL)))
                                            .text_color(tokens.text_muted)
                                            .child(snippet_tail),
                                    )
                                }),
                        )
                        .when_some(screener_pills, |el, pills| el.child(pills)),
                ),
        )
        .when(!is_screener, |el| el.child(quick_actions))
        .context_menu(move |mut menu, _window, _cx| {
            let le_r = list_ctx.clone();
            let tid_r = tid_ctx.clone();
            let le_ra = list_ctx.clone();
            let tid_ra = tid_ctx.clone();
            let le_f = list_ctx.clone();
            let tid_f = tid_ctx.clone();

            let sh_arch = store_ctx.clone();
            let tid_arch = tid_ctx.clone();
            let sh_star = store_ctx.clone();
            let tid_star = tid_ctx.clone();
            let sh_pin = store_ctx.clone();
            let tid_pin = tid_ctx.clone();
            let sh_vip = store_ctx.clone();
            let email_vip = sender_email_ctx.clone();
            let sh_read = store_ctx.clone();
            let tid_read = tid_ctx.clone();
            let sh_snooze = store_ctx.clone();
            let tid_snooze = tid_ctx.clone();
            let sh_unsub = store_ctx.clone();
            let tid_unsub = tid_ctx.clone();
            let sh_trash = store_ctx.clone();
            let tid_trash = tid_ctx.clone();
            let sh_sel_sender = store_ctx.clone();
            let email_sel = sender_email_ctx.clone();
            let sh_sweep_all = store_ctx.clone();
            let email_sweep_all = sender_email_ctx.clone();
            let sh_sweep_keep = store_ctx.clone();
            let email_sweep_keep = sender_email_ctx.clone();
            let sh_sweep_trash = store_ctx.clone();
            let email_sweep_trash = sender_email_ctx.clone();

            menu = menu
                .item(
                    PopupMenuItem::new("Select all from this sender")
                        .icon(icons::check())
                        .on_click(move |_, _, cx| {
                            sh_sel_sender.update(cx, |s, cx| {
                                s.select_by_sender(&email_sel);
                                cx.notify();
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new("Sweep: Archive all from sender")
                        .icon(icons::archive())
                        .on_click(move |_, _, cx| {
                            sh_sweep_all.update(cx, |s, cx| {
                                s.sweep_sender(&email_sweep_all, false, false);
                                cx.notify();
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new("Sweep: Keep latest & archive older")
                        .icon(icons::archive())
                        .on_click(move |_, _, cx| {
                            sh_sweep_keep.update(cx, |s, cx| {
                                s.sweep_sender(&email_sweep_keep, true, false);
                                cx.notify();
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new("Sweep: Trash all from sender")
                        .icon(icons::trash())
                        .on_click(move |_, _, cx| {
                            sh_sweep_trash.update(cx, |s, cx| {
                                s.sweep_sender(&email_sweep_trash, false, true);
                                cx.notify();
                            });
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new("Reply")
                        .icon(icons::reply())
                        .on_click(move |_, _, cx| {
                            le_r.update(cx, |_, cx| {
                                cx.emit(ThreadListEvent::ReplyThread {
                                    thread_id: tid_r.clone(),
                                    reply_all: false,
                                    forward: false,
                                });
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new("Reply All")
                        .icon(icons::reply())
                        .on_click(move |_, _, cx| {
                            le_ra.update(cx, |_, cx| {
                                cx.emit(ThreadListEvent::ReplyThread {
                                    thread_id: tid_ra.clone(),
                                    reply_all: true,
                                    forward: false,
                                });
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new("Forward")
                        .icon(icons::forward())
                        .on_click(move |_, _, cx| {
                            le_f.update(cx, |_, cx| {
                                cx.emit(ThreadListEvent::ReplyThread {
                                    thread_id: tid_f.clone(),
                                    reply_all: false,
                                    forward: true,
                                });
                            });
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new("Archive (E)")
                        .icon(icons::archive())
                        .on_click(move |_, _, cx| {
                            sh_arch.update(cx, |s, cx| {
                                s.select_thread(Some(tid_arch.clone()));
                                s.archive_selected();
                                cx.notify();
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(if starred_ctx {
                        "Unstar (S)"
                    } else {
                        "Star (S)"
                    })
                    .icon(if starred_ctx {
                        icons::star_off()
                    } else {
                        icons::star()
                    })
                    .on_click(move |_, _, cx| {
                        sh_star.update(cx, |s, cx| {
                            s.select_thread(Some(tid_star.clone()));
                            s.toggle_star_selected();
                            cx.notify();
                        });
                    }),
                )
                .item(
                    PopupMenuItem::new(if pinned_ctx {
                        "Unpin Thread (P)"
                    } else {
                        "Pin to Top (P)"
                    })
                    .icon(icons::sparkles())
                    .on_click(move |_, _, cx| {
                        sh_pin.update(cx, |s, cx| {
                            s.select_thread(Some(tid_pin.clone()));
                            s.toggle_pin_selected();
                            cx.notify();
                        });
                    }),
                )
                .item(
                    PopupMenuItem::new(if vip_ctx {
                        "Remove VIP Sender"
                    } else {
                        "Mark Sender as VIP"
                    })
                    .icon(icons::star())
                    .on_click(move |_, _, cx| {
                        sh_vip.update(cx, |s, cx| {
                            s.toggle_vip_sender(&email_vip);
                            cx.notify();
                        });
                    }),
                )
                .item(
                    PopupMenuItem::new(if unread_ctx {
                        "Mark as Read (U)"
                    } else {
                        "Mark as Unread (U)"
                    })
                    .icon(if unread_ctx {
                        icons::eye()
                    } else {
                        icons::eye_off()
                    })
                    .on_click(move |_, _, cx| {
                        sh_read.update(cx, |s, cx| {
                            s.select_thread(Some(tid_read.clone()));
                            s.toggle_read_selected();
                            cx.notify();
                        });
                    }),
                )
                .item(
                    PopupMenuItem::new("Snooze Tomorrow")
                        .icon(icons::clock())
                        .on_click(move |_, _, cx| {
                            sh_snooze.update(cx, |s, cx| {
                                s.select_thread(Some(tid_snooze.clone()));
                                s.snooze_selected(SnoozePreset::TomorrowMorning);
                                cx.notify();
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new("Unsubscribe")
                        .icon(icons::bell())
                        .on_click(move |_, _, cx| {
                            sh_unsub.update(cx, |s, cx| {
                                s.select_thread(Some(tid_unsub.clone()));
                                let _ = s.unsubscribe_selected();
                                cx.notify();
                            });
                        }),
                )
                .separator();

            for dest in &move_targets_ctx {
                if matches!(dest, FolderKind::Archive | FolderKind::Trash) {
                    continue;
                }
                let sh_mv = store_ctx.clone();
                let tid_mv = tid_ctx.clone();
                let dest_c = dest.clone();
                let label = format!("Move to {}", dest.label());
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .icon(icons::folder())
                        .on_click(move |_, _, cx| {
                            sh_mv.update(cx, |s, cx| {
                                s.move_thread_to(&tid_mv, dest_c.clone());
                                cx.notify();
                            });
                        }),
                );
            }

            menu.separator().item(
                PopupMenuItem::new("Move to Trash (#)")
                    .icon(icons::trash())
                    .on_click(move |_, _, cx| {
                        sh_trash.update(cx, |s, cx| {
                            s.select_thread(Some(tid_trash.clone()));
                            s.trash_selected();
                            cx.notify();
                        });
                    }),
            )
        })
}

impl Render for ThreadListView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let prefs = store.prefs().clone();
        let tokens = S2Tokens::from_prefs(window, &prefs);
        let folder_label = store.active_folder().label();
        let show_splits = *store.active_folder() == FolderKind::Inbox;
        let active_split = store.active_split();
        let active_filter = store.filter_mode();
        let active_sort = store.sort_mode();
        let checked_count = store.checked_count();
        let move_targets = store.available_move_targets();
        let split_counts: Vec<(SplitKind, usize)> = SplitKind::ALL
            .into_iter()
            .map(|s| (s, store.split_count(s)))
            .collect();
        let list_ver = store.list_version();
        let threads_snapshot = store.visible_threads();
        let thread_count = threads_snapshot.len();
        if self.cached_version != list_ver
            || self.cached_density != prefs.density
            || self.cached_scale != prefs.ui_scale
        {
            let (entries, item_sizes) = build_list_entries(
                threads_snapshot,
                tokens.date_header_height(),
                tokens.row_height(),
            );
            self.entries = entries;
            self.item_sizes = item_sizes;
            self.cached_version = list_ver;
            self.cached_density = prefs.density;
            self.cached_scale = prefs.ui_scale;
        }
        let item_sizes = self.item_sizes.clone();
        let has_query = !store.search_query().trim().is_empty();
        let is_syncing = store.is_syncing();
        let status_line = store.status_line().to_owned();
        let _ = store;

        let store_handle = self.store.clone();
        let list_entity = cx.entity();

        // Top search bar + live sync refresh button
        let search_row = toolbar_bar(&tokens)
            .gap(px(tokens.gap_peer()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px((28.0 * tokens.scale()).round()))
                    .px(px(SP_8))
                    .rounded(px(RADIUS_PILL))
                    .border_1()
                    .border_color(tokens.border)
                    .bg(tokens.surface(SurfaceLayer::Layer1))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(SP_6))
                    .child(icons::icon(icons::search(), 13.0, tokens.text_muted))
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.search_input)
                                .appearance(false)
                                .bordered(false)
                                .cleanable(true),
                        ),
                    ),
            )
            .child({
                let le = list_entity.clone();
                kit_btn(
                    "list-sync-now",
                    ButtonTone::Quiet,
                    Some(icons::refresh()),
                    if is_syncing { Some("Syncing") } else { None },
                    Some("Refresh active folder & Inbox now (Ctrl+R)"),
                )
                .xsmall()
                .selected(is_syncing)
                .on_click(move |_, _, cx| {
                    le.update(cx, |_, cx| cx.emit(ThreadListEvent::RequestSync));
                })
            });

        // Organized filter / sort / layout dropdown toolbar (Gestalt-grouped)
        let controls_row = div()
            .w_full()
            .h(px((30.0 * tokens.scale()).round()))
            .px(px(tokens.pad_x()))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(tokens.gap_group()))
            .child(
                row_bond(&tokens)
                    // Filter dropdown
                    .child({
                        let sh = store_handle.clone();
                        kit_btn(
                            "list-filter",
                            ButtonTone::Quiet,
                            Some(icons::filter()),
                            Some(active_filter.label()),
                            Some("Filter messages"),
                        )
                        .xsmall()
                        .selected(active_filter != FilterMode::All)
                        .dropdown_caret(true)
                        .dropdown_menu(move |mut menu, _window, _cx| {
                            for mode in FilterMode::ALL {
                                let sh_m = sh.clone();
                                let label = match mode {
                                    FilterMode::All => "All",
                                    FilterMode::Unread => "Unread",
                                    FilterMode::Starred => "Starred",
                                    FilterMode::Attachments => "Has attachments",
                                };
                                menu = menu.item(
                                    PopupMenuItem::new(label)
                                        .checked(active_filter == mode)
                                        .on_click(move |_, _, cx| {
                                            sh_m.update(cx, |s, cx| {
                                                s.set_filter_mode(mode);
                                                cx.notify();
                                            });
                                        }),
                                );
                            }
                            menu
                        })
                    })
                    // Sort dropdown
                    .child({
                        let sh = store_handle.clone();
                        kit_btn(
                            "list-sort",
                            ButtonTone::Quiet,
                            Some(icons::sort()),
                            Some(active_sort.label()),
                            Some("Sort order"),
                        )
                        .xsmall()
                        .dropdown_caret(true)
                        .dropdown_menu(move |mut menu, _window, _cx| {
                            for mode in SortMode::ALL {
                                let sh_m = sh.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(mode.label())
                                        .checked(active_sort == mode)
                                        .on_click(move |_, _, cx| {
                                            sh_m.update(cx, |s, cx| {
                                                s.set_sort_mode(mode);
                                                cx.notify();
                                            });
                                        }),
                                );
                            }
                            menu
                        })
                    }),
            )
            // Layout dropdown
            .child({
                let sh = store_handle.clone();
                let active_layout = prefs.layout;
                kit_btn(
                    "list-layout",
                    ButtonTone::Quiet,
                    Some(icons::layout()),
                    Some(active_layout.label()),
                    Some("Reading pane layout (F8)"),
                )
                .xsmall()
                .dropdown_caret(true)
                .dropdown_menu(move |menu, _window, _cx| {
                    let sh_r = sh.clone();
                    let sh_b = sh.clone();
                    let sh_f = sh.clone();
                    menu.item(
                        PopupMenuItem::new("Side by side (Right)")
                            .checked(active_layout == LayoutMode::Right)
                            .on_click(move |_, _, cx| {
                                sh_r.update(cx, |s, cx| {
                                    s.set_layout(LayoutMode::Right);
                                    cx.notify();
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new("List on top (Below)")
                            .checked(active_layout == LayoutMode::Below)
                            .on_click(move |_, _, cx| {
                                sh_b.update(cx, |s, cx| {
                                    s.set_layout(LayoutMode::Below);
                                    cx.notify();
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new("Full window (Full)")
                            .checked(active_layout == LayoutMode::Full)
                            .on_click(move |_, _, cx| {
                                sh_f.update(cx, |s, cx| {
                                    s.set_layout(LayoutMode::Full);
                                    cx.notify();
                                });
                            }),
                    )
                })
            });

        // Idiomatic pill TabBar for Inbox Splits
        let split_bar = if show_splits {
            let sh = store_handle.clone();
            let tabs = TabBar::new("inbox-split-tabs")
                .pill()
                .xsmall()
                .selected_index(active_split as usize)
                .on_click(move |&idx, _, cx| {
                    if let Some(split) = SplitKind::ALL.get(idx).copied() {
                        sh.update(cx, |s, cx| {
                            s.set_split(split);
                            cx.notify();
                        });
                    }
                })
                .children(split_counts.into_iter().map(|(split, split_count)| {
                    let short = split.label();
                    let label = if split == SplitKind::Screener && split_count > 0 {
                        if split_count > 99 {
                            format!("{short} 99+")
                        } else {
                            format!("{short} {split_count}")
                        }
                    } else {
                        short.to_owned()
                    };
                    Tab::new().label(label)
                }));

            Some(
                div()
                    .id("inbox-split-bar-scroll")
                    .w_full()
                    .px(px(SP_8))
                    .py(px(SP_4))
                    .overflow_x_scroll()
                    .child(tabs),
            )
        } else {
            None
        };

        // Date-grouped variable-height virtualized thread list or empty state
        let body: AnyElement = if thread_count == 0 {
            let (title, subtitle) = if has_query || active_filter != FilterMode::All {
                (
                    "No matching conversations".to_owned(),
                    "Try a different search term or clear the active filter.".to_owned(),
                )
            } else {
                (
                    format!("{folder_label} is clear"),
                    "You're all caught up here.".to_owned(),
                )
            };
            empty_state(&tokens, icons::inbox(), &title, &subtitle).into_any_element()
        } else {
            v_virtual_list(
                cx.entity(),
                "thread-date-grouped-list",
                item_sizes,
                Self::render_entries,
            )
            .track_scroll(&self.scroll_handle)
            .size_full()
            .into_any_element()
        };

        // Mass Action / Bulk Relabel bar shown whenever >= 1 thread is checked
        let bulk_bar = if checked_count > 0 {
            let sh_all = store_handle.clone();
            let sh_move = store_handle.clone();
            let sh_arch = store_handle.clone();
            let sh_read = store_handle.clone();
            let sh_unread = store_handle.clone();
            let sh_star = store_handle.clone();
            let sh_trash = store_handle.clone();
            let sh_clear = store_handle.clone();
            let targets = move_targets.clone();
            let all_selected = thread_count > 0 && checked_count >= thread_count;

            Some(
                div()
                    .w_full()
                    .px(px(tokens.pad_x()))
                    .py(px(SP_4))
                    .bg(tokens.accent_soft)
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(tokens.gap_peer()))
                    .child(
                        row_peer(&tokens)
                            .child(
                                kit_btn(
                                    "bulk-select-all",
                                    ButtonTone::Secondary,
                                    Some(icons::check()),
                                    Some(if all_selected { "All" } else { "Select All" }),
                                    Some("Toggle select all visible (Ctrl+A)"),
                                )
                                .xsmall()
                                .selected(all_selected)
                                .on_click(move |_, _, cx| {
                                    sh_all.update(cx, |s, cx| {
                                        s.select_all_visible();
                                        cx.notify();
                                    });
                                }),
                            )
                            .child(
                                div()
                                    .text_size(px(tokens.text(TYPE_DETAIL)))
                                    .font_weight(WEIGHT_BOLD)
                                    .text_color(tokens.text_primary)
                                    .child(format!("{checked_count} selected")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap(px(SP_4))
                            // Move / Relabel dropdown
                            .child(
                                kit_btn(
                                    "bulk-relabel-menu",
                                    ButtonTone::Secondary,
                                    Some(icons::folder()),
                                    Some("Move / Relabel"),
                                    Some("Move or relabel all selected threads"),
                                )
                                .xsmall()
                                .dropdown_caret(true)
                                .dropdown_menu(move |mut menu, _window, _cx| {
                                    for dest in &targets {
                                        let sh_d = sh_move.clone();
                                        let dest_c = dest.clone();
                                        let ic = match dest {
                                            FolderKind::Inbox => icons::inbox(),
                                            FolderKind::Important => icons::sparkles(),
                                            FolderKind::Archive => icons::archive(),
                                            FolderKind::Spam => icons::shield_alert(),
                                            FolderKind::Trash => icons::trash(),
                                            _ => icons::folder(),
                                        };
                                        menu = menu.item(
                                            PopupMenuItem::new(format!("Move to {}", dest.label()))
                                                .icon(ic)
                                                .on_click(move |_, _, cx| {
                                                    sh_d.update(cx, |s, cx| {
                                                        s.bulk_move_checked(dest_c.clone());
                                                        cx.notify();
                                                    });
                                                }),
                                        );
                                    }
                                    menu
                                }),
                            )
                            .child(hairline_v(&tokens))
                            .child(
                                kit_btn(
                                    "bulk-archive",
                                    ButtonTone::Quiet,
                                    Some(icons::archive()),
                                    None,
                                    Some("Archive selected"),
                                )
                                .xsmall()
                                .on_click(move |_, _, cx| {
                                    sh_arch.update(cx, |s, cx| {
                                        s.bulk_archive_checked();
                                        cx.notify();
                                    });
                                }),
                            )
                            .child(
                                kit_btn(
                                    "bulk-mark-read",
                                    ButtonTone::Quiet,
                                    Some(icons::eye()),
                                    None,
                                    Some("Mark selected read"),
                                )
                                .xsmall()
                                .on_click(move |_, _, cx| {
                                    sh_read.update(cx, |s, cx| {
                                        s.bulk_mark_read_checked(true);
                                        cx.notify();
                                    });
                                }),
                            )
                            .child(
                                kit_btn(
                                    "bulk-mark-unread",
                                    ButtonTone::Quiet,
                                    Some(icons::eye_off()),
                                    None,
                                    Some("Mark selected unread"),
                                )
                                .xsmall()
                                .on_click(move |_, _, cx| {
                                    sh_unread.update(cx, |s, cx| {
                                        s.bulk_mark_read_checked(false);
                                        cx.notify();
                                    });
                                }),
                            )
                            .child(
                                kit_btn(
                                    "bulk-star",
                                    ButtonTone::Quiet,
                                    Some(icons::star()),
                                    None,
                                    Some("Star selected"),
                                )
                                .xsmall()
                                .on_click(move |_, _, cx| {
                                    sh_star.update(cx, |s, cx| {
                                        s.bulk_star_checked(true);
                                        cx.notify();
                                    });
                                }),
                            )
                            .child(
                                kit_btn(
                                    "bulk-trash",
                                    ButtonTone::Quiet,
                                    Some(icons::trash()),
                                    None,
                                    Some("Trash selected"),
                                )
                                .xsmall()
                                .on_click(move |_, _, cx| {
                                    sh_trash.update(cx, |s, cx| {
                                        s.bulk_trash_checked();
                                        cx.notify();
                                    });
                                }),
                            )
                            .child(
                                kit_btn(
                                    "bulk-clear",
                                    ButtonTone::Quiet,
                                    Some(icons::close()),
                                    None,
                                    Some("Clear selection (Esc)"),
                                )
                                .xsmall()
                                .on_click(move |_, _, cx| {
                                    sh_clear.update(cx, |s, cx| {
                                        s.clear_checked();
                                        cx.notify();
                                    });
                                }),
                            ),
                    ),
            )
        } else {
            None
        };

        surface(&tokens, SurfaceLayer::Layer2)
            .size_full()
            .flex()
            .flex_col()
            .child(search_row)
            .child(hairline_h(&tokens))
            .child(controls_row)
            .when_some(bulk_bar, |el, bar| {
                el.child(hairline_h(&tokens)).child(bar)
            })
            .when_some(split_bar, |el, bar| {
                el.child(hairline_h(&tokens)).child(bar)
            })
            .child(hairline_h(&tokens))
            .child(div().flex_1().min_h_0().w_full().child(body))
            .when(!status_line.is_empty(), |el| {
                el.child(hairline_h(&tokens)).child(
                    div()
                        .w_full()
                        .h(px(26.0))
                        .px(px(SP_12))
                        .flex()
                        .items_center()
                        .justify_between()
                        .rounded(px(RADIUS_MD))
                        .text_size(px(TYPE_DETAIL))
                        .text_color(tokens.text_muted)
                        .child(status_line)
                        .child(format!("{thread_count} threads")),
                )
            })
    }
}
