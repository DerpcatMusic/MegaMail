//! Virtualized Spectrum 2 thread list (`Layer2`) using `uniform_list` for 120 FPS scrolling.

use std::ops::Range;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription,
    UniformListScrollHandle, Window, div, px, uniform_list,
};

use crate::store::{FolderKind, MailStore, SplitKind, ThreadRow};
use crate::ui::atoms::{
    action_btn, empty_state, hairline_h, sender_avatar, split_tab, status_dot, surface,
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
}

const THREAD_ROW_HEIGHT_PX: f32 = 76.0;

pub struct ThreadListView {
    store: Entity<MailStore>,
    search_input: Entity<InputState>,
    scroll_handle: UniformListScrollHandle,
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
            scroll_handle: UniformListScrollHandle::new(),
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
        if let Some(idx) = store.visible_threads().iter().position(|t| t.id == sel_id) {
            self.scroll_handle
                .scroll_to_item(idx, gpui_kit::ScrollStrategy::Nearest);
        }
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui_kit::AnyElement> {
        let store = self.store.read(cx);
        let tokens = S2Tokens::from_window(window, store.prefs().dark_mode);
        let selected_id = store.selected_thread_id().map(str::to_owned);
        let is_screener = store.active_split() == SplitKind::Screener;
        let threads: Vec<ThreadRow> = store
            .visible_threads()
            .get(range.clone())
            .map(|slice| slice.to_vec())
            .unwrap_or_default();

        let store_handle = self.store.clone();
        let list_entity = cx.entity();

        threads
            .into_iter()
            .enumerate()
            .map(|(offset, row)| {
                let idx = range.start + offset;
                let selected = selected_id.as_deref() == Some(row.id.as_str());
                render_thread_row(
                    idx,
                    &row,
                    selected,
                    is_screener,
                    &tokens,
                    store_handle.clone(),
                    list_entity.clone(),
                )
                .into_any_element()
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
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let tid = row.id.clone();
    let tid_click = tid.clone();
    let hover_bg = tokens.hover_bg;
    let group_name: gpui_kit::SharedString = format!("thread-row-{idx}").into();

    let sender_display = if row.sender_name.is_empty() {
        row.sender_email.clone()
    } else {
        row.sender_name.clone()
    };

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
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .when(!selected, |el| {
                el.opacity(0.0)
                    .group_hover(group_name.clone(), |s| s.opacity(1.0))
            })
            .child(action_btn(
                ("row-archive", idx),
                tokens,
                ButtonTone::Quiet,
                Some(icons::archive()),
                None,
                None,
                false,
                move |_, cx| {
                    s_arch.update(cx, |s, cx| {
                        s.select_thread(Some(tid_arch.clone()));
                        s.archive_selected();
                        cx.notify();
                    });
                },
            ))
            .child(action_btn(
                ("row-star", idx),
                tokens,
                ButtonTone::Quiet,
                Some(if starred {
                    icons::star_filled()
                } else {
                    icons::star()
                }),
                None,
                None,
                starred,
                move |_, cx| {
                    s_star.update(cx, |s, cx| {
                        s.select_thread(Some(tid_star.clone()));
                        s.toggle_star_selected();
                        cx.notify();
                    });
                },
            ))
            .child(action_btn(
                ("row-read", idx),
                tokens,
                ButtonTone::Quiet,
                Some(if unread {
                    icons::eye()
                } else {
                    icons::eye_off()
                }),
                None,
                None,
                false,
                move |_, cx| {
                    s_read.update(cx, |s, cx| {
                        s.select_thread(Some(tid_read.clone()));
                        s.toggle_read_selected();
                        cx.notify();
                    });
                },
            ))
            .child(action_btn(
                ("row-trash", idx),
                tokens,
                ButtonTone::Quiet,
                Some(icons::trash()),
                None,
                None,
                false,
                move |_, cx| {
                    s_trash.update(cx, |s, cx| {
                        s.select_thread(Some(tid_trash.clone()));
                        s.trash_selected();
                        cx.notify();
                    });
                },
            ))
    };

    let screener_pills = if is_screener {
        let s_allow = store.clone();
        let tid_allow = tid.clone();
        let s_block = store.clone();
        let tid_block = tid.clone();
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(SP_4))
                .child(
                    action_btn(
                        ("screener-allow", idx),
                        tokens,
                        ButtonTone::Secondary,
                        Some(icons::check()),
                        Some("Allow"),
                        None,
                        false,
                        move |_, cx| {
                            s_allow.update(cx, |s, cx| {
                                s.select_thread(Some(tid_allow.clone()));
                                s.screener_decision(true);
                                cx.notify();
                            });
                        },
                    )
                    .h(px(24.0)),
                )
                .child(
                    action_btn(
                        ("screener-block", idx),
                        tokens,
                        ButtonTone::Negative,
                        Some(icons::close()),
                        Some("Block"),
                        None,
                        false,
                        move |_, cx| {
                            s_block.update(cx, |s, cx| {
                                s.select_thread(Some(tid_block.clone()));
                                s.screener_decision(false);
                                cx.notify();
                            });
                        },
                    )
                    .h(px(24.0)),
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

    div()
        .id(("thread-row", idx))
        .group(group_name)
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
            store.update(cx, |s, cx| {
                s.select_thread(Some(tid_click.clone()));
                cx.notify();
            });
            list_entity.update(cx, |_, cx| {
                cx.emit(ThreadListEvent::OpenThread(tid_click.clone()));
            });
        })
        // Unread status dot + avatar
        .child(status_dot(tokens, row.unread))
        .child(sender_avatar(
            tokens,
            &row.sender_name,
            &row.sender_email,
            32.0,
        ))
        // Text column
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                // Top line: Sender + count + timestamp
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
                                .when(row.message_count > 1, |el| {
                                    el.child(
                                        div()
                                            .px(px(5.0))
                                            .rounded(px(RADIUS_PILL))
                                            .bg(tokens.gray_100)
                                            .text_size(px(TYPE_DETAIL))
                                            .text_color(tokens.text_muted)
                                            .child(row.message_count.to_string()),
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
                                .when(row.needs_reply, |el| {
                                    el.child(
                                        div()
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
                // Second line: Subject
                .child(
                    div()
                        .w_full()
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
                // Third line: Snippet
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .text_size(px(TYPE_DETAIL))
                        .text_color(tokens.text_muted)
                        .child(row.snippet.clone()),
                ),
        )
        // Screener inline Allow/Block or hover quick actions
        .when_some(screener_pills, |el, pills| el.child(pills))
        .when(!is_screener, |el| el.child(quick_actions))
}

impl Render for ThreadListView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let prefs = store.prefs().clone();
        let tokens = S2Tokens::from_window(window, prefs.dark_mode);
        let folder_label = store.active_folder().label();
        let show_splits = *store.active_folder() == FolderKind::Inbox;
        let active_split = store.active_split();
        let split_counts: Vec<(SplitKind, usize)> = SplitKind::ALL
            .into_iter()
            .map(|s| (s, store.split_count(s)))
            .collect();
        let count = store.visible_threads().len();
        let has_query = !store.search_query().trim().is_empty();
        let status_line = store.status_line().to_owned();

        let store_handle = self.store.clone();
        let list_entity = cx.entity();

        // Compact top bar: S2 pill search + layout cycle (F8) + sync trigger
        let toolbar = div()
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
                        div().flex_1().child(
                            Input::new(&self.search_input)
                                .appearance(false)
                                .bordered(false)
                                .cleanable(true),
                        ),
                    ),
            )
            .child({
                let sh = store_handle.clone();
                action_btn(
                    "list-layout-cycle",
                    &tokens,
                    ButtonTone::Quiet,
                    Some(icons::command()),
                    Some(prefs.layout.label()),
                    Some("F8"),
                    false,
                    move |_, cx| {
                        sh.update(cx, |s, cx| {
                            s.cycle_layout();
                            cx.notify();
                        });
                    },
                )
            })
            .child({
                let le = list_entity.clone();
                action_btn(
                    "list-sync-now",
                    &tokens,
                    ButtonTone::Quiet,
                    Some(icons::refresh()),
                    None,
                    None,
                    false,
                    move |_, cx| {
                        le.update(cx, |_, cx| cx.emit(ThreadListEvent::RequestSync));
                    },
                )
            });

        // Split inbox bar (Inbox only)
        let split_bar = if show_splits {
            let mut row = div()
                .w_full()
                .h(px(34.0))
                .px(px(SP_8))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(SP_4));

            for (split, split_count) in split_counts {
                let sh = store_handle.clone();
                row = row.child(split_tab(
                    ("split-tab", split as usize),
                    &tokens,
                    split.label(),
                    split_count,
                    active_split == split,
                    move |_, cx| {
                        sh.update(cx, |s, cx| {
                            s.set_split(split);
                            cx.notify();
                        });
                    },
                ));
            }
            Some(row)
        } else {
            None
        };

        // Virtualized thread list or empty state
        let body: gpui_kit::AnyElement = if count == 0 {
            let (title, subtitle) = if has_query {
                (
                    "No matching conversations".to_owned(),
                    "Try a different search term or clear the filter.".to_owned(),
                )
            } else {
                (
                    format!("{folder_label} is clear"),
                    "You're all caught up here.".to_owned(),
                )
            };
            empty_state(&tokens, icons::inbox(), &title, &subtitle).into_any_element()
        } else {
            uniform_list(
                "thread-uniform-list",
                count,
                cx.processor(Self::render_rows),
            )
            .track_scroll(&self.scroll_handle)
            .size_full()
            .into_any_element()
        };

        surface(&tokens, SurfaceLayer::Layer2)
            .size_full()
            .flex()
            .flex_col()
            .child(toolbar)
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
                        .child(format!("{count} threads")),
                )
            })
    }
}
