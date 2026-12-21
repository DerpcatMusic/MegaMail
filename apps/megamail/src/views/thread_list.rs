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
    ParentElement as _, Pixels, Render, ScrollStrategy, Size, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px, size,
};

use crate::store::{
    DmarcStatus, FilterMode, FolderKind, LayoutMode, MailStore, SnoozePreset, SortMode, SplitKind,
    ThreadRow,
};
use crate::ui::atoms::{
    date_group_header, empty_state, hairline_h, kit_btn, sender_avatar, status_dot, surface,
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
    DropdownOpenChanged(bool),
}

const DATE_HEADER_HEIGHT_PX: f32 = 28.0;
const THREAD_ROW_HEIGHT_PX: f32 = 74.0;

#[derive(Clone, Debug)]
enum ListEntry {
    Header { label: String, count: usize },
    Thread(usize),
}

fn build_list_entries(threads: &[ThreadRow]) -> (Vec<ListEntry>, Rc<Vec<Size<Pixels>>>) {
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
        sizes.push(size(px(1.0), px(DATE_HEADER_HEIGHT_PX)));
        for idx in i..end {
            entries.push(ListEntry::Thread(idx));
            sizes.push(size(px(1.0), px(THREAD_ROW_HEIGHT_PX)));
        }
        i = end;
    }

    (entries, Rc::new(sizes))
}

pub struct ThreadListView {
    store: Entity<MailStore>,
    search_input: Entity<InputState>,
    scroll_handle: VirtualListScrollHandle,
    entries: Vec<ListEntry>,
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
            entries: Vec::new(),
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
        let tokens = S2Tokens::from_window(window, store.prefs().dark_mode);
        let selected_id = store.selected_thread_id().map(str::to_owned);
        let is_screener = store.active_split() == SplitKind::Screener;
        let threads = store.visible_threads().to_vec();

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
                        let selected = selected_id.as_deref() == Some(row.id.as_str());
                        Some(
                            render_thread_row(
                                *thread_idx,
                                row,
                                selected,
                                is_screener,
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

fn render_thread_row(
    idx: usize,
    row: &ThreadRow,
    selected: bool,
    is_screener: bool,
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

    let row_bg = if selected {
        tokens.selected_bg
    } else {
        tokens.surface(SurfaceLayer::Layer2)
    };

    let store_click = store.clone();
    let list_click = list_entity.clone();
    let store_ctx = store;
    let list_ctx = list_entity;
    let tid_ctx = tid;
    let starred_ctx = row.starred;
    let unread_ctx = row.unread;

    let snippet_tail = if row.snippet.trim().is_empty() {
        String::new()
    } else {
        format!(" — {}", row.snippet.trim())
    };

    div()
        .id(("thread-row", idx))
        .group(group_name)
        .relative()
        .w_full()
        .h(px(THREAD_ROW_HEIGHT_PX))
        .px(px(SP_12))
        .py(px(SP_8))
        .bg(row_bg)
        .border_b_1()
        .border_color(tokens.border)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(SP_8))
        .cursor_pointer()
        .when(!selected, |el| el.hover(move |s| s.bg(hover_bg)))
        .on_click(move |_, _, cx| {
            store_click.update(cx, |s, cx| {
                s.select_thread(Some(tid_click.clone()));
                cx.notify();
            });
            list_click.update(cx, |_, cx| {
                cx.emit(ThreadListEvent::OpenThread(tid_click.clone()));
            });
        })
        // Unread dot + real cached PFP / brand logo avatar (32px)
        .child(status_dot(tokens, row.unread))
        .child(sender_avatar(
            tokens,
            &row.sender_name,
            &row.sender_email,
            row.avatar_path.as_deref(),
            32.0,
        ))
        // Crisp 2-line content column
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(SP_4))
                // Line 1: Sender + DMARC pill + attachments + thread count + timestamp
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
                                .items_center()
                                .gap(px(SP_4))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(TYPE_TITLE_S))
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
                                    el.child(
                                        div()
                                            .flex_shrink_0()
                                            .px(px(5.0))
                                            .rounded(px(RADIUS_PILL))
                                            .bg(bg)
                                            .text_size(px(TYPE_DETAIL))
                                            .font_weight(WEIGHT_MEDIUM)
                                            .text_color(fg)
                                            .child(lbl),
                                    )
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
                                    el.child(
                                        div()
                                            .flex_shrink_0()
                                            .px(px(5.0))
                                            .rounded(px(RADIUS_PILL))
                                            .bg(tokens.gray_100)
                                            .text_size(px(TYPE_DETAIL))
                                            .text_color(tokens.text_muted)
                                            .child(row.message_count.to_string()),
                                    )
                                })
                                .when(row.needs_reply, |el| {
                                    el.child(
                                        div()
                                            .flex_shrink_0()
                                            .px(px(5.0))
                                            .rounded(px(RADIUS_PILL))
                                            .bg(tokens.notice_soft)
                                            .text_size(px(TYPE_DETAIL))
                                            .text_color(tokens.notice)
                                            .child("Follow up"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(TYPE_DETAIL))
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
                                        .text_size(px(TYPE_BODY_S))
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
                                            .text_size(px(TYPE_DETAIL))
                                            .text_color(tokens.text_muted)
                                            .child(snippet_tail),
                                    )
                                }),
                        )
                        .when_some(screener_pills, |el, pills| el.child(pills)),
                ),
        )
        .when(!is_screener, |el| el.child(quick_actions))
        .context_menu(move |menu, _window, cx| {
            // Temporarily hide native X11 WebView while the context menu is open, and
            // guarantee restoration when the PopupMenu entity is released.
            let le_open = list_ctx.clone();
            le_open.update(cx, |_, cx| {
                cx.emit(ThreadListEvent::DropdownOpenChanged(true));
            });
            let le_close = list_ctx.clone();
            cx.on_release(move |_, cx| {
                le_close.update(cx, |_, cx| {
                    cx.emit(ThreadListEvent::DropdownOpenChanged(false));
                });
            })
            .detach();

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
            let sh_read = store_ctx.clone();
            let tid_read = tid_ctx.clone();
            let sh_snooze = store_ctx.clone();
            let tid_snooze = tid_ctx.clone();
            let sh_unsub = store_ctx.clone();
            let tid_unsub = tid_ctx.clone();
            let sh_trash = store_ctx.clone();
            let tid_trash = tid_ctx.clone();

            menu.item(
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
            .separator()
            .item(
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
        let tokens = S2Tokens::from_window(window, prefs.dark_mode);
        let folder_label = store.active_folder().label();
        let show_splits = *store.active_folder() == FolderKind::Inbox;
        let active_split = store.active_split();
        let active_filter = store.filter_mode();
        let active_sort = store.sort_mode();
        let split_counts: Vec<(SplitKind, usize)> = SplitKind::ALL
            .into_iter()
            .map(|s| (s, store.split_count(s)))
            .collect();
        let threads_snapshot = store.visible_threads();
        let thread_count = threads_snapshot.len();
        let (entries, item_sizes) = build_list_entries(threads_snapshot);
        let has_query = !store.search_query().trim().is_empty();
        let status_line = store.status_line().to_owned();
        let _ = store;

        self.entries = entries;

        let store_handle = self.store.clone();
        let list_entity = cx.entity();

        // Top search bar + sync button
        let search_row = div()
            .w_full()
            .h(px(44.0))
            .px(px(SP_12))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(SP_8))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(30.0))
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
                    None,
                    Some("Sync mail (Ctrl+R)"),
                )
                .on_click(move |_, _, cx| {
                    le.update(cx, |_, cx| cx.emit(ThreadListEvent::RequestSync));
                })
            });

        // Organized filter / sort / layout dropdown toolbar
        let controls_row = div()
            .w_full()
            .h(px(34.0))
            .px(px(SP_12))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(SP_6))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(SP_4))
                    // Filter dropdown
                    .child({
                        let sh = store_handle.clone();
                        let le_dd = list_entity.clone();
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
                        .on_open_change(move |open, _, cx| {
                            le_dd.update(cx, |_, cx| {
                                cx.emit(ThreadListEvent::DropdownOpenChanged(*open));
                            });
                        })
                    })
                    // Sort dropdown
                    .child({
                        let sh = store_handle.clone();
                        let le_dd = list_entity.clone();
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
                        .on_open_change(move |open, _, cx| {
                            le_dd.update(cx, |_, cx| {
                                cx.emit(ThreadListEvent::DropdownOpenChanged(*open));
                            });
                        })
                    }),
            )
            // Layout dropdown
            .child({
                let sh = store_handle.clone();
                let le_dd = list_entity.clone();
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
                .on_open_change(move |open, _, cx| {
                    le_dd.update(cx, |_, cx| {
                        cx.emit(ThreadListEvent::DropdownOpenChanged(*open));
                    });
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

        surface(&tokens, SurfaceLayer::Layer2)
            .size_full()
            .flex()
            .flex_col()
            .child(search_row)
            .child(hairline_h(&tokens))
            .child(controls_row)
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
