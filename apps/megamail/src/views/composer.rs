//! Spectrum 2 Elevated email composer modal with Send Later & Remind-if-no-reply.

use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::store::{ComposeDraft, SendLaterPreset};
use crate::ui::atoms::{action_btn, container_card, hairline_h};
use crate::ui::icons;
use crate::ui::motion;
use crate::ui::tokens::{
    ButtonTone, RADIUS_MD, RADIUS_PILL, S2Tokens, SP_6, SP_8, SP_12, SP_16, SurfaceLayer,
    TYPE_BODY_S, TYPE_DETAIL, TYPE_TITLE_M, WEIGHT_BOLD, WEIGHT_MEDIUM,
};

/// Events emitted by [`ComposerView`] to [`WorkspaceView`].
#[derive(Clone, Debug)]
pub enum ComposerEvent {
    Send(ComposeDraft),
    Discard,
}

pub struct ComposerView {
    focus_handle: FocusHandle,
    draft_id: String,
    account_id: String,
    in_reply_to: Option<String>,
    to_input: Entity<InputState>,
    cc_input: Entity<InputState>,
    bcc_input: Entity<InputState>,
    subject_input: Entity<InputState>,
    body_input: Entity<TextareaState>,
    show_cc_bcc: bool,
    send_later: Option<SendLaterPreset>,
    show_send_later_menu: bool,
    remind_if_no_reply: bool,
    error_message: Option<String>,
    override_dark: Option<bool>,
    reduced_motion: bool,
}

impl EventEmitter<ComposerEvent> for ComposerView {}

impl ComposerView {
    pub fn new(
        draft: ComposeDraft,
        override_dark: Option<bool>,
        reduced_motion: bool,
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
                .placeholder("Write your message…")
                .soft_wrap(true)
                .rows(12)
                .default_value(body_val)
        });

        if draft.to.trim().is_empty() {
            to_input.update(cx, |s, cx| s.focus(window, cx));
        } else {
            body_input.update(cx, |s, cx| s.focus(window, cx));
        }

        Self {
            focus_handle: cx.focus_handle(),
            draft_id: draft.id,
            account_id: draft.account_id,
            in_reply_to: draft.in_reply_to,
            to_input,
            cc_input,
            bcc_input,
            subject_input,
            body_input,
            show_cc_bcc,
            send_later: draft.send_later,
            show_send_later_menu: false,
            remind_if_no_reply: draft.remind_if_no_reply,
            error_message: None,
            override_dark,
            reduced_motion,
        }
    }

    fn build_draft(&self, cx: &Context<Self>) -> ComposeDraft {
        ComposeDraft {
            id: self.draft_id.clone(),
            account_id: self.account_id.clone(),
            to: self.to_input.read(cx).value().to_string(),
            cc: self.cc_input.read(cx).value().to_string(),
            bcc: self.bcc_input.read(cx).value().to_string(),
            subject: self.subject_input.read(cx).value().to_string(),
            body: self.body_input.read(cx).value().to_string(),
            in_reply_to: self.in_reply_to.clone(),
            send_later: self.send_later,
            remind_if_no_reply: self.remind_if_no_reply,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let draft = self.build_draft(cx);
        if draft.to.trim().is_empty() {
            self.error_message = Some("Add at least one recipient in To.".into());
            cx.notify();
            return;
        }
        self.error_message = None;
        cx.emit(ComposerEvent::Send(draft));
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            cx.emit(ComposerEvent::Discard);
        } else if ev.keystroke.key == "enter"
            && (ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform)
        {
            self.submit(cx);
        }
    }
}

impl Focusable for ComposerView {
    fn focus_handle(&self, _cx: &gpui_kit::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn field_row(tokens: &S2Tokens, label: &str, input: &Entity<InputState>) -> gpui_kit::Div {
    div()
        .w_full()
        .h(px(36.0))
        .px(px(SP_16))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(SP_8))
        .child(
            div()
                .w(px(56.0))
                .text_size(px(TYPE_DETAIL))
                .font_weight(WEIGHT_MEDIUM)
                .text_color(tokens.text_muted)
                .child(label.to_owned()),
        )
        .child(
            div()
                .flex_1()
                .child(Input::new(input).appearance(false).bordered(false)),
        )
}

impl Render for ComposerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = S2Tokens::from_window(window, self.override_dark);
        let entity = cx.entity();

        let send_label = match self.send_later {
            Some(preset) => format!("Schedule · {}", preset.label()),
            None => "Send".to_owned(),
        };

        let title = if self.in_reply_to.is_some() {
            "Reply"
        } else {
            "New Message"
        };

        let reduced = motion::prefers_reduced(self.reduced_motion, cx);

        div()
            .id("composer-backdrop")
            .absolute()
            .inset_0()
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
                    .w(px(680.0))
                    .max_h(px(640.0))
                    .p_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    // Header bar
                    .child(
                        div()
                            .w_full()
                            .h(px(46.0))
                            .px(px(SP_16))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(TYPE_TITLE_M))
                                    .font_weight(WEIGHT_BOLD)
                                    .text_color(tokens.text_primary)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(SP_6))
                                    .child({
                                        let e = entity.clone();
                                        action_btn(
                                            "composer-cc-toggle",
                                            &tokens,
                                            ButtonTone::Quiet,
                                            None,
                                            Some(if self.show_cc_bcc {
                                                "Hide Cc/Bcc"
                                            } else {
                                                "Cc/Bcc"
                                            }),
                                            None,
                                            self.show_cc_bcc,
                                            move |_, cx| {
                                                e.update(cx, |this, cx| {
                                                    this.show_cc_bcc = !this.show_cc_bcc;
                                                    cx.notify();
                                                });
                                            },
                                        )
                                    })
                                    .child({
                                        let e = entity.clone();
                                        action_btn(
                                            "composer-close",
                                            &tokens,
                                            ButtonTone::Quiet,
                                            Some(icons::close()),
                                            None,
                                            None,
                                            false,
                                            move |_, cx| {
                                                e.update(cx, |_, cx| {
                                                    cx.emit(ComposerEvent::Discard);
                                                });
                                            },
                                        )
                                    }),
                            ),
                    )
                    .child(hairline_h(&tokens))
                    // Recipient & subject fields
                    .child(field_row(&tokens, "To", &self.to_input))
                    .child(hairline_h(&tokens))
                    .when(self.show_cc_bcc, |el| {
                        el.child(field_row(&tokens, "Cc", &self.cc_input))
                            .child(hairline_h(&tokens))
                            .child(field_row(&tokens, "Bcc", &self.bcc_input))
                            .child(hairline_h(&tokens))
                    })
                    .child(field_row(&tokens, "Subject", &self.subject_input))
                    .child(hairline_h(&tokens))
                    // Multi-line body
                    .child(
                        div()
                            .w_full()
                            .flex_1()
                            .min_h(px(240.0))
                            .px(px(SP_16))
                            .py(px(SP_12))
                            .child(
                                Textarea::new(&self.body_input)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(px(240.0)),
                            ),
                    )
                    // Inline validation banner
                    .when_some(self.error_message.as_ref(), |el, msg| {
                        el.child(
                            div()
                                .mx(px(SP_16))
                                .mb(px(SP_8))
                                .px(px(SP_12))
                                .py(px(SP_6))
                                .rounded(px(RADIUS_MD))
                                .bg(tokens.negative_soft)
                                .text_color(tokens.negative)
                                .text_size(px(TYPE_BODY_S))
                                .child(msg.clone()),
                        )
                    })
                    // Optional Send Later preset strip
                    .when(self.show_send_later_menu, |el| {
                        let mut strip = div()
                            .w_full()
                            .px(px(SP_16))
                            .py(px(SP_8))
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
                    // Footer actions (Rule of One: Send is the sole Accent CTA)
                    .child(
                        div()
                            .w_full()
                            .px(px(SP_16))
                            .py(px(SP_12))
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
                                                e.update(cx, |this, cx| this.submit(cx));
                                            },
                                        )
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
                                        div()
                                            .id("composer-remind-pill")
                                            .h(px(30.0))
                                            .px(px(SP_12))
                                            .rounded(px(RADIUS_PILL))
                                            .border_1()
                                            .border_color(if active {
                                                tokens.border_strong
                                            } else {
                                                tokens.border
                                            })
                                            .bg(if active {
                                                tokens.selected_bg
                                            } else {
                                                tokens.surface(SurfaceLayer::Layer2)
                                            })
                                            .text_color(if active {
                                                tokens.selected_fg
                                            } else {
                                                tokens.text_secondary
                                            })
                                            .text_size(px(TYPE_BODY_S))
                                            .font_weight(WEIGHT_MEDIUM)
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(SP_6))
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(tokens.hover_bg))
                                            .on_click(move |_, _, cx| {
                                                e.update(cx, |this, cx| {
                                                    this.remind_if_no_reply =
                                                        !this.remind_if_no_reply;
                                                    cx.notify();
                                                });
                                            })
                                            .child(icons::icon(
                                                icons::bell(),
                                                13.0,
                                                if active {
                                                    tokens.selected_fg
                                                } else {
                                                    tokens.text_muted
                                                },
                                            ))
                                            .child("Remind if no reply (3d)")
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
