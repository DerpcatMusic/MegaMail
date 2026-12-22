//! Shared inline forms for editing [`EmailSignature`] and [`QuickSnippet`] records
//! across both [`ComposerView`](super::composer::ComposerView) and
//! [`SettingsModal`](super::settings_modal::SettingsModal).

use std::rc::Rc;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Div, Entity, InteractiveElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, img, px,
};

use crate::store::{ComposeFont, EmailSignature, QuickSnippet, SignatureStyle, TextAlign};
use crate::ui::atoms::{action_btn, input_shell, row_bond, row_peer};
use crate::ui::tokens::{
    ButtonTone, RADIUS_MD, RADIUS_PILL, S2Tokens, SP_4, SP_6, SP_8, SP_12, SurfaceLayer,
    TYPE_DETAIL, ThemeMode, WEIGHT_MEDIUM, parse_css_color,
};
use crate::views::blitz_pane::render_static_preview_tiles;

/// Curated email-safe brand accent swatches shared by Signature Studio & Settings.
pub const SIG_ACCENT_HEXES: [&str; 6] = [
    "#4F46E5", // Superhuman Indigo
    "#1473E6", // Spectrum Blue
    "#0F766E", // Paper Teal
    "#0369A1", // Midnight Sky
    "#C2410C", // Warm Vermilion
    "#18181B", // Obsidian Ink
];

/// Generate a monotonic Unix-timestamp identifier with a domain prefix (`sig-` / `tpl-`).
pub fn make_timestamp_id(prefix: &str) -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(1);
    format!("{prefix}-{secs}")
}

/// Build a compact single-line summary for a saved [`EmailSignature`] card.
pub fn signature_subtitle(sig: &EmailSignature) -> String {
    if !sig.full_name.trim().is_empty() {
        let mut parts = vec![sig.full_name.trim().to_owned()];
        for field in [&sig.role, &sig.company, &sig.website] {
            let trimmed = field.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_owned());
            }
        }
        parts.join(" · ")
    } else {
        sig.to_plain_text().replace('\n', " · ")
    }
}

/// Render a real pixel-accurate Blitz HTML/CSS preview of an [`EmailSignature`]
/// (including embedded PNG/SVG logos, brand colors, tables, and borders) inside a
/// clean paper-light or auto-dark card. Uses the global Blitz LRU cache (`< 0.05ms` hit).
pub fn render_live_signature_surface(
    sig: &EmailSignature,
    tokens: &S2Tokens,
    css_width: f32,
    scale: f32,
    dark_preview: bool,
    max_height_px: f32,
) -> Div {
    let raw_html = sig.to_html();
    let wrapped = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><style>\
         html, body {{ margin: 0; padding: 10px 14px; background: #FFFFFF; color: #18181B; \
           font-family: -apple-system, BlinkMacSystemFont, 'Inter', 'Segoe UI', system-ui, sans-serif; \
           font-size: 13.5px; line-height: 1.45; }}\
         body > div:first-child {{ margin-top: 0 !important; }}\
         img {{ max-width: 100%; height: auto; }}\
         </style></head><body>{raw_html}</body></html>"
    );
    let tiles = render_static_preview_tiles(
        &wrapped,
        css_width.clamp(320.0, 760.0),
        scale.clamp(1.0, 2.5),
        dark_preview,
        tokens.blitz_theme(),
    );

    let paper_bg = if dark_preview {
        tokens.surface(SurfaceLayer::Layer2)
    } else {
        S2Tokens::for_mode(ThemeMode::Light).surface(SurfaceLayer::Layer2)
    };

    let mut tile_col = div().w_full().flex().flex_col();
    for tile in tiles {
        let w = tile.css_w;
        let h = tile.css_h;
        tile_col = tile_col.child(
            img(tile.image)
                .w(px(w))
                .h(px(h))
                .max_w_full()
                .flex_shrink_0(),
        );
    }

    div()
        .w_full()
        .max_h(px(max_height_px))
        .overflow_hidden()
        .rounded(px(RADIUS_MD))
        .bg(paper_bg)
        .border_1()
        .border_color(tokens.border)
        .child(tile_col)
}

/// Shared form controller for creating and editing structured or custom HTML signatures.
pub struct SignatureForm {
    pub sig_edit_id: Option<String>,
    pub style: SignatureStyle,
    pub accent_hex: String,
    pub preview_dark: bool,
    pub show_html_code: bool,
    name: Entity<InputState>,
    full_name: Entity<InputState>,
    role: Entity<InputState>,
    company: Entity<InputState>,
    website: Entity<InputState>,
    tagline: Entity<InputState>,
    raw_html: Entity<TextareaState>,
}

impl SignatureForm {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Signature name"));
        let full_name = cx.new(|cx| InputState::new(window, cx).placeholder("Full name"));
        let role = cx.new(|cx| InputState::new(window, cx).placeholder("Role / title"));
        let company = cx.new(|cx| InputState::new(window, cx).placeholder("Company / Studio"));
        let website = cx.new(|cx| InputState::new(window, cx).placeholder("website.com"));
        let tagline = cx.new(|cx| InputState::new(window, cx).placeholder("Optional tagline"));
        let raw_html = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("<table>...</table> — paste full HTML/CSS footer with logos")
        });

        Self {
            sig_edit_id: None,
            style: SignatureStyle::AccentBar,
            accent_hex: SIG_ACCENT_HEXES[0].to_owned(),
            preview_dark: false,
            show_html_code: false,
            name,
            full_name,
            role,
            company,
            website,
            tagline,
            raw_html,
        }
    }

    /// Populate all fields from an existing [`EmailSignature`].
    pub fn load(&mut self, sig: &EmailSignature, window: &mut Window, cx: &mut App) {
        self.sig_edit_id = Some(sig.id.clone());
        self.style = sig.style;
        self.show_html_code = sig.style == SignatureStyle::CustomHtml;
        self.accent_hex = sig.accent_hex.clone();
        let (n, f, r, c, w, t, h) = (
            sig.name.clone(),
            sig.full_name.clone(),
            sig.role.clone(),
            sig.company.clone(),
            sig.website.clone(),
            sig.tagline.clone(),
            sig.raw_html.clone(),
        );
        self.name.update(cx, |i, cx| i.set_value(n, window, cx));
        self.full_name
            .update(cx, |i, cx| i.set_value(f, window, cx));
        self.role.update(cx, |i, cx| i.set_value(r, window, cx));
        self.company.update(cx, |i, cx| i.set_value(c, window, cx));
        self.website.update(cx, |i, cx| i.set_value(w, window, cx));
        self.tagline.update(cx, |i, cx| i.set_value(t, window, cx));
        self.raw_html.update(cx, |i, cx| i.set_value(h, window, cx));
    }

    /// Seed the form with a brand-new timestamped [`EmailSignature`].
    pub fn start_new(&mut self, window: &mut Window, cx: &mut App) {
        let fresh = EmailSignature {
            id: make_timestamp_id("sig"),
            name: "New Signature".into(),
            ..EmailSignature::default()
        };
        self.load(&fresh, window, cx);
    }

    /// Materialize the current form values into an [`EmailSignature`].
    pub fn to_signature(&self, cx: &App) -> EmailSignature {
        let name = self.name.read(cx).value().trim().to_owned();
        EmailSignature {
            id: self
                .sig_edit_id
                .clone()
                .unwrap_or_else(|| make_timestamp_id("sig")),
            name: if name.is_empty() {
                "Custom Signature".into()
            } else {
                name
            },
            style: self.style,
            full_name: self.full_name.read(cx).value().to_string(),
            role: self.role.read(cx).value().to_string(),
            company: self.company.read(cx).value().to_string(),
            website: self.website.read(cx).value().to_string(),
            tagline: self.tagline.read(cx).value().to_string(),
            accent_hex: self.accent_hex.clone(),
            raw_html: self.raw_html.read(cx).value().to_string(),
        }
    }

    /// Render the segmented [`SignatureStyle`] selector buttons.
    pub fn render_style_picker(
        &self,
        id_prefix: &'static str,
        tokens: &S2Tokens,
        on_pick: impl Fn(SignatureStyle, &mut App) + 'static,
    ) -> Div {
        let cb = Rc::new(on_pick);
        let mut row = row_bond(tokens);
        for st in SignatureStyle::ALL {
            let cb_st = cb.clone();
            row = row.child(action_btn(
                (id_prefix, st as usize),
                tokens,
                ButtonTone::Secondary,
                None,
                Some(st.label()),
                None,
                self.style == st,
                move |_, cx| cb_st(st, cx),
            ));
        }
        row
    }

    /// Render the accent color swatch picker row.
    pub fn render_accent_picker(
        &self,
        id_prefix: &'static str,
        tokens: &S2Tokens,
        on_pick: impl Fn(String, &mut App) + 'static,
    ) -> Div {
        let cb = Rc::new(on_pick);
        let mut swatches = row_bond(tokens);
        for (idx, hex_str) in SIG_ACCENT_HEXES.iter().enumerate() {
            let swatch = parse_css_color(hex_str).unwrap_or(tokens.accent);
            let active = self.accent_hex.eq_ignore_ascii_case(hex_str);
            let cb_col = cb.clone();
            let hex_owned = (*hex_str).to_owned();
            swatches = swatches.child(
                div()
                    .id((id_prefix, idx))
                    .w(px(20.0))
                    .h(px(20.0))
                    .rounded(px(RADIUS_PILL))
                    .bg(swatch)
                    .border_2()
                    .border_color(if active {
                        tokens.text_primary
                    } else {
                        tokens.border
                    })
                    .cursor_pointer()
                    .on_click(move |_, _, cx| cb_col(hex_owned.clone(), cx)),
            );
        }
        row_peer(tokens)
            .child(
                div()
                    .text_size(px(tokens.text(TYPE_DETAIL)))
                    .text_color(tokens.text_muted)
                    .child("Accent:"),
            )
            .child(swatches)
    }

    /// Render live Blitz visual preview card (with Light/Dark + Show HTML code toggles)
    /// directly ABOVE structured fields & HTML/CSS source editor.
    #[allow(clippy::too_many_arguments)]
    pub fn render_live_studio(
        &self,
        id_prefix: &'static str,
        tokens: &S2Tokens,
        window: &Window,
        cx: &App,
        preview_width: f32,
        html_editor_h: f32,
        on_toggle_dark: impl Fn(&mut App) + 'static,
        on_toggle_code: impl Fn(&mut App) + 'static,
    ) -> Div {
        let live_sig = self.to_signature(cx);
        let scale = window.scale_factor();
        let dark = self.preview_dark;
        let show_code = self.show_html_code || self.style == SignatureStyle::CustomHtml;

        let preview_header = div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(SP_8))
            .child(
                div()
                    .text_size(px(tokens.text(TYPE_DETAIL)))
                    .font_weight(WEIGHT_MEDIUM)
                    .text_color(tokens.text_secondary)
                    .child("LIVE EMAIL PREVIEW"),
            )
            .child(
                row_bond(tokens)
                    .child(action_btn(
                        (id_prefix, 100usize),
                        tokens,
                        ButtonTone::Quiet,
                        None,
                        Some(if dark { "Dark Paper" } else { "Light Paper" }),
                        Some("Preview how signature looks on light vs dark email clients"),
                        dark,
                        move |_, cx| on_toggle_dark(cx),
                    ))
                    .child(action_btn(
                        (id_prefix, 101usize),
                        tokens,
                        ButtonTone::Quiet,
                        None,
                        Some(if show_code { "Hide HTML" } else { "HTML Code" }),
                        Some("Show or edit raw HTML/CSS signature code"),
                        show_code,
                        move |_, cx| on_toggle_code(cx),
                    )),
            );

        let preview_card =
            render_live_signature_surface(&live_sig, tokens, preview_width, scale, dark, 240.0);

        let mut col = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(SP_8))
            .child(
                div()
                    .w_full()
                    .p(px(SP_8))
                    .rounded(px(RADIUS_MD))
                    .bg(tokens.surface(SurfaceLayer::Layer1))
                    .border_1()
                    .border_color(tokens.border)
                    .flex()
                    .flex_col()
                    .gap(px(SP_6))
                    .child(preview_header)
                    .child(preview_card),
            )
            .child(self.render_fields(tokens, html_editor_h));

        if show_code && self.style != SignatureStyle::CustomHtml {
            let generated = live_sig.to_html();
            col = col.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(SP_4))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(tokens.text(TYPE_DETAIL)))
                                    .text_color(tokens.text_muted)
                                    .child(
                                        "Generated HTML/CSS (switch style to Custom HTML to hand-edit):",
                                    ),
                            )
                            .child(
                                Clipboard::new("sig-copy-generated-html")
                                    .xsmall()
                                    .value(generated.clone())
                                    .tooltip("Copy generated HTML"),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .max_h(px(120.0))
                            .overflow_hidden()
                            .px(px(SP_12))
                            .py(px(SP_8))
                            .rounded(px(RADIUS_MD))
                            .bg(tokens.surface(SurfaceLayer::Layer1))
                            .border_1()
                            .border_color(tokens.border)
                            .text_size(px(11.0))
                            .text_color(tokens.text_secondary)
                            .child(generated),
                    ),
            );
        }

        col
    }

    /// Render all structured fields plus the conditional `CustomHtml` source editor.
    pub fn render_fields(&self, tokens: &S2Tokens, html_editor_h: f32) -> Div {
        let inputs = [
            &self.name,
            &self.full_name,
            &self.role,
            &self.company,
            &self.website,
            &self.tagline,
        ];
        let mut grid = div().w_full().flex().flex_row().flex_wrap().gap(px(SP_6));
        for input in inputs {
            grid = grid.child(input_shell(
                tokens,
                Input::new(input).appearance(false).bordered(false),
            ));
        }

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(SP_6))
            .child(grid)
            .when(self.style == SignatureStyle::CustomHtml, |el| {
                el.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(SP_4))
                        .child(
                            div()
                                .text_size(px(tokens.text(TYPE_DETAIL)))
                                .text_color(tokens.text_muted)
                                .child("Custom HTML/CSS Footer Source (supports inline CSS, tables, images & data-URI logos):"),
                        )
                        .child(
                            input_shell(
                                tokens,
                                Textarea::new(&self.raw_html)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(px(html_editor_h)),
                            )
                            .w_full()
                            .min_w_0()
                            .p_0(),
                        ),
                )
            })
    }
}

/// Shared form controller for creating and editing reusable [`QuickSnippet`] templates.
pub struct TemplateForm {
    pub tpl_edit_id: Option<String>,
    pub align: TextAlign,
    pub font: ComposeFont,
    pub font_size_px: u16,
    pub text_color_hex: Option<String>,
    name: Entity<InputState>,
    subject: Entity<InputState>,
    body: Entity<TextareaState>,
}

impl TemplateForm {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Template name"));
        let subject =
            cx.new(|cx| InputState::new(window, cx).placeholder("Default subject (optional)"));
        let body = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(
                "Write reusable Markdown, :::center / :::card blocks, or full HTML/CSS…",
            )
        });

        Self {
            tpl_edit_id: None,
            align: TextAlign::Left,
            font: ComposeFont::Sans,
            font_size_px: 15,
            text_color_hex: None,
            name,
            subject,
            body,
        }
    }

    /// Populate all fields from an existing [`QuickSnippet`].
    pub fn load(&mut self, tpl: &QuickSnippet, window: &mut Window, cx: &mut App) {
        self.tpl_edit_id = Some(tpl.id.clone());
        self.align = tpl.align;
        self.font = tpl.font;
        self.font_size_px = tpl.font_size_px;
        self.text_color_hex = tpl.text_color_hex.clone();
        let (n, s, b) = (tpl.name.clone(), tpl.subject.clone(), tpl.body.clone());
        self.name.update(cx, |i, cx| i.set_value(n, window, cx));
        self.subject.update(cx, |i, cx| i.set_value(s, window, cx));
        self.body.update(cx, |i, cx| i.set_value(b, window, cx));
    }

    /// Seed the form with a brand-new timestamped [`QuickSnippet`].
    pub fn start_new(&mut self, window: &mut Window, cx: &mut App) {
        let fresh = QuickSnippet {
            id: make_timestamp_id("tpl"),
            name: "New Template".into(),
            ..QuickSnippet::default()
        };
        self.load(&fresh, window, cx);
    }

    /// Materialize the current form values into a [`QuickSnippet`].
    pub fn to_snippet(&self, cx: &App) -> QuickSnippet {
        let name = self.name.read(cx).value().trim().to_owned();
        QuickSnippet {
            id: self
                .tpl_edit_id
                .clone()
                .unwrap_or_else(|| make_timestamp_id("tpl")),
            name: if name.is_empty() {
                "Reusable Body".into()
            } else {
                name
            },
            subject: self.subject.read(cx).value().to_string(),
            body: self.body.read(cx).value().to_string(),
            align: self.align,
            font: self.font,
            font_size_px: self.font_size_px,
            text_color_hex: self.text_color_hex.clone(),
        }
    }

    /// Render the alignment and font segmented selectors.
    pub fn render_style_controls(
        &self,
        id_prefix: &'static str,
        tokens: &S2Tokens,
        on_align: impl Fn(TextAlign, &mut App) + 'static,
        on_font: impl Fn(ComposeFont, &mut App) + 'static,
    ) -> Div {
        let cb_al = Rc::new(on_align);
        let mut align_row = row_bond(tokens);
        for al in TextAlign::ALL {
            let cb = cb_al.clone();
            align_row = align_row.child(action_btn(
                (id_prefix, al as usize),
                tokens,
                ButtonTone::Secondary,
                None,
                Some(al.short()),
                Some(al.label()),
                self.align == al,
                move |_, cx| cb(al, cx),
            ));
        }

        let cb_fn = Rc::new(on_font);
        let mut font_row = row_bond(tokens);
        for fnt in [ComposeFont::Sans, ComposeFont::Serif, ComposeFont::Mono] {
            let cb = cb_fn.clone();
            font_row = font_row.child(action_btn(
                (id_prefix, 16 + fnt as usize),
                tokens,
                ButtonTone::Secondary,
                None,
                Some(fnt.label()),
                None,
                self.font == fnt,
                move |_, cx| cb(fnt, cx),
            ));
        }

        row_bond(tokens).child(align_row).child(font_row)
    }

    /// Render the template name, optional default subject, and body textarea fields.
    pub fn render_fields(&self, tokens: &S2Tokens, body_h: f32) -> Div {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(SP_6))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(SP_6))
                    .child(input_shell(
                        tokens,
                        Input::new(&self.name).appearance(false).bordered(false),
                    ))
                    .child(input_shell(
                        tokens,
                        Input::new(&self.subject).appearance(false).bordered(false),
                    )),
            )
            .child(
                input_shell(
                    tokens,
                    Textarea::new(&self.body)
                        .appearance(false)
                        .bordered(false)
                        .h(px(body_h)),
                )
                .w_full()
                .min_w_0()
                .p_0(),
            )
    }
}
