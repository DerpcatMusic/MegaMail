//! Mass Unsubscriber screen (`Layer2`) for bulk and single-sender newsletter cleanup.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};

use crate::store::{MailStore, SubscriptionItem};
use crate::ui::atoms::{action_btn, empty_state, hairline_h, sender_avatar, surface};
use crate::ui::icons;
use crate::ui::tokens::{
    ButtonTone, RADIUS_MD, RADIUS_PILL, RADIUS_SM, S2Tokens, SP_4, SP_6, SP_8, SP_12, SP_16,
    SurfaceLayer, TYPE_BODY_S, TYPE_DETAIL, TYPE_TITLE_M, TYPE_TITLE_S, WEIGHT_BOLD, WEIGHT_MEDIUM,
};

/// Events emitted by [`SubscriptionsView`].
#[derive(Clone, Debug)]
pub enum SubscriptionsEvent {
    Close,
}

pub struct SubscriptionsView {
    store: Entity<MailStore>,
    feedback: Option<String>,
    _obs: Subscription,
}

impl EventEmitter<SubscriptionsEvent> for SubscriptionsView {}

impl SubscriptionsView {
    pub fn new(store: Entity<MailStore>, cx: &mut Context<Self>) -> Self {
        let obs = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            feedback: None,
            _obs: obs,
        }
    }
}

fn method_badge(tokens: &S2Tokens, item: &SubscriptionItem) -> gpui_kit::Div {
    let (label, bg, fg) = if item.one_click_url.is_some() {
        ("One-click", tokens.positive_soft, tokens.positive)
    } else if item.mailto.is_some() {
        ("Email", tokens.accent_soft, tokens.informative)
    } else {
        ("Web", tokens.gray_100, tokens.text_secondary)
    };
    div()
        .px(px(SP_8))
        .py(px(2.0))
        .rounded(px(RADIUS_PILL))
        .bg(bg)
        .text_color(fg)
        .text_size(px(TYPE_DETAIL))
        .font_weight(WEIGHT_MEDIUM)
        .child(label)
}

impl Render for SubscriptionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let tokens = S2Tokens::from_prefs(window, store.prefs());
        let items: Vec<SubscriptionItem> = store.subscriptions().to_vec();
        let selected_count = items
            .iter()
            .filter(|i| i.selected && !i.unsubscribed)
            .count();
        let active_count = items.iter().filter(|i| !i.unsubscribed).count();

        let store_handle = self.store.clone();
        let view = cx.entity();

        let all_selected = active_count > 0 && selected_count == active_count;
        let bulk_label = format!("Unsubscribe ({selected_count})");

        let header = div()
            .w_full()
            .h(px(52.0))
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
                    .child({
                        let v = view.clone();
                        action_btn(
                            "subs-back",
                            &tokens,
                            ButtonTone::Quiet,
                            Some(icons::back()),
                            Some("Inbox"),
                            None,
                            false,
                            move |_, cx| {
                                v.update(cx, |_, cx| cx.emit(SubscriptionsEvent::Close));
                            },
                        )
                    })
                    .child(
                        div()
                            .text_size(px(TYPE_TITLE_M))
                            .font_weight(WEIGHT_BOLD)
                            .text_color(tokens.text_primary)
                            .child("Subscriptions"),
                    )
                    .child(
                        div()
                            .px(px(SP_8))
                            .py(px(2.0))
                            .rounded(px(RADIUS_PILL))
                            .bg(tokens.gray_100)
                            .text_size(px(TYPE_DETAIL))
                            .text_color(tokens.text_muted)
                            .child(format!("{active_count} active")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(SP_6))
                    .when(active_count > 0, |el| {
                        let sh = store_handle.clone();
                        let next_sel = !all_selected;
                        el.child(action_btn(
                            "subs-select-all",
                            &tokens,
                            ButtonTone::Quiet,
                            Some(icons::check()),
                            Some(if all_selected { "Clear" } else { "Select All" }),
                            None,
                            false,
                            move |_, cx| {
                                sh.update(cx, |s, cx| {
                                    s.select_all_subscriptions(next_sel);
                                    cx.notify();
                                });
                            },
                        ))
                    })
                    .when(selected_count > 0, |el| {
                        let sh_u = store_handle.clone();
                        let v_u = view.clone();
                        let sh_a = store_handle.clone();
                        let v_a = view.clone();
                        let sh_t = store_handle.clone();
                        let v_t = view.clone();
                        el.child(action_btn(
                            "subs-bulk-unsub",
                            &tokens,
                            ButtonTone::Secondary,
                            Some(icons::bell()),
                            Some(&bulk_label),
                            None,
                            false,
                            move |_, cx| {
                                let msg = sh_u.update(cx, |s, cx| {
                                    let out = s.unsubscribe_selected_subscriptions();
                                    cx.notify();
                                    out
                                });
                                v_u.update(cx, |this, cx| {
                                    this.feedback = Some(msg);
                                    cx.notify();
                                });
                            },
                        ))
                        .child(action_btn(
                            "subs-bulk-archive",
                            &tokens,
                            ButtonTone::Primary,
                            Some(icons::archive()),
                            Some("Unsub & Archive"),
                            None,
                            false,
                            move |_, cx| {
                                let msg = sh_a.update(cx, |s, cx| {
                                    let out = s.unsubscribe_and_cleanup_selected(false);
                                    cx.notify();
                                    out
                                });
                                v_a.update(cx, |this, cx| {
                                    this.feedback = Some(msg);
                                    cx.notify();
                                });
                            },
                        ))
                        .child(action_btn(
                            "subs-bulk-trash",
                            &tokens,
                            ButtonTone::Negative,
                            Some(icons::trash()),
                            Some("Unsub & Trash"),
                            None,
                            false,
                            move |_, cx| {
                                let msg = sh_t.update(cx, |s, cx| {
                                    let out = s.unsubscribe_and_cleanup_selected(true);
                                    cx.notify();
                                    out
                                });
                                v_t.update(cx, |this, cx| {
                                    this.feedback = Some(msg);
                                    cx.notify();
                                });
                            },
                        ))
                    }),
            );

        let body: gpui_kit::AnyElement = if items.is_empty() {
            empty_state(
                &tokens,
                icons::bell(),
                "No newsletter subscriptions found",
                "Mailing lists with List-Unsubscribe headers will appear here automatically.",
            )
            .into_any_element()
        } else {
            let mut list = div()
                .id("subscriptions-scroll")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .px(px(SP_16))
                .py(px(SP_12))
                .flex()
                .flex_col()
                .gap(px(SP_6));

            for (idx, item) in items.iter().enumerate() {
                let sh_sel = store_handle.clone();
                let sh_row = store_handle.clone();
                let v_row = view.clone();
                let can_direct = item.one_click_url.is_some() || item.mailto.is_some();
                let hover_bg = tokens.hover_bg;

                list = list.child(
                    div()
                        .id(("sub-row", idx))
                        .w_full()
                        .px(px(SP_12))
                        .py(px(SP_8))
                        .rounded(px(RADIUS_MD))
                        .border_1()
                        .border_color(tokens.border)
                        .bg(if item.selected {
                            tokens.selected_bg
                        } else {
                            tokens.surface(SurfaceLayer::Layer2)
                        })
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(SP_12))
                        // Checkbox
                        .child(
                            div()
                                .id(("sub-check", idx))
                                .size(px(18.0))
                                .rounded(px(RADIUS_SM))
                                .border_1()
                                .border_color(if item.selected {
                                    tokens.gray_800
                                } else {
                                    tokens.border_strong
                                })
                                .bg(if item.selected {
                                    tokens.gray_800
                                } else {
                                    tokens.surface(SurfaceLayer::Layer2)
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(move |_, _, cx| {
                                    sh_sel.update(cx, |s, cx| {
                                        s.toggle_subscription_select(idx);
                                        cx.notify();
                                    });
                                })
                                .when(item.selected, |el| {
                                    el.child(icons::icon(icons::check(), 12.0, tokens.gray_25))
                                }),
                        )
                        .child(sender_avatar(
                            &tokens,
                            &item.sender_name,
                            &item.sender_email,
                            None,
                            30.0,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(px(TYPE_TITLE_S))
                                        .font_weight(WEIGHT_BOLD)
                                        .text_color(tokens.text_primary)
                                        .truncate()
                                        .child(if item.sender_name.is_empty() {
                                            item.sender_email.clone()
                                        } else {
                                            item.sender_name.clone()
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(TYPE_DETAIL))
                                        .text_color(tokens.text_muted)
                                        .truncate()
                                        .child(format!(
                                            "{} · {} messages",
                                            item.sender_email, item.count
                                        )),
                                ),
                        )
                        .child(method_badge(&tokens, item))
                        .child(if item.unsubscribed {
                            div()
                                .px(px(SP_8))
                                .py(px(SP_4))
                                .rounded(px(RADIUS_PILL))
                                .bg(tokens.positive_soft)
                                .text_color(tokens.positive)
                                .text_size(px(TYPE_DETAIL))
                                .font_weight(WEIGHT_MEDIUM)
                                .child("Unsubscribed")
                                .into_any_element()
                        } else {
                            action_btn(
                                ("sub-unsub-one", idx),
                                &tokens,
                                ButtonTone::Secondary,
                                Some(if can_direct {
                                    icons::bell()
                                } else {
                                    icons::external_link()
                                }),
                                Some(if can_direct {
                                    "Unsubscribe"
                                } else {
                                    "Open page"
                                }),
                                None,
                                false,
                                move |_, cx| {
                                    let msg = sh_row.update(cx, |s, cx| {
                                        let res = s.unsubscribe_single_subscription(idx);
                                        cx.notify();
                                        res
                                    });
                                    v_row.update(cx, |this, cx| {
                                        this.feedback = Some(msg);
                                        cx.notify();
                                    });
                                },
                            )
                            .into_any_element()
                        }),
                );
            }
            list.into_any_element()
        };

        surface(&tokens, SurfaceLayer::Layer2)
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(hairline_h(&tokens))
            .when_some(self.feedback.as_ref(), |el, msg| {
                el.child(
                    div()
                        .w_full()
                        .px(px(SP_16))
                        .py(px(SP_8))
                        .bg(tokens.positive_soft)
                        .text_color(tokens.positive)
                        .text_size(px(TYPE_BODY_S))
                        .font_weight(WEIGHT_MEDIUM)
                        .child(msg.clone()),
                )
                .child(hairline_h(&tokens))
            })
            .child(body)
    }
}
