//! Spectrum 2 Settings modal (`Elevated`) with appearance, layout, reader, and shortcuts reference.

use gpui_kit::{
    Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};

use crate::store::{LayoutMode, MailStore, ReaderMode};
use crate::ui::atoms::{action_btn, container_card, hairline_h, kbd_hint, section_header};
use crate::ui::icons;
use crate::ui::motion;
use crate::ui::tokens::{
    ButtonTone, RADIUS_MD, S2Tokens, SP_4, SP_6, SP_8, SP_12, SP_16, SurfaceLayer, TYPE_BODY_S,
    TYPE_DETAIL, TYPE_TITLE_M, WEIGHT_BOLD, WEIGHT_MEDIUM,
};

/// Events emitted by [`SettingsModal`].
#[derive(Clone, Debug)]
pub enum SettingsEvent {
    Close,
}

pub struct SettingsModal {
    focus_handle: FocusHandle,
    store: Entity<MailStore>,
    _obs: Subscription,
}

impl EventEmitter<SettingsEvent> for SettingsModal {}

impl SettingsModal {
    pub fn new(store: Entity<MailStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let obs = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            focus_handle,
            store,
            _obs: obs,
        }
    }

    fn set_dark_mode(store: &Entity<MailStore>, target: Option<bool>, cx: &mut gpui_kit::App) {
        store.update(cx, |s, cx| {
            for _ in 0..3 {
                if s.prefs().dark_mode == target {
                    break;
                }
                s.toggle_theme();
            }
            cx.notify();
        });
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            cx.emit(SettingsEvent::Close);
        }
    }
}

impl Focusable for SettingsModal {
    fn focus_handle(&self, _cx: &gpui_kit::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn setting_row(
    tokens: &S2Tokens,
    title: &str,
    description: &str,
    control: impl IntoElement,
) -> gpui_kit::Div {
    div()
        .w_full()
        .py(px(SP_8))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(SP_12))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(TYPE_BODY_S))
                        .font_weight(WEIGHT_MEDIUM)
                        .text_color(tokens.text_primary)
                        .child(title.to_owned()),
                )
                .child(
                    div()
                        .text_size(px(TYPE_DETAIL))
                        .text_color(tokens.text_muted)
                        .child(description.to_owned()),
                ),
        )
        .child(control)
}

impl Render for SettingsModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prefs = self.store.read(cx).prefs().clone();
        let tokens = S2Tokens::from_window(window, prefs.dark_mode);
        let store_handle = self.store.clone();
        let modal = cx.entity();

        // Appearance segmented pills (System / Light / Dark)
        let appearance_control = {
            let mut row = div().flex().flex_row().items_center().gap(px(SP_4));
            for (idx, (label, target)) in [
                ("System", None),
                ("Light", Some(false)),
                ("Dark", Some(true)),
            ]
            .into_iter()
            .enumerate()
            {
                let sh = store_handle.clone();
                row = row.child(action_btn(
                    ("settings-theme", idx),
                    &tokens,
                    ButtonTone::Secondary,
                    None,
                    Some(label),
                    None,
                    prefs.dark_mode == target,
                    move |_, cx| Self::set_dark_mode(&sh, target, cx),
                ));
            }
            row
        };

        // Layout segmented pills (Full / Right / Below)
        let layout_control = {
            let mut row = div().flex().flex_row().items_center().gap(px(SP_4));
            for mode in [LayoutMode::Full, LayoutMode::Right, LayoutMode::Below] {
                let sh = store_handle.clone();
                row = row.child(action_btn(
                    ("settings-layout", mode as usize),
                    &tokens,
                    ButtonTone::Secondary,
                    None,
                    Some(mode.label()),
                    None,
                    prefs.layout == mode,
                    move |_, cx| {
                        sh.update(cx, |s, cx| {
                            s.set_layout(mode);
                            cx.notify();
                        });
                    },
                ));
            }
            row
        };

        // Reader default mode (Original / Clean / Text)
        let reader_control = {
            let mut row = div().flex().flex_row().items_center().gap(px(SP_4));
            for mode in [ReaderMode::Original, ReaderMode::Clean, ReaderMode::Text] {
                let sh = store_handle.clone();
                row = row.child(action_btn(
                    ("settings-reader", mode as usize),
                    &tokens,
                    ButtonTone::Secondary,
                    None,
                    Some(mode.label()),
                    None,
                    prefs.reader_mode == mode,
                    move |_, cx| {
                        sh.update(cx, |s, cx| {
                            s.set_reader_mode(mode);
                            cx.notify();
                        });
                    },
                ));
            }
            row
        };

        // Keyboard shortcuts reference grid
        let shortcuts: [(&str, &str); 13] = [
            ("Next / Previous thread", "J / K"),
            ("Open / Back to list", "Enter / Esc"),
            ("Archive thread", "E"),
            ("Move to Trash", "#"),
            ("Toggle Star / Read", "S / U"),
            ("Screener: Allow / Block sender", "Y / N"),
            ("Compose new message", "C"),
            ("Reply / Reply All / Forward", "R / A / F"),
            ("Cycle layout (Full/Right/Below)", "F8"),
            ("Cycle reader mode", "V"),
            ("Toggle navigation rail", "Ctrl+B"),
            ("Command palette", "Ctrl+K"),
            ("Undo last triage action", "Z"),
        ];

        let mut kbd_grid = div()
            .w_full()
            .p(px(SP_8))
            .rounded(px(RADIUS_MD))
            .bg(tokens.surface(SurfaceLayer::Layer1))
            .border_1()
            .border_color(tokens.border)
            .flex()
            .flex_col()
            .gap(px(SP_6));

        for (desc, keys) in shortcuts {
            kbd_grid = kbd_grid.child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(TYPE_DETAIL))
                            .text_color(tokens.text_secondary)
                            .child(desc),
                    )
                    .child(kbd_hint(&tokens, keys)),
            );
        }

        let reduced = motion::prefers_reduced(prefs.reduced_motion, cx);

        div()
            .id("settings-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(tokens.active_bg)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Close)))
            .child(motion::reveal_modal(
                container_card(&tokens, SurfaceLayer::Elevated)
                    .id("settings-dialog")
                    .w(px(580.0))
                    .max_h(px(620.0))
                    .p_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    // Header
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
                                    .child(icons::icon(icons::settings(), 16.0, tokens.text_primary))
                                    .child(
                                        div()
                                            .text_size(px(TYPE_TITLE_M))
                                            .font_weight(WEIGHT_BOLD)
                                            .text_color(tokens.text_primary)
                                            .child("Settings"),
                                    ),
                            )
                            .child({
                                let m = modal.clone();
                                action_btn(
                                    "settings-close",
                                    &tokens,
                                    ButtonTone::Quiet,
                                    Some(icons::close()),
                                    None,
                                    Some("Esc"),
                                    false,
                                    move |_, cx| {
                                        m.update(cx, |_, cx| cx.emit(SettingsEvent::Close));
                                    },
                                )
                            }),
                    )
                    .child(hairline_h(&tokens))
                    // Scrollable settings body
                    .child(
                        div()
                            .id("settings-scroll")
                            .flex_1()
                            .overflow_y_scroll()
                            .px(px(SP_16))
                            .py(px(SP_12))
                            .flex()
                            .flex_col()
                            .gap(px(SP_4))
                            .child(section_header(&tokens, "Appearance & Layout"))
                            .child(setting_row(
                                &tokens,
                                "Appearance",
                                "Follow system appearance or force Spectrum 2 Light / Dark.",
                                appearance_control,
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
                                "Original HTML WebView, Clean formatted view, or Plain Text (V).",
                                reader_control,
                            ))
                            .child(hairline_h(&tokens))
                            .child(section_header(&tokens, "Reader & Accessibility"))
                            .child(setting_row(
                                &tokens,
                                "Sender context panel",
                                "Show sender avatar, DMARC verification, and recent threads.",
                                {
                                    let sh = store_handle.clone();
                                    action_btn(
                                        "settings-sender-panel",
                                        &tokens,
                                        ButtonTone::Secondary,
                                        None,
                                        Some(if prefs.show_sender_panel { "On" } else { "Off" }),
                                        None,
                                        prefs.show_sender_panel,
                                        move |_, cx| {
                                            sh.update(cx, |s, cx| {
                                                s.toggle_sender_panel();
                                                cx.notify();
                                            });
                                        },
                                    )
                                },
                            ))
                            .child(setting_row(
                                &tokens,
                                "Reduced motion",
                                "Minimize UI transitions and motion effects.",
                                {
                                    let sh = store_handle.clone();
                                    action_btn(
                                        "settings-reduced-motion",
                                        &tokens,
                                        ButtonTone::Secondary,
                                        None,
                                        Some(if prefs.reduced_motion { "On" } else { "Off" }),
                                        None,
                                        prefs.reduced_motion,
                                        move |_, cx| {
                                            sh.update(cx, |s, cx| {
                                                s.toggle_reduced_motion();
                                                cx.notify();
                                            });
                                        },
                                    )
                                },
                            ))
                            .child(setting_row(
                                &tokens,
                                "Auto-load remote images",
                                "Trusted senders load images automatically; DMARC-fail/Spam stay blocked until trusted.",
                                {
                                    let sh = store_handle.clone();
                                    action_btn(
                                        "settings-auto-load-images",
                                        &tokens,
                                        ButtonTone::Secondary,
                                        None,
                                        Some(if prefs.auto_load_images {
                                            "Trusted senders"
                                        } else {
                                            "Manual only"
                                        }),
                                        None,
                                        prefs.auto_load_images,
                                        move |_, cx| {
                                            sh.update(cx, |s, cx| {
                                                s.toggle_auto_load_images();
                                                cx.notify();
                                            });
                                        },
                                    )
                                },
                            ))
                            .child(hairline_h(&tokens))
                            .child(section_header(&tokens, "Keyboard Shortcuts"))
                            .child(kbd_grid),
                    ),
                "settings-modal-reveal",
                reduced,
            ))
    }
}
