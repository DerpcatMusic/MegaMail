//! Organized, date-grouped Spectrum 2 thread list (`Layer2`) backed by `v_virtual_list`
//! with Filter/Sort/Layout dropdowns, pill `TabBar` splits, real avatars, and row context menus.

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    IconName, Selectable as _, Sizable as _, VirtualListScrollHandle, v_virtual_list,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, ScrollStrategy,
    SharedString, Size, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    px, size,
};

use crate::store::{
    ActionTarget, DmarcStatus, FilterMode, FolderKind, LayoutMode, MailAction, MailStore,
    SnoozePreset, SortMode, SplitKind, ThreadRow,
};
use crate::ui::atoms::{
    date_group_header, empty_state, hairline_h, hairline_v, kit_btn, pill_tag, row_bond, row_peer,
    sender_avatar, status_dot, surface, toolbar_bar,
};
use crate::ui::icons;
use crate::ui::tokens::{
    ButtonTone, RADIUS_MD, RADIUS_PILL, S2Tokens, SurfaceLayer, TYPE_BODY_S, TYPE_DETAIL,
    TYPE_TITLE_S, WEIGHT_BOLD, WEIGHT_MEDIUM, WEIGHT_REGULAR,
};

const LAYOUT_MODES: [LayoutMode; 3] = [LayoutMode::Right, LayoutMode::Below, LayoutMode::Full];

fn filter_menu_label(mode: &FilterMode) -> &'static str {
    match mode {
        FilterMode::Attachments => "Has attachments",
        other => other.label(),
    }
}

fn layout_menu_label(mode: &LayoutMode) -> &'static str {
    match mode {
        LayoutMode::Right => "Side by side (Right)",
        LayoutMode::Below => "List on top (Below)",
        LayoutMode::Full => "Full window (Full)",
    }
}

fn dispatch_action(
    store: &Entity<MailStore>,
    action: MailAction,
    target: ActionTarget,
    cx: &mut App,
) {
    store.update(cx, |s, cx| {
        s.execute_action(action, target);
        cx.notify();
    });
}

#[allow(clippy::too_many_arguments)]
fn action_btn(
    id: impl Into<ElementId>,
    tone: ButtonTone,
    icon: IconName,
    label: Option<&str>,
    tooltip: &str,
    selected: bool,
    store: &Entity<MailStore>,
    target: ActionTarget,
    action: MailAction,
) -> Button {
    let store = store.clone();
    kit_btn(id, tone, Some(icon), label, Some(tooltip))
        .xsmall()
        .selected(selected)
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            dispatch_action(&store, action.clone(), target.clone(), cx);
        })
}

fn action_menu_item(
    label: impl Into<SharedString>,
    icon: IconName,
    store: &Entity<MailStore>,
    target: ActionTarget,
    action: MailAction,
) -> PopupMenuItem {
    let store = store.clone();
    PopupMenuItem::new(label)
        .icon(icon)
        .on_click(move |_, _, cx| {
            dispatch_action(&store, action.clone(), target.clone(), cx);
        })
}

#[allow(clippy::too_many_arguments)]
fn store_dropdown_btn<T: Copy + PartialEq + 'static>(
    id: impl Into<ElementId>,
    icon: IconName,
    active_label: &str,
    tooltip: &str,
    selected: bool,
    active: T,
    items: &'static [T],
    label_of: fn(&T) -> &'static str,
    store: Entity<MailStore>,
    apply: fn(&mut MailStore, T),
) -> impl IntoElement {
    kit_btn(
        id,
        ButtonTone::Quiet,
        Some(icon),
        Some(active_label),
        Some(tooltip),
    )
    .xsmall()
    .selected(selected)
    .dropdown_caret(true)
    .dropdown_menu(move |mut menu, _window, _cx| {
        for &value in items {
            let sh = store.clone();
            menu = menu.item(
                PopupMenuItem::new(label_of(&value))
                    .checked(active == value)
                    .on_click(move |_, _, cx| {
                        sh.update(cx, |s, cx| {
                            apply(s, value);
                            cx.notify();
                        });
                    }),
            );
        }
        menu
    })
}

fn folder_menu_icon(kind: &FolderKind) -> IconName {
    match kind {
        FolderKind::Inbox => icons::inbox(),
        FolderKind::Important => icons::sparkles(),
        FolderKind::Archive => icons::archive(),
        FolderKind::Spam => icons::shield_alert(),
        FolderKind::Trash => icons::trash(),
        _ => icons::folder(),
    }
}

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
    threads: &[Arc<ThreadRow>],
    header_h: f32,
    row_h: f32,
) -> (Vec<ListEntry>, Rc<Vec<Size<Pixels>>>, Vec<usize>) {
    let mut entries = Vec::with_capacity(threads.len() + 4);
    let mut sizes = Vec::with_capacity(threads.len() + 4);
    let mut thread_to_entry = vec![0usize; threads.len()];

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
            thread_to_entry[idx] = entries.len();
            entries.push(ListEntry::Thread(idx));
            sizes.push(size(px(1.0), px(row_h)));
        }
        i = end;
    }

    (entries, Rc::new(sizes), thread_to_entry)
}

pub struct ThreadListView {
    store: Entity<MailStore>,
    search_input: Entity<InputState>,
    scroll_handle: VirtualListScrollHandle,
    cached_version: u64,
    cached_row_height_bits: u32,
    cached_header_height_bits: u32,
    entries: Vec<ListEntry>,
    item_sizes: Rc<Vec<Size<Pixels>>>,
    thread_to_entry: Vec<usize>,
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
            cached_row_height_bits: 0,
            cached_header_height_bits: 0,
            entries: Vec::new(),
            item_sizes: Rc::new(Vec::new()),
            thread_to_entry: Vec::new(),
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
        if let Some(&entry_idx) = self.thread_to_entry.get(thread_idx) {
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
        let move_targets: Rc<[FolderKind]> = Rc::from(store.available_move_targets());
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
                                row.as_ref(),
                                selected,
                                checked,
                                pinned,
                                is_vip,
                                any_checked,
                                is_screener,
                                Rc::clone(&move_targets),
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
    move_targets: Rc<[FolderKind]>,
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

    // Compact hover quick-actions routed through MailAction without changing active selection
    let quick_actions = {
        let specs: [(&str, IconName, &str, bool, MailAction); 5] = [
            (
                "row-done",
                icons::check(),
                "Done — mark read & archive (E)",
                false,
                MailAction::Archive,
            ),
            (
                "row-snooze",
                icons::clock(),
                "Snooze until tomorrow",
                false,
                MailAction::Snooze(SnoozePreset::TomorrowMorning),
            ),
            (
                "row-star",
                if row.starred {
                    icons::star_filled()
                } else {
                    icons::star()
                },
                if row.starred {
                    "Unstar (S)"
                } else {
                    "Star (S)"
                },
                row.starred,
                MailAction::ToggleStar,
            ),
            (
                "row-read",
                if row.unread {
                    icons::eye()
                } else {
                    icons::eye_off()
                },
                if row.unread {
                    "Mark as read (U)"
                } else {
                    "Mark as unread (U)"
                },
                false,
                MailAction::ToggleRead,
            ),
            (
                "row-trash",
                icons::trash(),
                "Move to Trash (#)",
                false,
                MailAction::Trash,
            ),
        ];

        div()
            .absolute()
            .right(px(tokens.pad_x()))
            .bottom(px(tokens.pad_y()))
            .px(px(tokens.gap_bond()))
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
            .children(specs.into_iter().map(|(id, icon, tip, selected, action)| {
                action_btn(
                    (id, idx),
                    ButtonTone::Quiet,
                    icon,
                    None,
                    tip,
                    selected,
                    &store,
                    ActionTarget::Thread(tid.clone()),
                    action,
                )
            }))
    };

    let screener_pills = is_screener.then(|| {
        row_bond(tokens)
            .flex_shrink_0()
            .child(action_btn(
                ("screener-allow", idx),
                ButtonTone::Secondary,
                icons::check(),
                Some("Allow"),
                "Allow sender into Inbox (Y)",
                false,
                &store,
                ActionTarget::Thread(tid.clone()),
                MailAction::ApproveSender,
            ))
            .child(action_btn(
                ("screener-block", idx),
                ButtonTone::Negative,
                icons::close(),
                Some("Block"),
                "Block sender (N)",
                false,
                &store,
                ActionTarget::Thread(tid.clone()),
                MailAction::BlockSender,
            ))
    });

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
    let move_targets_ctx = move_targets;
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
        .pl(px(tokens.gap_bond()))
        .pr(px(tokens.pad_x()))
        .py(px(tokens.pad_y()))
        .bg(row_bg)
        .border_b_1()
        .border_color(tokens.border)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(tokens.gap_peer()))
        .cursor_pointer()
        .when(!selected && !checked, |el| {
            el.hover(move |s| s.bg(hover_bg))
        })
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
        // Fixed outer unread indicator gutter + avatar/checkbox morph keeps
        // avatar, sender, subject, and timestamp X-coordinates 100% invariant.
        .child(
            row_bond(tokens)
                .flex_shrink_0()
                .child(
                    div()
                        .w(px(6.0))
                        .h(px(6.0))
                        .flex_shrink_0()
                        .when(row.unread, |el| el.child(status_dot(tokens))),
                )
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
                                .overflow_hidden()
                                .child(
                                    div()
                                        .min_w_0()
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
                // Line 2: Intrinsic subject + snippet budget (snippet drops before squeezing subjects)
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(tokens.gap_peer()))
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
                                        .min_w_0()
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
            let target = ActionTarget::Thread(tid_ctx.clone());

            let sender_ops: [(&str, IconName, fn(&mut MailStore, &str)); 4] = [
                ("Select all from this sender", icons::check(), |s, e| {
                    s.select_by_sender(e);
                }),
                (
                    "Sweep: Archive all from sender",
                    icons::archive(),
                    |s, e| {
                        s.sweep_sender(e, false, false);
                    },
                ),
                (
                    "Sweep: Keep latest & archive older",
                    icons::archive(),
                    |s, e| {
                        s.sweep_sender(e, true, false);
                    },
                ),
                ("Sweep: Trash all from sender", icons::trash(), |s, e| {
                    s.sweep_sender(e, false, true);
                }),
            ];
            for (label, icon, apply) in sender_ops {
                let sh = store_ctx.clone();
                let email = sender_email_ctx.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .icon(icon)
                        .on_click(move |_, _, cx| {
                            sh.update(cx, |s, cx| {
                                apply(s, &email);
                                cx.notify();
                            });
                        }),
                );
            }
            menu = menu.separator();

            for (label, icon, reply_all, forward) in [
                ("Reply", icons::reply(), false, false),
                ("Reply All", icons::reply(), true, false),
                ("Forward", icons::forward(), false, true),
            ] {
                let le = list_ctx.clone();
                let tid = tid_ctx.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .icon(icon)
                        .on_click(move |_, _, cx| {
                            le.update(cx, |_, cx| {
                                cx.emit(ThreadListEvent::ReplyThread {
                                    thread_id: tid.clone(),
                                    reply_all,
                                    forward,
                                });
                            });
                        }),
                );
            }
            menu = menu.separator();

            let thread_actions: [(&str, IconName, MailAction); 7] = [
                (
                    "Done — mark read & archive (E)",
                    icons::check(),
                    MailAction::Archive,
                ),
                (
                    if starred_ctx {
                        "Unstar (S)"
                    } else {
                        "Star (S)"
                    },
                    if starred_ctx {
                        icons::star_off()
                    } else {
                        icons::star()
                    },
                    MailAction::ToggleStar,
                ),
                (
                    if pinned_ctx {
                        "Unpin Thread (P)"
                    } else {
                        "Pin to Top (P)"
                    },
                    icons::sparkles(),
                    MailAction::TogglePin,
                ),
                (
                    if vip_ctx {
                        "Remove VIP Sender"
                    } else {
                        "Mark Sender as VIP"
                    },
                    icons::star(),
                    MailAction::ToggleVip,
                ),
                (
                    if unread_ctx {
                        "Mark as Read (U)"
                    } else {
                        "Mark as Unread (U)"
                    },
                    if unread_ctx {
                        icons::eye()
                    } else {
                        icons::eye_off()
                    },
                    MailAction::ToggleRead,
                ),
                (
                    "Snooze Tomorrow",
                    icons::clock(),
                    MailAction::Snooze(SnoozePreset::TomorrowMorning),
                ),
                ("Unsubscribe", icons::bell(), MailAction::Unsubscribe),
            ];
            for (label, icon, action) in thread_actions {
                menu = menu.item(action_menu_item(
                    label,
                    icon,
                    &store_ctx,
                    target.clone(),
                    action,
                ));
            }
            menu = menu.separator();

            for dest in move_targets_ctx.iter() {
                if matches!(dest, FolderKind::Archive | FolderKind::Trash) {
                    continue;
                }
                let dest_label = dest.label();
                menu = menu.item(action_menu_item(
                    format!("Move to {dest_label}"),
                    icons::folder(),
                    &store_ctx,
                    target.clone(),
                    MailAction::MoveTo(dest_label),
                ));
            }

            menu.separator().item(action_menu_item(
                "Move to Trash (#)",
                icons::trash(),
                &store_ctx,
                target,
                MailAction::Trash,
            ))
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
        let move_targets = (checked_count > 0).then(|| store.available_move_targets());
        let split_counts = show_splits.then(|| SplitKind::ALL.map(|s| (s, store.split_count(s))));
        let list_ver = store.list_version();
        let threads_snapshot = store.visible_threads();
        let thread_count = threads_snapshot.len();
        let header_h = tokens.date_header_height();
        let row_h = tokens.row_height();
        let row_h_bits = row_h.to_bits();
        let header_h_bits = header_h.to_bits();
        if self.cached_version != list_ver
            || self.cached_row_height_bits != row_h_bits
            || self.cached_header_height_bits != header_h_bits
        {
            let (entries, item_sizes, thread_to_entry) =
                build_list_entries(threads_snapshot, header_h, row_h);
            self.entries = entries;
            self.item_sizes = item_sizes;
            self.thread_to_entry = thread_to_entry;
            self.cached_version = list_ver;
            self.cached_row_height_bits = row_h_bits;
            self.cached_header_height_bits = header_h_bits;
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
                    .px(px(tokens.pad_x()))
                    .rounded(px(RADIUS_PILL))
                    .border_1()
                    .border_color(tokens.border)
                    .bg(tokens.surface(SurfaceLayer::Layer1))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(tokens.gap_peer()))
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

        // Data-driven filter / sort / layout dropdown toolbar (Gestalt-grouped)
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
                    .child(store_dropdown_btn(
                        "list-filter",
                        icons::filter(),
                        active_filter.label(),
                        "Filter messages",
                        active_filter != FilterMode::All,
                        active_filter,
                        &FilterMode::ALL,
                        filter_menu_label,
                        store_handle.clone(),
                        MailStore::set_filter_mode,
                    ))
                    .child(store_dropdown_btn(
                        "list-sort",
                        icons::sort(),
                        active_sort.label(),
                        "Sort order",
                        false,
                        active_sort,
                        &SortMode::ALL,
                        SortMode::label,
                        store_handle.clone(),
                        MailStore::set_sort_mode,
                    )),
            )
            .child(store_dropdown_btn(
                "list-layout",
                icons::layout(),
                prefs.layout.label(),
                "Reading pane layout (F8)",
                false,
                prefs.layout,
                &LAYOUT_MODES,
                layout_menu_label,
                store_handle.clone(),
                MailStore::set_layout,
            ));

        // Idiomatic pill TabBar for Inbox Splits
        let split_bar = split_counts.map(|split_counts| {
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

            div()
                .id("inbox-split-bar-scroll")
                .w_full()
                .px(px(tokens.pad_x()))
                .py(px(tokens.gap_bond()))
                .overflow_x_scroll()
                .child(tabs)
        });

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

        // Mass Action / Bulk Relabel bar routed through MailAction + ActionTarget::Selection
        let bulk_bar = move_targets.map(|targets| {
            let sh_all = store_handle.clone();
            let sh_move = store_handle.clone();
            let sh_clear = store_handle.clone();
            let all_selected = thread_count > 0 && checked_count >= thread_count;

            let bulk_actions: [(&str, IconName, &str, MailAction); 5] = [
                (
                    "bulk-done",
                    icons::check(),
                    "Done — mark read & archive selected (E)",
                    MailAction::Archive,
                ),
                (
                    "bulk-mark-read",
                    icons::eye(),
                    "Mark selected read",
                    MailAction::SetRead(true),
                ),
                (
                    "bulk-mark-unread",
                    icons::eye_off(),
                    "Mark selected unread",
                    MailAction::SetRead(false),
                ),
                (
                    "bulk-star",
                    icons::star(),
                    "Star selected",
                    MailAction::SetStar(true),
                ),
                (
                    "bulk-trash",
                    icons::trash(),
                    "Trash selected",
                    MailAction::Trash,
                ),
            ];

            div()
                .w_full()
                .px(px(tokens.pad_x()))
                .py(px(tokens.gap_bond()))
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
                        .gap(px(tokens.gap_bond()))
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
                            .dropdown_menu(
                                move |mut menu, _window, _cx| {
                                    for dest in &targets {
                                        let dest_label = dest.label();
                                        menu = menu.item(action_menu_item(
                                            format!("Move to {dest_label}"),
                                            folder_menu_icon(dest),
                                            &sh_move,
                                            ActionTarget::Selection,
                                            MailAction::MoveTo(dest_label),
                                        ));
                                    }
                                    menu
                                },
                            ),
                        )
                        .child(hairline_v(&tokens))
                        .children(bulk_actions.into_iter().map(|(id, icon, tip, action)| {
                            action_btn(
                                id,
                                ButtonTone::Quiet,
                                icon,
                                None,
                                tip,
                                false,
                                &store_handle,
                                ActionTarget::Selection,
                                action,
                            )
                        }))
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
                )
        });

        surface(&tokens, SurfaceLayer::Layer2)
            .size_full()
            .flex()
            .flex_col()
            .child(search_row)
            .child(hairline_h(&tokens))
            .child(controls_row)
            .when_some(bulk_bar, |el, bar| el.child(hairline_h(&tokens)).child(bar))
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
                        .px(px(tokens.pad_x()))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(tokens.gap_group()))
                        .rounded(px(RADIUS_MD))
                        .text_size(px(TYPE_DETAIL))
                        .text_color(tokens.text_muted)
                        .child(div().min_w_0().truncate().child(status_line))
                        .child(
                            div()
                                .flex_shrink_0()
                                .child(format!("{thread_count} threads")),
                        ),
                )
            })
    }
}
