//! Spectrum 2 Settings modal (`Elevated`) with Theme Presets, Appearance, Density,
//! UI Scale, Layout, Reader, Image Privacy, and Keyboard Shortcuts — fully viewport-safe
//! and uncropped via intrinsic flex + `min_h_0()` scrolling.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};

use crate::store::{Density, LayoutMode, MailStore, ReaderMode, ThemePreset, UiScale};
use crate::ui::atoms::{action_btn, container_card, hairline_h, kbd_hint, section_header};
use crate::ui::icons;
use crate::ui::motion;
use crate::ui::tokens::{
    ButtonTone, RADIUS_MD, RADIUS_PILL, S2Tokens, SP_4, SP_6, SP_8, SP_12, SP_16, SurfaceLayer,
    TYPE_BODY_S, TYPE_DETAIL, TYPE_TITLE_M, WEIGHT_BOLD, WEIGHT_MEDIUM,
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
        .py(px(tokens.sp(SP_8)))
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(SP_12))
        .child(
            div()
                .flex_1()
                .min_w(px(220.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(tokens.text(TYPE_BODY_S)))
                        .font_weight(WEIGHT_MEDIUM)
                        .text_color(tokens.text_primary)
                        .child(title.to_owned()),
                )
                .child(
                    div()
                        .text_size(px(tokens.text(TYPE_DETAIL)))
                        .text_color(tokens.text_muted)
                        .child(description.to_owned()),
                ),
        )
        .child(div().flex_shrink_0().child(control))
}

impl Render for SettingsModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prefs = self.store.read(cx).prefs().clone();
        let tokens = S2Tokens::from_prefs(window, &prefs);
        let store_handle = self.store.clone();
        let modal = cx.entity();

        // Viewport-responsive dialog size so Settings is NEVER cropped on small or large windows.
        let vp = window.viewport_size();
        let dialog_w = (f32::from(vp.width) - 64.0).clamp(440.0, 680.0);
        let dialog_max_h = (f32::from(vp.height) - 64.0).clamp(380.0, 820.0);

        // Theme Preset swatch cards (Spectrum / Superhuman / Paper / Midnight)
        let theme_cards = {
            let mut row = div()
                .w_full()
                .py(px(SP_6))
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(SP_8));
            for preset in ThemePreset::ALL {
                let active = prefs.theme_preset == preset;
                let (l1, l2, acc) = S2Tokens::preset_swatch(tokens.mode, preset);
                let sh = store_handle.clone();
                let hover_bg = tokens.hover_bg;
                row = row.child(
                    div()
                        .id(("settings-preset", preset as usize))
                        .flex_1()
                        .min_w(px(130.0))
                        .p(px(SP_8))
                        .rounded(px(RADIUS_MD))
                        .border_1()
                        .border_color(if active { tokens.accent } else { tokens.border })
                        .bg(if active {
                            tokens.selected_bg
                        } else {
                            tokens.surface(SurfaceLayer::Layer1)
                        })
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(move |_, _, cx| {
                            sh.update(cx, |s, cx| {
                                s.set_theme_preset(preset);
                                cx.notify();
                            });
                        })
                        .flex()
                        .flex_col()
                        .gap(px(SP_6))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .w(px(14.0))
                                                .h(px(14.0))
                                                .rounded(px(RADIUS_PILL))
                                                .bg(l1)
                                                .border_1()
                                                .border_color(tokens.border_strong),
                                        )
                                        .child(
                                            div()
                                                .w(px(14.0))
                                                .h(px(14.0))
                                                .rounded(px(RADIUS_PILL))
                                                .bg(l2)
                                                .border_1()
                                                .border_color(tokens.border_strong),
                                        )
                                        .child(
                                            div()
                                                .w(px(14.0))
                                                .h(px(14.0))
                                                .rounded(px(RADIUS_PILL))
                                                .bg(acc),
                                        ),
                                )
                                .when(active, |el| {
                                    el.child(icons::icon(icons::check(), 13.0, tokens.accent))
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(1.0))
                                .child(
                                    div()
                                        .text_size(px(tokens.text(TYPE_BODY_S)))
                                        .font_weight(WEIGHT_BOLD)
                                        .text_color(tokens.text_primary)
                                        .child(preset.label()),
                                )
                                .child(
                                    div()
                                        .text_size(px(tokens.text(TYPE_DETAIL)))
                                        .text_color(tokens.text_muted)
                                        .child(preset.subtitle()),
                                ),
                        ),
                );
            }
            row
        };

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
                    move |_, cx| {
                        sh.update(cx, |s, cx| {
                            s.set_dark_mode(target);
                            cx.notify();
                        });
                    },
                ));
            }
            row
        };

        // Density segmented pills (Compact / Comfortable / Spacious)
        let density_control = {
            let mut row = div().flex().flex_row().items_center().gap(px(SP_4));
            for density in Density::ALL {
                let sh = store_handle.clone();
                row = row.child(action_btn(
                    ("settings-density", density as usize),
                    &tokens,
                    ButtonTone::Secondary,
                    None,
                    Some(density.label()),
                    None,
                    prefs.density == density,
                    move |_, cx| {
                        sh.update(cx, |s, cx| {
                            s.set_density(density);
                            cx.notify();
                        });
                    },
                ));
            }
            row
        };

        // UI Scale segmented pills (90% / 100% / 112%)
        let scale_control = {
            let mut row = div().flex().flex_row().items_center().gap(px(SP_4));
            for scale in UiScale::ALL {
                let sh = store_handle.clone();
                row = row.child(action_btn(
                    ("settings-scale", scale as usize),
                    &tokens,
                    ButtonTone::Secondary,
                    None,
                    Some(scale.short_label()),
                    None,
                    prefs.ui_scale == scale,
                    move |_, cx| {
                        sh.update(cx, |s, cx| {
                            s.set_ui_scale(scale);
                            cx.notify();
                        });
                    },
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
        let shortcuts: [(&str, &str); 14] = [
            ("Next / Previous thread", "J / K"),
            ("Select all visible threads", "Ctrl+A"),
            ("Open / Clear selection / Back", "Enter / Esc"),
            ("Archive thread(s)", "E"),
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
                            .text_size(px(tokens.text(TYPE_DETAIL)))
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
            .p(px(SP_16))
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
                    .w(px(dialog_w))
                    .h(px(dialog_max_h))
                    .max_h(px(dialog_max_h))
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
                            .flex_shrink_0()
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
                                            .text_size(px(tokens.text(TYPE_TITLE_M)))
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
                    // Scrollable settings body with `min_h_0()` so flexbox shrinks & scrolls cleanly
                    .child(
                        div()
                            .id("settings-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(SP_16))
                            .py(px(SP_12))
                            .flex()
                            .flex_col()
                            .gap(px(SP_4))
                            .child(section_header(&tokens, "Theme & Palette"))
                            .child(theme_cards)
                            .child(setting_row(
                                &tokens,
                                "Color mode",
                                "Follow system appearance or force Light / Dark mode.",
                                appearance_control,
                            ))
                            .child(hairline_h(&tokens))
                            .child(section_header(&tokens, "Density, Sizing & Layout"))
                            .child(setting_row(
                                &tokens,
                                "Information density",
                                "Adjust row height and spacing across the sidebar, list, and reader.",
                                density_control,
                            ))
                            .child(setting_row(
                                &tokens,
                                "Interface scale",
                                "Scale typography, icons, and reading column width.",
                                scale_control,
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
                                "Original rich HTML, Clean formatted view, or selectable Plain Text (V).",
                                reader_control,
                            ))
                            .child(hairline_h(&tokens))
                            .child(section_header(&tokens, "Reader & Privacy"))
                            .child(setting_row(
                                &tokens,
                                "Remote images",
                                "Auto-load remote images for all messages, or require manual trust per sender.",
                                {
                                    let sh = store_handle.clone();
                                    action_btn(
                                        "settings-auto-load-images",
                                        &tokens,
                                        ButtonTone::Secondary,
                                        None,
                                        Some(if prefs.auto_load_images {
                                            "Allow all"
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
                            .child(hairline_h(&tokens))
                            .child(section_header(&tokens, "Keyboard Shortcuts"))
                            .child(kbd_grid),
                    ),
                "settings-modal-reveal",
                reduced,
            ))
    }
}
