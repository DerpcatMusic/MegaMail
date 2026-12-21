//! Pure GPU-native email body reader powered by Dioxus Blitz (`Original` HTML with
//! full Stylo CSS + Taffy layout + reversible Auto-Dark-Mode + link hit-testing +
//! native drag-to-select), plus GPUI Kit `TextView` (`Clean` Markdown and selectable `Text`).
//!
//! Runs 100% natively on GPUI Fast (native Wayland on Hyprland, native X11 on X11)
//! without GTK3/WebKitGTK child windows, eliminating XWayland focus stealing and
//! synchronous X11/GTK IPC frame drops.

use std::cell::Cell;
use std::rc::Rc;

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Bounds, ClipboardItem, Context, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, img, px,
};

use crate::store::{ReaderMode, UserPrefs};
use crate::ui::tokens::{
    RADIUS_MD, RADIUS_PILL, RADIUS_SM, S2Tokens, SP_4, SP_8, SP_12, SP_16, SurfaceLayer, TYPE_BODY,
    TYPE_BODY_S, TYPE_DETAIL, ThemeMode, WEIGHT_MEDIUM,
};
use crate::views::blitz_pane::{BlitzEmailSurface, strip_tracking_params};
use crate::views::open_external_url;

/// Reusable retained email-body view with cached Blitz/TextView documents so hover/scroll
/// repaints never re-sanitize HTML or re-parse CSS.
pub struct HtmlPane {
    html_raw: Option<String>,
    text_body: String,
    clean_markdown: String,
    mode: ReaderMode,
    images_allowed: bool,
    prefs: UserPrefs,
    /// Retained interactive Blitz HTML/CSS document + HiDPI GPU tiles.
    blitz: Option<BlitzEmailSurface>,
    /// Whether to adapt light emails into dark mode when MegaMail's UI is dark.
    auto_dark_enabled: bool,
    /// Visual zoom multiplier for the Blitz email surface (`0.75..=1.75`).
    zoom: f32,
    /// Last measured width of the Blitz surface container (in logical px).
    measured_width: Rc<Cell<f32>>,
    /// Last measured window bounds of the Blitz surface for exact mouse -> CSS mapping.
    surface_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Wakeup channel triggered when background remote images finish loading in Blitz.
    net_wakeup_tx: UnboundedSender<()>,
    _net_wakeup_task: Option<Task<()>>,
    /// Press start position to distinguish a link click from a drag selection.
    press_origin: Option<(f32, f32)>,
    /// Fallback sanitized HTML for `TextView::html` if Blitz has no HTML.
    prepared_html: SharedString,
    /// Cached markdown for `TextView::markdown`, recomputed only when content changes.
    prepared_markdown: SharedString,
    /// Cached escaped HTML for `ReaderMode::Text` so plain text is 100% selectable & copyable!
    prepared_plain_html: SharedString,
    /// Monotonic counter so `TextView` IDs refresh cleanly on message switch.
    doc_revision: u64,
}

impl HtmlPane {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (net_wakeup_tx, mut net_wakeup_rx) = unbounded::<()>();
        let wakeup_task = cx.spawn(async move |this, cx| {
            while net_wakeup_rx.next().await.is_some() {
                // Drain coalesced image arrivals so multiple images trigger one clean repaint.
                while net_wakeup_rx.try_recv().is_ok() {}
                let _ = this.update(cx, |pane, cx| {
                    if let Some(blitz) = pane.blitz.as_mut() {
                        blitz.poll_resources_and_repaint();
                        cx.notify();
                    }
                });
            }
        });

        Self {
            html_raw: None,
            text_body: String::new(),
            clean_markdown: String::new(),
            mode: ReaderMode::Original,
            images_allowed: true,
            prefs: UserPrefs::default(),
            blitz: None,
            auto_dark_enabled: true,
            zoom: 1.0,
            measured_width: Rc::new(Cell::new(720.0)),
            surface_bounds: Rc::new(Cell::new(None)),
            net_wakeup_tx,
            _net_wakeup_task: Some(wakeup_task),
            press_origin: None,
            prepared_html: SharedString::default(),
            prepared_markdown: SharedString::default(),
            prepared_plain_html: SharedString::default(),
            doc_revision: 0,
        }
    }

    /// Update the message body, clean markdown, reader mode, image trust, and prefs.
    /// Only recomputes sanitized HTML/CSS/Markdown when the effective content changes.
    #[allow(clippy::too_many_arguments)]
    pub fn set_content(
        &mut self,
        html: Option<String>,
        text: String,
        clean_markdown: String,
        mode: ReaderMode,
        images_allowed: bool,
        prefs: UserPrefs,
        cx: &mut Context<Self>,
    ) {
        let html_changed = self.html_raw != html || self.images_allowed != images_allowed;
        let text_changed = self.text_body != text;
        let md_changed = self.clean_markdown != clean_markdown || text_changed;
        let mode_changed = self.mode != mode;
        let prefs_changed = self.prefs.dark_mode != prefs.dark_mode
            || self.prefs.theme_preset != prefs.theme_preset
            || self.prefs.density != prefs.density
            || self.prefs.ui_scale != prefs.ui_scale;

        if !html_changed && !text_changed && !md_changed && !mode_changed && !prefs_changed {
            return;
        }

        self.html_raw = html;
        self.text_body = text;
        self.clean_markdown = clean_markdown;
        self.mode = mode;
        self.images_allowed = images_allowed;
        self.prefs = prefs;

        if html_changed {
            // Invalidate retained Blitz surface so `render()` builds it with live window scale & theme.
            self.blitz = None;
            self.prepared_html = self
                .html_raw
                .as_deref()
                .map(|raw| prepare_native_html(raw, self.images_allowed))
                .unwrap_or_default()
                .into();
            self.doc_revision = self.doc_revision.wrapping_add(1);
        }

        if md_changed {
            self.prepared_markdown = self.effective_clean_markdown().into();
            self.doc_revision = self.doc_revision.wrapping_add(1);
        }

        if text_changed {
            let display = if self.text_body.trim().is_empty() {
                "(No message body)"
            } else {
                self.text_body.as_str()
            };
            self.prepared_plain_html = plain_text_to_selectable_html(display).into();
            self.doc_revision = self.doc_revision.wrapping_add(1);
        }

        cx.notify();
    }

    /// Open the full original HTML email in the user's external browser inside a
    /// strict-CSP, private (`0600`) temporary `.html` document.
    pub fn open_in_browser(&self) {
        let Some(raw) = self.html_raw.as_deref() else {
            return;
        };
        open_html_in_browser(raw, self.images_allowed, self.prefs.dark_mode.unwrap_or(false));
    }

    fn effective_clean_markdown(&self) -> String {
        if !self.clean_markdown.trim().is_empty() {
            return self.clean_markdown.clone();
        }
        if !self.text_body.trim().is_empty() {
            return self.text_body.clone();
        }
        "(No message body)".to_owned()
    }

    fn local_coords(&self, pos: gpui_kit::Point<Pixels>) -> Option<(f32, f32)> {
        let bounds = self.surface_bounds.get()?;
        let lx = f32::from(pos.x - bounds.origin.x);
        let ly = f32::from(pos.y - bounds.origin.y);
        if lx < 0.0 || ly < 0.0 {
            return None;
        }
        Some((lx, ly))
    }

    fn copy_selected_text(&self, cx: &mut Context<Self>) -> bool {
        if let Some(text) = self.blitz.as_ref().and_then(|b| b.selected_text()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            return true;
        }
        false
    }
}

impl Render for HtmlPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = S2Tokens::from_prefs(window, &self.prefs);

        match self.mode {
            ReaderMode::Original => {
                if let Some(raw_html) = self.html_raw.as_deref()
                    && !raw_html.trim().is_empty()
                {
                    let is_dark = tokens.mode == ThemeMode::Dark;
                    let dark_adapt = is_dark && self.auto_dark_enabled;
                    let theme = tokens.blitz_theme();
                    let width = self.measured_width.get().clamp(320.0, 1600.0);
                    let scale = window.scale_factor();

                    if let Some(blitz) = self.blitz.as_mut() {
                        blitz.update_presentation(width, scale, self.zoom, dark_adapt, theme);
                    } else {
                        self.blitz = Some(BlitzEmailSurface::load(
                            raw_html,
                            width,
                            scale,
                            self.zoom,
                            self.images_allowed,
                            dark_adapt,
                            theme,
                            Some(self.net_wakeup_tx.clone()),
                        ));
                    }

                    let entity = cx.entity().clone();
                    let hovered_link = self
                        .blitz
                        .as_ref()
                        .and_then(|b| b.hovered_link.clone());
                    let has_selection = self
                        .blitz
                        .as_ref()
                        .and_then(|b| b.selected_text())
                        .is_some();
                    let tiles = self
                        .blitz
                        .as_ref()
                        .map(|b| b.tiles.clone())
                        .unwrap_or_default();

                    let zoom_pct = (self.zoom * 100.0).round() as i32;
                    let controls_bar = div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(SP_8))
                        .px(px(SP_12))
                        .py(px(SP_4))
                        .border_b_1()
                        .border_color(tokens.border)
                        .bg(tokens.surface(SurfaceLayer::Layer1))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SP_8))
                                .text_size(px(TYPE_DETAIL))
                                .text_color(tokens.text_secondary)
                                .when(is_dark, |row| {
                                    let e = entity.clone();
                                    let active = self.auto_dark_enabled;
                                    row.child(
                                        div()
                                            .id("blitz-auto-dark-toggle")
                                            .cursor_pointer()
                                            .px(px(SP_8))
                                            .py(px(2.0))
                                            .rounded(px(RADIUS_PILL))
                                            .border_1()
                                            .border_color(if active {
                                                tokens.accent
                                            } else {
                                                tokens.border
                                            })
                                            .bg(if active {
                                                tokens.accent_soft
                                            } else {
                                                tokens.surface(SurfaceLayer::Layer2)
                                            })
                                            .text_color(if active {
                                                tokens.accent
                                            } else {
                                                tokens.text_secondary
                                            })
                                            .font_weight(WEIGHT_MEDIUM)
                                            .on_click(move |_, _, cx| {
                                                e.update(cx, |pane, cx| {
                                                    pane.auto_dark_enabled =
                                                        !pane.auto_dark_enabled;
                                                    cx.notify();
                                                });
                                            })
                                            .child(if active {
                                                "Auto Dark"
                                            } else {
                                                "Original Light"
                                            }),
                                    )
                                })
                                .when(has_selection, |row| {
                                    let e = entity.clone();
                                    row.child(
                                        div()
                                            .id("blitz-copy-sel")
                                            .cursor_pointer()
                                            .px(px(SP_8))
                                            .py(px(2.0))
                                            .rounded(px(RADIUS_PILL))
                                            .bg(tokens.accent)
                                            .text_color(tokens.on_accent)
                                            .font_weight(WEIGHT_MEDIUM)
                                            .on_click(move |_, _, cx| {
                                                e.update(cx, |pane, cx| {
                                                    pane.copy_selected_text(cx);
                                                });
                                            })
                                            .child("Copy Selection"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SP_4))
                                .text_size(px(TYPE_DETAIL))
                                .text_color(tokens.text_secondary)
                                .child({
                                    let e = entity.clone();
                                    div()
                                        .id("blitz-zoom-out")
                                        .cursor_pointer()
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded(px(RADIUS_SM))
                                        .hover(|s| s.bg(tokens.hover_bg))
                                        .on_click(move |_, _, cx| {
                                            e.update(cx, |pane, cx| {
                                                pane.zoom = (pane.zoom - 0.1).clamp(0.7, 1.8);
                                                cx.notify();
                                            });
                                        })
                                        .child("-")
                                })
                                .child({
                                    let e = entity.clone();
                                    div()
                                        .id("blitz-zoom-reset")
                                        .cursor_pointer()
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded(px(RADIUS_SM))
                                        .hover(|s| s.bg(tokens.hover_bg))
                                        .on_click(move |_, _, cx| {
                                            e.update(cx, |pane, cx| {
                                                pane.zoom = 1.0;
                                                cx.notify();
                                            });
                                        })
                                        .child(format!("{zoom_pct}%"))
                                })
                                .child({
                                    let e = entity.clone();
                                    div()
                                        .id("blitz-zoom-in")
                                        .cursor_pointer()
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded(px(RADIUS_SM))
                                        .hover(|s| s.bg(tokens.hover_bg))
                                        .on_click(move |_, _, cx| {
                                            e.update(cx, |pane, cx| {
                                                pane.zoom = (pane.zoom + 0.1).clamp(0.7, 1.8);
                                                cx.notify();
                                            });
                                        })
                                        .child("+")
                                }),
                        );

                    let bounds_cell = self.surface_bounds.clone();
                    let width_cell = self.measured_width.clone();
                    let entity_resize = entity.clone();
                    let entity_down = entity.clone();
                    let entity_move = entity.clone();
                    let entity_up = entity.clone();
                    let entity_key = entity.clone();

                    let mut surface_div = div()
                        .id(("blitz-email-surface", self.doc_revision))
                        .w_full()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .on_key_down(move |ev, _, cx| {
                            if (ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform)
                                && ev.keystroke.key.eq_ignore_ascii_case("c")
                            {
                                entity_key.update(cx, |pane, cx| {
                                    pane.copy_selected_text(cx);
                                });
                            } else if ev.keystroke.key.eq_ignore_ascii_case("escape") {
                                entity_key.update(cx, |pane, cx| {
                                    if let Some(blitz) = pane.blitz.as_mut() {
                                        blitz.clear_selection();
                                        cx.notify();
                                    }
                                });
                            }
                        })
                        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
                            entity_down.update(cx, |pane, cx| {
                                if let Some((lx, ly)) = pane.local_coords(ev.position) {
                                    pane.press_origin = Some((lx, ly));
                                    if let Some(blitz) = pane.blitz.as_mut() {
                                        blitz.begin_selection(lx, ly);
                                        cx.notify();
                                    }
                                }
                            });
                        })
                        .on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
                            entity_move.update(cx, |pane, cx| {
                                if let Some((lx, ly)) = pane.local_coords(ev.position) {
                                    let mut changed = false;
                                    if let Some(blitz) = pane.blitz.as_mut() {
                                        if blitz.is_dragging {
                                            if blitz.extend_selection(lx, ly) {
                                                changed = true;
                                            }
                                        } else {
                                            let link = blitz.link_at(lx, ly);
                                            if blitz.hovered_link != link {
                                                blitz.hovered_link = link;
                                                changed = true;
                                            }
                                        }
                                    }
                                    if changed {
                                        cx.notify();
                                    }
                                }
                            });
                        })
                        .on_mouse_up(MouseButton::Left, move |ev: &MouseUpEvent, _, cx| {
                            entity_up.update(cx, |pane, cx| {
                                let origin = pane.press_origin.take();
                                let local = pane.local_coords(ev.position);
                                let mut clicked_link: Option<String> = None;
                                if let Some(blitz) = pane.blitz.as_mut() {
                                    blitz.end_selection();
                                    if let (Some((ox, oy)), Some((lx, ly))) = (origin, local) {
                                        let dist = ((lx - ox).powi(2) + (ly - oy).powi(2)).sqrt();
                                        if dist < 5.0 {
                                            clicked_link = blitz.link_at(lx, ly);
                                        }
                                    }
                                }
                                if let Some(url) = clicked_link {
                                    let clean_url = strip_tracking_params(&url);
                                    open_external_url(&clean_url);
                                }
                                cx.notify();
                            });
                        });

                    if hovered_link.is_some() {
                        surface_div = surface_div.cursor_pointer();
                    }

                    let tiles_column = div()
                        .w_full()
                        .on_children_prepainted(move |children_bounds, _, cx| {
                            if let Some(first) = children_bounds.first() {
                                bounds_cell.set(Some(*first));
                                let w = f32::from(first.size.width);
                                if w >= 280.0 && (w - width_cell.get()).abs() > 8.0 {
                                    width_cell.set(w);
                                    entity_resize.update(cx, |_, cx| cx.notify());
                                }
                            }
                        })
                        .child(div().w_full().flex().flex_col().children(
                            tiles.into_iter().map(|tile| {
                                img(tile.image)
                                    .w(px(tile.css_w))
                                    .h(px(tile.css_h))
                            }),
                        ));

                    let mut wrapper = div()
                        .w_full()
                        .rounded(px(RADIUS_MD))
                        .overflow_hidden()
                        .border_1()
                        .border_color(tokens.border)
                        .bg(if dark_adapt {
                            tokens.surface(SurfaceLayer::Layer2)
                        } else {
                            tokens.surface(SurfaceLayer::Layer1)
                        })
                        .flex()
                        .flex_col()
                        .child(controls_bar)
                        .child(surface_div.child(tiles_column));

                    if let Some(url) = hovered_link {
                        let clean_preview = strip_tracking_params(&url);
                        let short = if clean_preview.len() > 88 {
                            format!("{}…", &clean_preview[..88])
                        } else {
                            clean_preview
                        };
                        wrapper = wrapper.child(
                            div()
                                .w_full()
                                .px(px(SP_12))
                                .py(px(SP_4))
                                .border_t_1()
                                .border_color(tokens.border)
                                .bg(tokens.surface(SurfaceLayer::Layer1))
                                .text_size(px(TYPE_DETAIL))
                                .text_color(tokens.accent)
                                .truncate()
                                .child(short),
                        );
                    }

                    wrapper
                } else {
                    render_selectable_plain_text(
                        &tokens,
                        self.doc_revision,
                        self.prepared_plain_html.clone(),
                    )
                }
            }
            ReaderMode::Clean => div()
                .w_full()
                .p(px(tokens.sp(SP_16)))
                .rounded(px(RADIUS_MD))
                .bg(tokens.surface(SurfaceLayer::Layer2))
                .child(
                    div()
                        .w_full()
                        .max_w(px(tokens.reader_max_w()))
                        .mx_auto()
                        .text_color(tokens.text_primary)
                        .text_size(px(tokens.text(TYPE_BODY)))
                        .child(
                            TextView::markdown(
                                ("email-clean-md", self.doc_revision),
                                self.prepared_markdown.clone(),
                            )
                            .selectable(true)
                            .scrollable(false),
                        ),
                ),
            ReaderMode::Text => render_selectable_plain_text(
                &tokens,
                self.doc_revision,
                self.prepared_plain_html.clone(),
            ),
        }
    }
}

fn render_selectable_plain_text(
    tokens: &S2Tokens,
    revision: u64,
    plain_html: SharedString,
) -> gpui_kit::Div {
    div()
        .w_full()
        .p(px(tokens.sp(SP_16)))
        .rounded(px(RADIUS_MD))
        .bg(tokens.surface(SurfaceLayer::Layer2))
        .child(
            div()
                .w_full()
                .max_w(px(tokens.reader_max_w()))
                .mx_auto()
                .text_color(tokens.text_primary)
                .text_size(px(tokens.text(TYPE_BODY_S)))
                .child(
                    TextView::html(("email-plain-text", revision), plain_html)
                        .selectable(true)
                        .scrollable(false),
                ),
        )
}

/// Convert plain text into clean, safely escaped HTML paragraphs & blockquotes so
/// `ReaderMode::Text` supports native click-drag text selection and `Ctrl+C` copy.
pub fn plain_text_to_selectable_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    let mut in_p = false;
    let mut in_quote = false;

    let close_blocks = |out: &mut String, in_p: &mut bool, in_quote: &mut bool| {
        if *in_p {
            out.push_str("</p>");
            *in_p = false;
        }
        if *in_quote {
            out.push_str("</blockquote>");
            *in_quote = false;
        }
    };

    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            close_blocks(&mut out, &mut in_p, &mut in_quote);
            continue;
        }
        if raw_line.trim_start().starts_with('>') {
            if in_p {
                out.push_str("</p>");
                in_p = false;
            }
            if !in_quote {
                out.push_str("<blockquote>");
                in_quote = true;
            } else {
                out.push_str("<br>");
            }
            let stripped = raw_line.trim_start().trim_start_matches('>').trim_start();
            push_escaped_html(&mut out, stripped);
        } else {
            if in_quote {
                out.push_str("</blockquote>");
                in_quote = false;
            }
            if !in_p {
                out.push_str("<p>");
                in_p = true;
            } else {
                out.push_str("<br>");
            }
            push_escaped_html(&mut out, raw_line);
        }
    }
    close_blocks(&mut out, &mut in_p, &mut in_quote);
    if out.is_empty() {
        "<p>(No message body)</p>".to_owned()
    } else {
        out
    }
}

fn push_escaped_html(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
}

/// Write a sanitized CSP-hardened HTML email preview to a private temp file and open it
/// in the system web browser.
pub fn open_html_in_browser(raw: &str, images_allowed: bool, dark_mode: bool) {
    let doc = wrap_email_html(raw, images_allowed, dark_mode);
    let hash = fnv1a64(doc.as_bytes());
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let path = base.join(format!("megamail-preview-{hash:016x}.html"));
    if megamail_core::config::write_private_file(&path, &doc).is_ok() {
        let url = format!("file://{}", path.display());
        open_external_url(&url);
    }
}

/// Prepare raw email HTML for crisp native GPU `TextView::html` rendering:
/// - Strips `<head>`, `<style>`, `<script>`, `<iframe>`, `<object>`, `<embed>`, `<noscript>`,
///   HTML comments, and hidden preheader blocks (`display:none` / `opacity:0` / `max-height:0`).
/// - Unwraps email layout table tags (`<table>`, `<tbody>`, `<thead>`, `<tfoot>`, `<tr>`, `<td>`,
///   `<th>`) into semantic `<div>` containers so transactional/marketing emails render cleanly
///   without nested table grid borders.
/// - Drops 1×1 tracking pixels and strips all `<img>` tags when `!images_allowed`.
/// - Strips `on*` event attributes and neutralizes `javascript:` / `vbscript:` URLs.
pub fn prepare_native_html(raw: &str, images_allowed: bool) -> String {
    let mut cleaned = sanitize_email_html(raw);
    for tag in ["head", "style", "title", "meta", "link", "svg"] {
        cleaned = strip_paired_tag(&cleaned, tag);
    }
    cleaned = strip_html_comments(&cleaned);
    cleaned = strip_hidden_preheaders(&cleaned);
    cleaned = rewrite_email_tags_for_native(&cleaned, images_allowed);
    cleaned
}

/// Wrap incoming email HTML with a strict CSP and Spectrum 2 responsive stylesheet
/// (used for "Open in Browser" export).
pub fn wrap_email_html(raw: &str, images_allowed: bool, dark_mode: bool) -> String {
    let cleaned = sanitize_email_html(raw);
    let img_src = if images_allowed {
        "data: cid: https: http:"
    } else {
        "data: cid:"
    };
    let csp = format!(
        "default-src 'none'; style-src 'unsafe-inline'; img-src {img_src}; font-src data:;"
    );

    let lower = cleaned.to_ascii_lowercase();
    let has_authored_layout = lower.contains("<table")
        || lower.contains("bgcolor")
        || lower.contains("background-color")
        || lower.contains("background:")
        || lower.contains("<style");
    let effective_dark = dark_mode && !has_authored_layout;

    let (bg, card_bg, fg, muted, border, link, thumb, scheme) = if effective_dark {
        (
            "#242424", "#2C2C2C", "#EBEBEB", "#9A9A9A", "#393939", "#4F92FF", "#494949", "dark",
        )
    } else {
        (
            "#FFFFFF", "#F8F8F8", "#1D1D1F", "#636363", "#E1E1E1", "#1473E6", "#C6C6C6", "light",
        )
    };

    format!(
        "<!doctype html><html><head>\
         <meta charset=\"utf-8\">\
         <meta name=\"color-scheme\" content=\"{scheme}\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"{csp}\">\
         <style>\
         :root {{ color-scheme: {scheme}; }}\
         * {{ box-sizing: border-box; }}\
         html, body {{ margin: 0; padding: 16px 20px; background: {bg}; color: {fg}; \
           font-family: -apple-system, BlinkMacSystemFont, 'Inter', 'Segoe UI', system-ui, sans-serif; \
           font-size: 14px; line-height: 1.58; word-break: break-word; overflow-wrap: anywhere; \
           -webkit-font-smoothing: antialiased; }}\
         body > * {{ max-width: 100%; }}\
         p {{ margin: 0 0 10px 0; }}\
         h1, h2, h3, h4 {{ margin: 16px 0 8px 0; line-height: 1.3; font-weight: 600; }}\
         img {{ max-width: 100%; height: auto; border-radius: 6px; }}\
         a {{ color: {link}; text-decoration: none; }}\
         a:hover {{ text-decoration: underline; }}\
         blockquote {{ margin: 12px 0; padding: 6px 14px; border-left: 3px solid {border}; \
           background: {card_bg}; border-radius: 0 6px 6px 0; color: {muted}; }}\
         pre, code {{ font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 12.5px; }}\
         code {{ padding: 1px 5px; border-radius: 4px; background: {card_bg}; }}\
         pre {{ padding: 12px 14px; border-radius: 8px; overflow-x: auto; background: {card_bg}; border: 1px solid {border}; }}\
         pre code {{ padding: 0; background: transparent; }}\
         table {{ max-width: 100%; border-collapse: collapse; }}\
         hr {{ border: 0; border-top: 1px solid {border}; margin: 16px 0; }}\
         ::-webkit-scrollbar {{ width: 8px; height: 8px; }}\
         ::-webkit-scrollbar-track {{ background: transparent; }}\
         ::-webkit-scrollbar-thumb {{ background: {thumb}; border-radius: 4px; }}\
         </style></head><body>{cleaned}</body></html>"
    )
}

/// Strip dangerous active elements (`<script>`, `<iframe>`, `<object>`, `<embed>`, `<base>`),
/// inline `on*` event attributes, and `javascript:` / `vbscript:` URLs before rendering HTML.
pub fn sanitize_email_html(raw: &str) -> String {
    let mut out = raw.to_owned();
    for tag in ["script", "iframe", "object", "embed", "noscript"] {
        out = strip_paired_tag(&out, tag);
    }
    for tag in ["base", "iframe", "embed", "object"] {
        out = strip_single_tag(&out, tag);
    }
    sanitize_tag_attributes(&out)
}

fn strip_html_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;
    while let Some(rel) = input[pos..].find("<!--") {
        let start = pos + rel;
        out.push_str(&input[pos..start]);
        if let Some(end_rel) = input[start + 4..].find("-->") {
            pos = start + 4 + end_rel + 3;
        } else {
            return out;
        }
    }
    out.push_str(&input[pos..]);
    out
}

fn is_hidden_style(tag_lower: &str) -> bool {
    let compact: String = tag_lower.chars().filter(|c| !c.is_whitespace()).collect();
    compact.contains("display:none")
        || compact.contains("opacity:0;")
        || compact.contains("opacity:0\"")
        || compact.contains("opacity:0'")
        || compact.contains("max-height:0")
        || compact.contains("mso-hide:all")
        || compact.contains("visibility:hidden")
}

/// Drop hidden email preheader `<div>`/`<span>`/`<p>` blocks so invisible preview text
/// doesn't leak into the top of the email reader.
fn strip_hidden_preheaders(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        let Some(rel_lt) = input[i..].find('<') else {
            out.push_str(&input[i..]);
            break;
        };
        let lt = i + rel_lt;
        out.push_str(&input[i..lt]);

        let Some(rel_gt) = input[lt..].find('>') else {
            out.push_str(&input[lt..]);
            break;
        };
        let gt = lt + rel_gt;
        let tag_raw = &input[lt + 1..gt];
        let tag_lower = tag_raw.to_ascii_lowercase();
        let tag_name = tag_lower
            .trim_start()
            .split(|c: char| c.is_ascii_whitespace() || c == '/')
            .next()
            .unwrap_or("");

        if matches!(tag_name, "div" | "span" | "p") && is_hidden_style(&tag_lower) {
            let close_pat = format!("</{tag_name}");
            let rest_lower = input[gt + 1..].to_ascii_lowercase();
            if let Some(close_rel) = rest_lower.find(&close_pat) {
                let close_start = gt + 1 + close_rel;
                if let Some(close_gt_rel) = input[close_start..].find('>') {
                    i = close_start + close_gt_rel + 1;
                    continue;
                }
            }
            i = gt + 1;
            continue;
        }

        out.push_str(&input[lt..=gt]);
        i = gt + 1;
    }
    out
}

fn is_tracking_pixel_img(tag_lower: &str) -> bool {
    let compact: String = tag_lower.chars().filter(|c| !c.is_whitespace()).collect();
    compact.contains("width=\"1\"")
        || compact.contains("width='1'")
        || compact.contains("height=\"1\"")
        || compact.contains("height='1'")
        || compact.contains("width:1px")
        || compact.contains("height:1px")
        || compact.contains("width=\"0\"")
        || compact.contains("height=\"0\"")
        || is_hidden_style(tag_lower)
}

/// Unwrap HTML email layout tables into clean `<div>` blocks and enforce image trust
/// + tracking-pixel removal for native GPUI `TextView::html`.
fn rewrite_email_tags_for_native(input: &str, images_allowed: bool) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        let Some(rel_lt) = input[i..].find('<') else {
            out.push_str(&input[i..]);
            break;
        };
        let lt = i + rel_lt;
        out.push_str(&input[i..lt]);

        let Some(rel_gt) = input[lt..].find('>') else {
            out.push_str(&input[lt..]);
            break;
        };
        let gt = lt + rel_gt;
        let inner = input[lt + 1..gt].trim();

        if inner.starts_with('!') || inner.starts_with('?') {
            i = gt + 1;
            continue;
        }

        let is_closing = inner.starts_with('/');
        let name_part = if is_closing {
            inner[1..].trim_start()
        } else {
            inner
        };
        let tag_name = name_part
            .split(|c: char| c.is_ascii_whitespace() || c == '/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();

        match tag_name.as_str() {
            "table" | "tbody" | "thead" | "tfoot" | "tr" | "td" | "th" => {
                // Convert email layout table cells into stacked `<div>` blocks so
                // transactional/marketing layouts read cleanly without table grid boxes
                // or run-together cells.
                if matches!(tag_name.as_str(), "td" | "th" | "tr") {
                    out.push_str(if is_closing { "</div>" } else { "<div>" });
                }
            }
            "img" => {
                let lower = inner.to_ascii_lowercase();
                if images_allowed && !is_tracking_pixel_img(&lower) {
                    out.push_str(&input[lt..=gt]);
                }
            }
            _ => {
                out.push_str(&input[lt..=gt]);
            }
        }

        i = gt + 1;
    }

    out
}

fn is_event_handler_attr(name_lower: &str) -> bool {
    name_lower.len() > 2
        && name_lower.starts_with("on")
        && name_lower[2..].bytes().all(|b| b.is_ascii_alphabetic())
}

fn is_url_attr(name_lower: &str) -> bool {
    matches!(
        name_lower,
        "href" | "src" | "action" | "formaction" | "xlink:href"
    )
}

fn is_dangerous_url(value: &str) -> bool {
    let normalized: String = value
        .chars()
        .filter(|&c| !(c.is_ascii() && (c as u32) <= 0x20))
        .map(|c| c.to_ascii_lowercase())
        .collect();
    normalized.starts_with("javascript:")
        || normalized.starts_with("vbscript:")
        || normalized.starts_with("data:text/html")
}

/// Rewrite opening HTML tags to strip inline `on[a-z]+\s*=` event attributes and neutralize
/// `javascript:` / `vbscript:` URLs in `href`/`src` attributes without touching prose text.
fn sanitize_tag_attributes(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        let Some(rel_lt) = input[i..].find('<') else {
            out.push_str(&input[i..]);
            break;
        };
        let lt = i + rel_lt;
        out.push_str(&input[i..lt]);
        i = lt;

        if input[i..].starts_with("<!--") {
            if let Some(end_rel) = input[i + 4..].find("-->") {
                let end = i + 4 + end_rel + 3;
                out.push_str(&input[i..end]);
                i = end;
            } else {
                out.push_str(&input[i..]);
                break;
            }
            continue;
        }

        if i + 1 >= len || matches!(bytes[i + 1], b'/' | b'!' | b'?') {
            if let Some(gt_rel) = input[i..].find('>') {
                let end = i + gt_rel + 1;
                out.push_str(&input[i..end]);
                i = end;
            } else {
                out.push_str(&input[i..]);
                break;
            }
            continue;
        }

        if !bytes[i + 1].is_ascii_alphabetic() {
            out.push('<');
            i += 1;
            continue;
        }

        let mut j = i + 1;
        let mut quote: Option<u8> = None;
        while j < len {
            let b = bytes[j];
            match quote {
                Some(q) if b == q => quote = None,
                None if b == b'"' || b == b'\'' => quote = Some(b),
                None if b == b'>' => break,
                _ => {}
            }
            j += 1;
        }
        if j >= len {
            out.push_str(&input[i..]);
            break;
        }

        let tag_inner = &input[i + 1..j];
        out.push('<');
        out.push_str(&clean_opening_tag_inner(tag_inner));
        out.push('>');
        i = j + 1;
    }

    out
}

fn clean_opening_tag_inner(inner: &str) -> String {
    let bytes = inner.as_bytes();
    let len = bytes.len();
    let mut pos = 0;

    while pos < len && !bytes[pos].is_ascii_whitespace() && bytes[pos] != b'/' {
        pos += 1;
    }
    let mut out = String::with_capacity(inner.len());
    out.push_str(&inner[..pos]);

    while pos < len {
        let ws_start = pos;
        while pos < len && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= len {
            break;
        }
        if bytes[pos] == b'/' {
            out.push_str(&inner[ws_start..]);
            break;
        }

        let name_start = pos;
        while pos < len
            && !bytes[pos].is_ascii_whitespace()
            && bytes[pos] != b'='
            && bytes[pos] != b'/'
        {
            pos += 1;
        }
        let attr_name = &inner[name_start..pos];
        let attr_lower = attr_name.to_ascii_lowercase();

        let after_name = pos;
        while pos < len && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }

        let (has_val, raw_val, quote_char) = if pos < len && bytes[pos] == b'=' {
            pos += 1;
            while pos < len && bytes[pos].is_ascii_whitespace() {
                pos += 1;
            }
            if pos < len && (bytes[pos] == b'"' || bytes[pos] == b'\'') {
                let q = bytes[pos];
                pos += 1;
                let v_start = pos;
                while pos < len && bytes[pos] != q {
                    pos += 1;
                }
                let val = &inner[v_start..pos];
                if pos < len {
                    pos += 1;
                }
                (true, val, Some(q as char))
            } else {
                let v_start = pos;
                while pos < len && !bytes[pos].is_ascii_whitespace() {
                    pos += 1;
                }
                (true, &inner[v_start..pos], None)
            }
        } else {
            pos = after_name;
            (false, "", None)
        };

        if is_event_handler_attr(&attr_lower) {
            continue;
        }

        out.push(' ');
        out.push_str(attr_name);
        if has_val {
            out.push('=');
            if is_url_attr(&attr_lower) && is_dangerous_url(raw_val) {
                out.push_str("\"#\"");
            } else if let Some(q) = quote_char {
                out.push(q);
                out.push_str(raw_val);
                out.push(q);
            } else {
                out.push_str(raw_val);
            }
        }
    }

    out
}

fn strip_paired_tag(input: &str, tag: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let open = format!("<{tag}");
    let close = format!("</{tag}");
    let mut result = String::with_capacity(input.len());
    let mut pos = 0;

    while let Some(start_rel) = lower[pos..].find(&open) {
        let start = pos + start_rel;
        let after = start + open.len();
        if after < lower.len()
            && !matches!(
                lower.as_bytes()[after],
                b'>' | b' ' | b'\t' | b'\n' | b'\r' | b'/'
            )
        {
            result.push_str(&input[pos..after]);
            pos = after;
            continue;
        }
        result.push_str(&input[pos..start]);
        if let Some(end_rel) = lower[start..].find(&close) {
            let close_start = start + end_rel;
            if let Some(gt_rel) = lower[close_start..].find('>') {
                pos = close_start + gt_rel + 1;
            } else {
                return result;
            }
        } else if let Some(gt_rel) = lower[start..].find('>') {
            pos = start + gt_rel + 1;
        } else {
            return result;
        }
    }
    result.push_str(&input[pos..]);
    result
}

fn strip_single_tag(input: &str, tag: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let open = format!("<{tag}");
    let mut result = String::with_capacity(input.len());
    let mut pos = 0;

    while let Some(start_rel) = lower[pos..].find(&open) {
        let start = pos + start_rel;
        result.push_str(&input[pos..start]);
        if let Some(gt_rel) = lower[start..].find('>') {
            pos = start + gt_rel + 1;
        } else {
            return result;
        }
    }
    result.push_str(&input[pos..]);
    result
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_removes_scripts_and_iframes() {
        let dirty = "<p>Hello</p><script>alert(1)</script><iframe src=\"x\"></iframe><p>World</p>";
        let clean = sanitize_email_html(dirty);
        assert_eq!(clean, "<p>Hello</p><p>World</p>");
    }

    #[test]
    fn sanitize_strips_event_handlers_and_javascript_urls() {
        let dirty = concat!(
            "<img src=\"x\" onerror=\"alert(1)\" alt=\"pic\">",
            "<div ONCLICK = 'evil()' onload=bad()>Hi</div>",
            "<a href=\"javascript:alert(2)\">Click</a>",
            "<a href=\"  VbScRiPt:msgbox(1)\">VB</a>",
            "<img src=\"java\tscript:alert(3)\" />",
            "<a href=\"https://example.com/café\">Safe</a>",
        );
        let clean = sanitize_email_html(dirty);
        let lower = clean.to_ascii_lowercase();
        assert!(!lower.contains("onerror="), "clean was: {clean}");
        assert!(!lower.contains("onclick"), "clean was: {clean}");
        assert!(!lower.contains("onload"), "clean was: {clean}");
        assert!(!lower.contains("javascript:"), "clean was: {clean}");
        assert!(!lower.contains("vbscript:"), "clean was: {clean}");
        assert!(clean.contains("alt=\"pic\""), "clean was: {clean}");
        assert!(
            clean.contains("<a href=\"https://example.com/café\">Safe</a>"),
            "clean was: {clean}"
        );
        assert!(clean.contains("<a href=\"#\">Click</a>"), "clean was: {clean}");
    }

    #[test]
    fn wrap_html_enforces_image_csp() {
        let blocked = wrap_email_html("<p>Hi</p>", false, false);
        assert!(blocked.contains("img-src data: cid:;"));
        let allowed = wrap_email_html("<p>Hi</p>", true, true);
        assert!(allowed.contains("img-src data: cid: https: http:;"));
        assert!(allowed.contains("color-scheme: dark"));
        let branded =
            wrap_email_html("<table bgcolor=\"#ffffff\"><tr><td>Hi</td></tr></table>", true, true);
        assert!(branded.contains("color-scheme: light"));
    }

    #[test]
    fn prepare_native_html_unwraps_layout_tables_and_respects_image_trust() {
        let html = concat!(
            "<head><style>.a{color:red}</style></head>",
            "<div style=\"display:none\">Secret preheader</div>",
            "<table><tr><td><h1>Hello</h1><img src=\"https://x/logo.png\" width=\"120\">",
            "<img src=\"https://x/px.gif\" width=\"1\" height=\"1\"></td></tr></table>",
        );
        let allowed = prepare_native_html(html, true);
        assert!(!allowed.contains("<style"));
        assert!(!allowed.contains("Secret preheader"));
        assert!(!allowed.contains("<table"));
        assert!(allowed.contains("<h1>Hello</h1>"));
        assert!(allowed.contains("logo.png"));
        assert!(!allowed.contains("px.gif"));

        let blocked = prepare_native_html(html, false);
        assert!(!blocked.contains("logo.png"));
        assert!(blocked.contains("<h1>Hello</h1>"));
    }

    #[test]
    fn html_pane_prefers_clean_markdown_when_present() {
        let (tx, _rx) = unbounded();
        let mut pane = HtmlPane {
            html_raw: None,
            text_body: "plain fallback".to_owned(),
            clean_markdown: String::new(),
            mode: ReaderMode::Original,
            images_allowed: true,
            prefs: UserPrefs::default(),
            blitz: None,
            auto_dark_enabled: true,
            zoom: 1.0,
            measured_width: Rc::new(Cell::new(720.0)),
            surface_bounds: Rc::new(Cell::new(None)),
            net_wakeup_tx: tx,
            _net_wakeup_task: None,
            press_origin: None,
            prepared_html: SharedString::default(),
            prepared_markdown: SharedString::default(),
            prepared_plain_html: SharedString::default(),
            doc_revision: 0,
        };
        assert_eq!(pane.effective_clean_markdown(), "plain fallback");

        pane.clean_markdown = "# Crisp Heading\n\nClean body".to_owned();
        assert_eq!(
            pane.effective_clean_markdown(),
            "# Crisp Heading\n\nClean body"
        );
    }
}
