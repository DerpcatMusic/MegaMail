//! Spectrum 2 Add Account modal (`Elevated`) for Email + App Password onboarding.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};

use crate::store::MailStore;
use crate::ui::atoms::{action_btn, container_card, hairline_h};
use crate::ui::icons;
use crate::ui::motion;
use crate::ui::tokens::{
    ButtonTone, RADIUS_MD, S2Tokens, SP_4, SP_8, SP_12, SP_16, SurfaceLayer, TYPE_BODY_S,
    TYPE_DETAIL, TYPE_TITLE_M, WEIGHT_BOLD, WEIGHT_MEDIUM,
};

/// Events emitted by [`SetupModal`].
#[derive(Clone, Debug)]
pub enum SetupEvent {
    AccountAdded(String),
    Close,
}

pub struct SetupModal {
    focus_handle: FocusHandle,
    store: Entity<MailStore>,
    email_input: Entity<InputState>,
    password_input: Entity<InputState>,
    label_input: Entity<InputState>,
    error_message: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SetupEvent> for SetupModal {}

impl SetupModal {
    pub fn new(store: Entity<MailStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let email_input = cx
            .new(|cx| InputState::new(window, cx).placeholder("you@fastmail.com or you@gmail.com"));
        let password_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("App password")
                .masked(true)
        });
        let label_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Optional label (e.g. Work, Personal)")
        });

        email_input.update(cx, |s, cx| s.focus(window, cx));

        let sub_pw = cx.subscribe_in(
            &password_input,
            window,
            |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.submit(cx);
                }
            },
        );
        let sub_lbl = cx.subscribe_in(&label_input, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.submit(cx);
            }
        });

        Self {
            focus_handle: cx.focus_handle(),
            store,
            email_input,
            password_input,
            label_input,
            error_message: None,
            _subscriptions: vec![sub_pw, sub_lbl],
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let email = self.email_input.read(cx).value().trim().to_owned();
        let password = self.password_input.read(cx).value().trim().to_owned();
        let label_raw = self.label_input.read(cx).value().trim().to_owned();
        let label = if label_raw.is_empty() {
            None
        } else {
            Some(label_raw)
        };

        if email.is_empty() || !email.contains('@') {
            self.error_message = Some("Enter a valid email address.".into());
            cx.notify();
            return;
        }
        if password.is_empty() {
            self.error_message = Some("Enter your IMAP/SMTP app password.".into());
            cx.notify();
            return;
        }

        let result = self.store.update(cx, |s, cx| {
            let res = s.add_account_app_password(email, password, label);
            if res.is_ok() {
                cx.notify();
            }
            res
        });

        match result {
            Ok(msg) => {
                self.error_message = None;
                cx.emit(SetupEvent::AccountAdded(msg));
            }
            Err(err) => {
                self.error_message = Some(err);
                cx.notify();
            }
        }
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            cx.emit(SetupEvent::Close);
        }
    }
}

impl Focusable for SetupModal {
    fn focus_handle(&self, _cx: &gpui_kit::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn labeled_field(tokens: &S2Tokens, label: &str, input: Input) -> gpui_kit::Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(SP_4))
        .child(
            div()
                .text_size(px(TYPE_DETAIL))
                .font_weight(WEIGHT_MEDIUM)
                .text_color(tokens.text_secondary)
                .child(label.to_owned()),
        )
        .child(
            div()
                .w_full()
                .px(px(SP_8))
                .py(px(2.0))
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(tokens.border_strong)
                .bg(tokens.surface(SurfaceLayer::Layer1))
                .child(input),
        )
}

impl Render for SetupModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prefs = self.store.read(cx).prefs();
        let tokens = S2Tokens::from_window(window, prefs.dark_mode);
        let reduced = motion::prefers_reduced(prefs.reduced_motion, cx);
        let modal = cx.entity();

        div()
            .id("setup-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(tokens.active_bg)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SetupEvent::Close)))
            .child(motion::reveal_modal(
                container_card(&tokens, SurfaceLayer::Elevated)
                    .id("setup-dialog")
                    .w(px(460.0))
                    .p_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .w_full()
                            .h(px(48.0))
                            .px(px(SP_16))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(SP_8))
                                    .child(icons::icon(icons::user(), 16.0, tokens.text_primary))
                                    .child(
                                        div()
                                            .text_size(px(TYPE_TITLE_M))
                                            .font_weight(WEIGHT_BOLD)
                                            .text_color(tokens.text_primary)
                                            .child("Add Email Account"),
                                    ),
                            )
                            .child({
                                let m = modal.clone();
                                action_btn(
                                    "setup-close",
                                    &tokens,
                                    ButtonTone::Quiet,
                                    Some(icons::close()),
                                    None,
                                    Some("Esc"),
                                    false,
                                    move |_, cx| {
                                        m.update(cx, |_, cx| cx.emit(SetupEvent::Close));
                                    },
                                )
                            }),
                    )
                    .child(hairline_h(&tokens))
                    .child(
                        div()
                            .w_full()
                            .p(px(SP_16))
                            .flex()
                            .flex_col()
                            .gap(px(SP_12))
                            .child(
                                div()
                                    .text_size(px(TYPE_DETAIL))
                                    .text_color(tokens.text_muted)
                                    .child("MegaMail automatically discovers encrypted IMAP/SMTP settings for Fastmail, Gmail, iCloud, and custom domains."),
                            )
                            .child(labeled_field(
                                &tokens,
                                "Email address",
                                Input::new(&self.email_input)
                                    .appearance(false)
                                    .bordered(false),
                            ))
                            .child(labeled_field(
                                &tokens,
                                "App password",
                                Input::new(&self.password_input)
                                    .appearance(false)
                                    .bordered(false)
                                    .mask_toggle(),
                            ))
                            .child(labeled_field(
                                &tokens,
                                "Account label (optional)",
                                Input::new(&self.label_input)
                                    .appearance(false)
                                    .bordered(false),
                            ))
                            .when_some(self.error_message.as_ref(), |el, err| {
                                el.child(
                                    div()
                                        .w_full()
                                        .px(px(SP_12))
                                        .py(px(SP_8))
                                        .rounded(px(RADIUS_MD))
                                        .bg(tokens.negative_soft)
                                        .text_color(tokens.negative)
                                        .text_size(px(TYPE_BODY_S))
                                        .child(err.clone()),
                                )
                            }),
                    )
                    .child(hairline_h(&tokens))
                    .child(
                        div()
                            .w_full()
                            .px(px(SP_16))
                            .py(px(SP_12))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(SP_8))
                            .child({
                                let m = modal.clone();
                                action_btn(
                                    "setup-cancel",
                                    &tokens,
                                    ButtonTone::Quiet,
                                    None,
                                    Some("Cancel"),
                                    None,
                                    false,
                                    move |_, cx| {
                                        m.update(cx, |_, cx| cx.emit(SetupEvent::Close));
                                    },
                                )
                            })
                            .child({
                                let m = modal.clone();
                                action_btn(
                                    "setup-submit",
                                    &tokens,
                                    ButtonTone::Accent,
                                    Some(icons::check()),
                                    Some("Connect Account"),
                                    None,
                                    false,
                                    move |_, cx| {
                                        m.update(cx, |this, cx| this.submit(cx));
                                    },
                                )
                            }),
                    ),
                "setup-modal-reveal",
                reduced,
            ))
    }
}
