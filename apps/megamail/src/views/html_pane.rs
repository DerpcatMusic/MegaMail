//! Sandboxed HTML email reader backed by `gpui-webview` with native `TextView` fallback.
//!
//! Renders original HTML emails in a `gpui_webview::WebView` with a strict CSP,
//! responsive light/dark styling, and external-link interception. When WebView
//! initialization is unavailable (e.g. pure Wayland without XWayland or headless
//! tests) or when the user chooses `Clean` / `Text` mode, renders natively with
//! `gpui_kit::component::text::TextView` or selectable plain text.

use gpui_kit::component::text::TextView;
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Window,
    div, px,
};
use gpui_webview::WebView;

use crate::store::ReaderMode;
use crate::ui::tokens::{RADIUS_MD, S2Tokens, SP_16, SurfaceLayer, TYPE_BODY, TYPE_BODY_S};
use crate::views::open_external_url;

/// Reusable retained email-body view hosting a lazily created native `WebView`.
///
/// The native GTK3/X11 child window is **never** constructed during `HtmlPane::new()`,
/// preventing an unpositioned WebView from covering the application window and locking
/// out pointer/keyboard input. It is created lazily only when `ReaderMode::Original` is
/// active with HTML content and no modal, popover, or dropdown overlay is open, and is
/// hidden immediately whenever any of those preconditions cease to hold.
pub struct HtmlPane {
    webview: Option<Entity<WebView>>,
    webview_failed: bool,
    html_raw: Option<String>,
    text_body: String,
    clean_markdown: String,
    mode: ReaderMode,
    images_allowed: bool,
    dark_mode: bool,
    overlay_hidden: bool,
    last_loaded_key: u64,
    last_theme_dark: Option<bool>,
}

impl HtmlPane {
    pub fn new() -> Self {
        Self {
            webview: None,
            webview_failed: false,
            html_raw: None,
            text_body: String::new(),
            clean_markdown: String::new(),
            mode: ReaderMode::Original,
            images_allowed: true,
            dark_mode: false,
            overlay_hidden: false,
            last_loaded_key: 0,
            last_theme_dark: None,
        }
    }

    fn try_build_webview(
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Entity<WebView>, wry::Error> {
        let builder = wry::WebViewBuilder::new()
            .with_visible(false)
            .with_navigation_handler(|url| {
                if url == "about:blank" || url.starts_with("data:") {
                    return true;
                }
                open_external_url(&url);
                false
            })
            .with_new_window_req_handler(|url, _features| {
                open_external_url(&url);
                wry::NewWindowResponse::Deny
            });

        let mut wv = WebView::build(builder, window, cx)?;
        // Immediately hide before layout so the native X11/GTK3 surface can never
        // flash full-window or intercept clicks prior to `WebViewElement::prepaint`.
        wv.hide();
        Ok(cx.new(|_| wv))
    }

    /// Lazily construct the native `WebView` only when `Original` HTML rendering is
    /// actively needed and no overlay or dropdown is open.
    fn ensure_webview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.webview.is_some() || self.webview_failed || !self.wants_webview() {
            return;
        }
        match Self::try_build_webview(window, cx) {
            Ok(wv) => {
                self.webview = Some(wv);
                self.last_loaded_key = 0;
                self.last_theme_dark = None;
            }
            Err(err) => {
                tracing::warn!(
                    "gpui-webview unavailable, falling back to native TextView: {err}"
                );
                self.webview_failed = true;
            }
        }
    }

    /// Update the message body, clean markdown, reader mode, image trust, and theme.
    /// Reloads the native WebView only when the effective document actually changes.
    #[allow(clippy::too_many_arguments)]
    pub fn set_content(
        &mut self,
        html: Option<String>,
        text: String,
        clean_markdown: String,
        mode: ReaderMode,
        images_allowed: bool,
        dark_mode: bool,
        cx: &mut Context<Self>,
    ) {
        let content_changed = self.html_raw != html
            || self.text_body != text
            || self.clean_markdown != clean_markdown
            || self.mode != mode
            || self.images_allowed != images_allowed
            || self.dark_mode != dark_mode;

        self.html_raw = html;
        self.text_body = text;
        self.clean_markdown = clean_markdown;
        self.mode = mode;
        self.images_allowed = images_allowed;
        self.dark_mode = dark_mode;

        self.sync_webview(cx);
        if content_changed {
            cx.notify();
        }
    }

    /// Hide or restore the native WebView surface when floating modals, popovers, or
    /// dropdown menus are open.
    pub fn set_overlay_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        if self.overlay_hidden == hidden {
            return;
        }
        self.overlay_hidden = hidden;
        self.sync_visibility(cx);
        cx.notify();
    }

    /// True when the pane wants a native WebView to render the current email.
    fn wants_webview(&self) -> bool {
        self.mode == ReaderMode::Original
            && !self.webview_failed
            && self.html_raw.is_some()
            && !self.overlay_hidden
    }

    /// True if an already-constructed native WebView should currently be visible.
    fn uses_webview(&self) -> bool {
        self.wants_webview() && self.webview.is_some()
    }

    fn sync_visibility(&self, cx: &mut Context<Self>) {
        let Some(webview) = &self.webview else {
            return;
        };
        let should_show = self.uses_webview();
        webview.update(cx, |wv, _| {
            if should_show {
                wv.show();
            } else {
                wv.hide();
            }
        });
    }

    fn sync_webview(&mut self, cx: &mut Context<Self>) {
        let Some(webview) = self.webview.clone() else {
            return;
        };

        if self.last_theme_dark != Some(self.dark_mode) {
            let wry_theme = if self.dark_mode {
                wry::Theme::Dark
            } else {
                wry::Theme::Light
            };
            webview.update(cx, |wv, _| {
                let _ = wv.set_theme(wry_theme);
            });
            self.last_theme_dark = Some(self.dark_mode);
        }

        if self.mode != ReaderMode::Original || self.html_raw.is_none() || self.overlay_hidden {
            webview.update(cx, |wv, _| wv.hide());
            return;
        }

        if let Some(raw_html) = self.html_raw.as_deref() {
            let doc = wrap_email_html(raw_html, self.images_allowed, self.dark_mode);
            let hash = fnv1a64(doc.as_bytes());
            if hash != self.last_loaded_key {
                self.last_loaded_key = hash;
                webview.update(cx, |wv, _| {
                    let _ = wv.raw().load_html(&doc);
                });
            }
        }

        self.sync_visibility(cx);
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
}

impl Render for HtmlPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = S2Tokens::from_window(window, Some(self.dark_mode));

        if self.wants_webview() {
            self.ensure_webview(window, cx);
            self.sync_webview(cx);
        } else {
            self.sync_visibility(cx);
        }

        if self.uses_webview() {
            if let Some(webview) = &self.webview {
                // `WebViewElement` requests `Size::full()`. Inside an `overflow_y_scroll()`
                // ancestor, a flex-only height collapses to 0px and causes `set_geometry()`
                // to hide the native WebView. Give it a definite viewport-derived height.
                let webview_h = (window.viewport_size().height - px(290.0))
                    .clamp(px(320.0), px(760.0));
                return div()
                    .w_full()
                    .h(webview_h)
                    .rounded(px(RADIUS_MD))
                    .overflow_hidden()
                    .bg(tokens.surface(SurfaceLayer::Layer2))
                    .child(webview.clone());
            }
        }

        match self.mode {
            ReaderMode::Original => {
                if let Some(raw_html) = &self.html_raw {
                    // When the native WebView is temporarily hidden behind a dropdown/modal
                    // or unavailable on this platform, render crisp native HTML/Markdown so
                    // the reading pane stays legible without flashing blank.
                    let sanitized = sanitize_email_html(raw_html);
                    div()
                        .w_full()
                        .min_h(px(360.0))
                        .p(px(SP_16))
                        .rounded(px(RADIUS_MD))
                        .bg(tokens.surface(SurfaceLayer::Layer2))
                        .child(
                            div()
                                .w_full()
                                .max_w(px(720.0))
                                .mx_auto()
                                .text_color(tokens.text_primary)
                                .text_size(px(TYPE_BODY))
                                .child(
                                    TextView::html("email-html-fallback", sanitized)
                                        .selectable(true)
                                        .scrollable(false),
                                ),
                        )
                } else {
                    render_plain_text(&tokens, &self.text_body)
                }
            }
            ReaderMode::Clean => {
                let md = self.effective_clean_markdown();
                div()
                    .w_full()
                    .p(px(SP_16))
                    .rounded(px(RADIUS_MD))
                    .bg(tokens.surface(SurfaceLayer::Layer2))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(720.0))
                            .mx_auto()
                            .text_color(tokens.text_primary)
                            .text_size(px(TYPE_BODY))
                            .child(
                                TextView::markdown("email-clean-md", md)
                                    .selectable(true)
                                    .scrollable(false),
                            ),
                    )
            }
            ReaderMode::Text => render_plain_text(&tokens, &self.text_body),
        }
    }
}

fn render_plain_text(tokens: &S2Tokens, body: &str) -> gpui_kit::Div {
    let display = if body.trim().is_empty() {
        "(No message body)".to_owned()
    } else {
        body.to_owned()
    };
    let mut lines_col = div()
        .w_full()
        .max_w(px(720.0))
        .mx_auto()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .text_color(tokens.text_primary)
        .text_size(px(TYPE_BODY_S))
        .line_height(px(21.0));

    for line in display.lines() {
        if line.trim().is_empty() {
            lines_col = lines_col.child(div().w_full().h(px(8.0)));
            continue;
        }
        let is_quote = line.trim_start().starts_with('>');
        lines_col = lines_col.child(
            div()
                .w_full()
                .text_color(if is_quote {
                    tokens.text_muted
                } else {
                    tokens.text_primary
                })
                .child(line.to_owned()),
        );
    }
    div()
        .w_full()
        .p(px(SP_16))
        .rounded(px(RADIUS_MD))
        .bg(tokens.surface(SurfaceLayer::Layer2))
        .child(lines_col)
}

/// Wrap incoming email HTML with a strict CSP and Spectrum 2 responsive stylesheet.
///
/// Simple semantic HTML emails inherit Spectrum 2 dark mode naturally. Branded or
/// table-laid-out HTML emails that author their own backgrounds/colors render on a
/// crisp light paper canvas so brand logos and dark typography never turn invisible.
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
    // Strip ASCII control characters and whitespace (browsers ignore embedded tabs/newlines).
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
        // Copy text until the next '<'.
        let Some(rel_lt) = input[i..].find('<') else {
            out.push_str(&input[i..]);
            break;
        };
        let lt = i + rel_lt;
        out.push_str(&input[i..lt]);
        i = lt;

        // Preserve HTML comments verbatim.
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

        // Only rewrite opening tags (`<tagName ...>`), not closing tags or stray '<'.
        if i + 1 >= len || !bytes[i + 1].is_ascii_alphabetic() {
            out.push('<');
            i += 1;
            continue;
        }

        // Emit '<' + tag name.
        let tag_start = i;
        i += 1;
        while i < len
            && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b':')
        {
            i += 1;
        }
        out.push_str(&input[tag_start..i]);

        // Scan attributes until '>' or end of input.
        while i < len {
            let ws_start = i;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let ws = &input[ws_start..i];

            if i >= len {
                out.push_str(ws);
                break;
            }
            if bytes[i] == b'>' {
                out.push('>');
                i += 1;
                break;
            }
            if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'>' {
                out.push_str("/>");
                i += 2;
                break;
            }

            // Parse attribute name.
            let name_start = i;
            while i < len
                && !bytes[i].is_ascii_whitespace()
                && bytes[i] != b'='
                && bytes[i] != b'>'
                && bytes[i] != b'/'
            {
                i += 1;
            }
            if i == name_start {
                // Unexpected delimiter (e.g. stray '/'); advance safely by one char.
                let Some(ch) = input[i..].chars().next() else {
                    break;
                };
                out.push_str(ws);
                out.push(ch);
                i += ch.len_utf8();
                continue;
            }
            let attr_name = &input[name_start..i];
            let attr_lower = attr_name.to_ascii_lowercase();

            let after_name = i;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }

            // Boolean attribute (no '=').
            if i >= len || bytes[i] != b'=' {
                out.push_str(ws);
                out.push_str(attr_name);
                i = after_name;
                continue;
            }

            // Consume '=' and optional whitespace before value.
            i += 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }

            let val_raw_start = i;
            let (val_inner, quote_char) = if i < len && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let inner_start = i;
                while i < len && bytes[i] != q {
                    i += 1;
                }
                let inner = &input[inner_start..i];
                if i < len {
                    i += 1; // closing quote
                }
                (inner, Some(q as char))
            } else {
                let inner_start = i;
                while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'>' {
                        break;
                    }
                    i += 1;
                }
                (&input[inner_start..i], None)
            };

            if is_event_handler_attr(&attr_lower) {
                // Drop inline event handler completely.
                continue;
            }

            if is_url_attr(&attr_lower) && is_dangerous_url(val_inner) {
                if attr_lower == "href" {
                    out.push_str(if ws.is_empty() { " " } else { ws });
                    out.push_str(attr_name);
                    out.push_str("=\"#\"");
                }
                // Drop dangerous `src` / `action` / `formaction` attributes entirely.
                continue;
            }

            // Keep safe attribute verbatim.
            out.push_str(ws);
            out.push_str(attr_name);
            out.push('=');
            if quote_char.is_some() {
                out.push_str(&input[val_raw_start..i]);
            } else {
                out.push_str(val_inner);
            }
        }
    }

    out
}

fn strip_paired_tag(input: &str, tag: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut result = String::with_capacity(input.len());
    let mut pos = 0;

    while let Some(start_rel) = lower[pos..].find(&open) {
        let start = pos + start_rel;
        result.push_str(&input[pos..start]);
        if let Some(end_rel) = lower[start..].find(&close) {
            pos = start + end_rel + close.len();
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
        assert!(!lower.contains("onload="), "clean was: {clean}");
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
        // Branded table/card emails preserve light paper canvas so dark-on-white stays crisp
        let branded = wrap_email_html("<table bgcolor=\"#ffffff\"><tr><td>Hi</td></tr></table>", true, true);
        assert!(branded.contains("color-scheme: light"));
    }

    #[test]
    fn html_pane_starts_without_eager_webview_and_prefers_clean_markdown() {
        let mut pane = HtmlPane::new();
        assert!(pane.webview.is_none());
        assert!(!pane.uses_webview());
        assert!(!pane.wants_webview());

        pane.text_body = "plain fallback".to_owned();
        assert_eq!(pane.effective_clean_markdown(), "plain fallback");

        pane.clean_markdown = "# Crisp Heading\n\nClean body".to_owned();
        assert_eq!(pane.effective_clean_markdown(), "# Crisp Heading\n\nClean body");
    }
}
