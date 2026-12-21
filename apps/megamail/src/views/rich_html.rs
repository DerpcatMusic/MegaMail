//! Pure GPU-native Rich HTML Email DOM Renderer for GPUI Fast.
//!
//! Inlines `<style>` rules via `css-inline` and parses HTML via `html5ever` ONCE on
//! message load into a pruned [`RichDoc`] tree, then renders backgrounds, cards,
//! borders, padding, multi-column rows, clickable styled CTA buttons, remote images,
//! and selectable formatted text natively on GPU without WebKitGTK/XWayland.

use std::collections::HashMap;

use gpui_kit::component::text::TextView;
use gpui_kit::{
    AnyElement, Hsla, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _,
    SharedString, SharedUri, StatefulInteractiveElement as _, Styled as _, StyledImage as _, div,
    img, px,
};
use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::{Handle, NodeData, RcDom};

use crate::ui::tokens::{
    RADIUS_MD, S2Tokens, SP_6, SP_8, SP_12, SurfaceLayer, TYPE_BODY, WEIGHT_BOLD, WEIGHT_MEDIUM,
    contrast_ink_for_bg, parse_css_color, relative_luminance,
};
use crate::views::html_pane::sanitize_email_html;
use crate::views::open_external_url;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, Default)]
pub struct BoxStyle {
    pub bg: Option<Hsla>,
    pub fg: Option<Hsla>,
    pub border_color: Option<Hsla>,
    pub border_width: f32,
    pub border_radius: f32,
    /// `[top, right, bottom, left]` padding in px.
    pub pad: [f32; 4],
    pub max_width: Option<f32>,
    pub align: TextAlign,
    pub font_size: Option<f32>,
}

impl BoxStyle {
    fn has_visual_box(&self) -> bool {
        self.bg.is_some()
            || self.border_width > 0.0
            || self.pad.iter().any(|&p| p >= 1.0)
            || self.max_width.is_some()
            || self.align != TextAlign::Left
    }
}

#[derive(Clone, Debug)]
pub enum RichNode {
    Container {
        style: BoxStyle,
        horizontal: bool,
        children: Vec<RichNode>,
    },
    ButtonLink {
        id: usize,
        label: String,
        href: String,
        bg: Option<Hsla>,
        fg: Option<Hsla>,
        border_color: Option<Hsla>,
        radius: f32,
        pad_x: f32,
        pad_y: f32,
        font_size: Option<f32>,
        bold: bool,
        align: TextAlign,
    },
    Image {
        id: usize,
        src: String,
        width: Option<f32>,
        height: Option<f32>,
        radius: f32,
        href: Option<String>,
        align: TextAlign,
    },
    TextBlock {
        id: usize,
        html: SharedString,
        fg: Option<Hsla>,
        font_size: Option<f32>,
        align: TextAlign,
    },
    Rule {
        color: Option<Hsla>,
    },
}

/// Cached, pre-parsed rich HTML document ready for zero-cost GPU rendering.
#[derive(Clone, Debug, Default)]
pub struct RichDoc {
    pub canvas_bg: Option<Hsla>,
    pub canvas_fg: Option<Hsla>,
    pub has_authored_styling: bool,
    pub nodes: Vec<RichNode>,
}

impl RichDoc {
    pub fn from_html(raw: &str, images_allowed: bool) -> Self {
        if raw.trim().is_empty() {
            return Self::default();
        }
        let sanitized = sanitize_email_html(raw);
        let inlined = inline_css_safely(&sanitized);
        let dom = html5ever::parse_document(RcDom::default(), Default::default()).one(inlined);

        let mut builder = DomBuilder {
            images_allowed,
            next_id: 1,
            has_authored_styling: false,
            node_budget: 2800,
        };

        let body_handle = find_tag(&dom.document, "body").unwrap_or_else(|| dom.document.clone());
        let (canvas_bg, canvas_fg) = extract_canvas_colors(&body_handle);
        if canvas_bg.is_some() {
            builder.has_authored_styling = true;
        }

        let nodes = builder.build_children(&body_handle, canvas_fg, TextAlign::Left);
        let nodes = prune_empty_nodes(nodes);

        Self {
            canvas_bg,
            canvas_fg,
            has_authored_styling: builder.has_authored_styling,
            nodes,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Render the cached [`RichDoc`] into native GPUI elements preserving backgrounds,
    /// cards, CTA buttons, images, multi-column rows, and selectable text.
    pub fn render(&self, tokens: &S2Tokens, revision: u64) -> AnyElement {
        let mut root_bg = self.canvas_bg;
        // If an email has explicit dark/light styling with cards/colors but no explicit
        // body background, default to a crisp paper-white canvas only when it uses dark
        // authored text or colored containers in dark mode, otherwise blend with theme.
        let base_bg = root_bg.unwrap_or_else(|| tokens.surface(SurfaceLayer::Layer2));
        if root_bg.is_none() && self.has_authored_styling {
            if let Some(fg) = self.canvas_fg {
                if relative_luminance(fg) < 0.25 && relative_luminance(base_bg) < 0.25 {
                    root_bg = parse_css_color("#ffffff");
                }
            }
        }

        let effective_bg = root_bg.unwrap_or_else(|| tokens.surface(SurfaceLayer::Layer2));
        let default_fg = if root_bg.is_some() {
            pick_readable_fg(self.canvas_fg, effective_bg)
        } else {
            self.canvas_fg
                .map(|c| ensure_readable(c, effective_bg))
                .unwrap_or(tokens.text_primary)
        };

        let scale = tokens.scale();
        let mut col = div()
            .w_full()
            .max_w(px(tokens.reader_max_w()))
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(tokens.sp(SP_6)))
            .text_color(default_fg)
            .text_size(px(tokens.text(TYPE_BODY)));

        for node in &self.nodes {
            col = col.child(render_node(node, effective_bg, default_fg, tokens, revision, scale));
        }

        let mut wrapper = div()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .p(px(tokens.sp(SP_12)))
            .rounded(px(RADIUS_MD))
            .bg(effective_bg);
        if root_bg.is_some() {
            wrapper = wrapper.border_1().border_color(tokens.border);
        }
        wrapper.child(col).into_any_element()
    }
}

fn inline_css_safely(html: &str) -> String {
    // Cap CSS inlining size to keep very large emails snappy (<30ms).
    if html.len() > 512 * 1024 {
        return html.to_owned();
    }
    css_inline::CSSInliner::options()
        .load_remote_stylesheets(false)
        .keep_style_tags(false)
        .keep_link_tags(false)
        .build()
        .inline(html)
        .unwrap_or_else(|_| html.to_owned())
}

fn find_tag(handle: &Handle, target: &str) -> Option<Handle> {
    if let NodeData::Element { name, .. } = &handle.data {
        if name.local.as_ref().eq_ignore_ascii_case(target) {
            return Some(handle.clone());
        }
    }
    for child in handle.children.borrow().iter() {
        if let Some(found) = find_tag(child, target) {
            return Some(found);
        }
    }
    None
}

fn extract_canvas_colors(body: &Handle) -> (Option<Hsla>, Option<Hsla>) {
    let style = parse_element_style(body);
    let mut bg = style.bg;
    let mut fg = style.fg;
    // Many HTML emails leave <body> unstyled and set background on the outermost wrapper <table> or <div>.
    if bg.is_none() {
        for child in body.children.borrow().iter() {
            if let NodeData::Element { name, .. } = &child.data {
                let tag = name.local.as_ref().to_ascii_lowercase();
                if matches!(tag.as_str(), "table" | "div" | "center") {
                    let cs = parse_element_style(child);
                    if cs.bg.is_some() {
                        bg = cs.bg;
                        if fg.is_none() {
                            fg = cs.fg;
                        }
                        break;
                    }
                }
            }
        }
    }
    (bg, fg)
}

struct DomBuilder {
    images_allowed: bool,
    next_id: usize,
    has_authored_styling: bool,
    node_budget: usize,
}

impl DomBuilder {
    fn alloc_id(&mut self) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn build_children(
        &mut self,
        parent: &Handle,
        inherited_fg: Option<Hsla>,
        inherited_align: TextAlign,
    ) -> Vec<RichNode> {
        let mut out = Vec::new();
        let mut inline_buf = String::new();
        let mut inline_fg = inherited_fg;
        let mut inline_font_size: Option<f32> = None;

        let flush_inline = |buf: &mut String,
                            fg: Option<Hsla>,
                            fsize: Option<f32>,
                            align: TextAlign,
                            builder: &mut DomBuilder,
                            out: &mut Vec<RichNode>| {
            let trimmed = buf.trim();
            if !trimmed.is_empty() && has_visible_text(trimmed) {
                let id = builder.alloc_id();
                out.push(RichNode::TextBlock {
                    id,
                    html: trimmed.to_owned().into(),
                    fg,
                    font_size: fsize,
                    align,
                });
            }
            buf.clear();
        };

        for child in parent.children.borrow().iter() {
            if self.node_budget == 0 {
                break;
            }
            match &child.data {
                NodeData::Text { contents } => {
                    let text = contents.borrow();
                    if !is_zero_width_or_blank(&text) {
                        inline_buf.push_str(&escape_html_text(&text));
                    } else if !inline_buf.is_empty() && !inline_buf.ends_with(' ') {
                        inline_buf.push(' ');
                    }
                }
                NodeData::Element { name, attrs, .. } => {
                    let tag = name.local.as_ref().to_ascii_lowercase();
                    if matches!(
                        tag.as_str(),
                        "head" | "style" | "script" | "noscript" | "title" | "meta" | "link" | "svg"
                    ) {
                        continue;
                    }
                    let attrs_ref = attrs.borrow();
                    let style_map = parse_style_attr(&attrs_ref);
                    if is_hidden_element(&style_map, &attrs_ref) {
                        continue;
                    }

                    // Pure inline formatting tags accumulate into the current TextBlock unless
                    // they are styled CTA button links or contain images.
                    if tag == "a" {
                        if let Some(btn) = self.try_build_button_link(child, &attrs_ref, &style_map, inherited_align) {
                            flush_inline(&mut inline_buf, inline_fg, inline_font_size, inherited_align, self, &mut out);
                            self.has_authored_styling = true;
                            out.push(btn);
                            continue;
                        }
                        if let Some(img_node) = self.try_build_linked_image(child, &attrs_ref, inherited_align) {
                            flush_inline(&mut inline_buf, inline_fg, inline_font_size, inherited_align, self, &mut out);
                            out.push(img_node);
                            continue;
                        }
                        if is_pure_inline_subtree(child) {
                            serialize_inline_html(child, &mut inline_buf, self.images_allowed);
                            continue;
                        }
                    }

                    if tag == "img" {
                        if let Some(img_node) = self.build_image(&attrs_ref, &style_map, None, inherited_align) {
                            flush_inline(&mut inline_buf, inline_fg, inline_font_size, inherited_align, self, &mut out);
                            out.push(img_node);
                        }
                        continue;
                    }

                    if tag == "hr" {
                        flush_inline(&mut inline_buf, inline_fg, inline_font_size, inherited_align, self, &mut out);
                        let color = style_map
                            .get("border-top-color")
                            .or_else(|| style_map.get("border-color"))
                            .or_else(|| style_map.get("background-color"))
                            .and_then(|v| parse_css_color(v));
                        out.push(RichNode::Rule { color });
                        continue;
                    }

                    if tag == "br" {
                        if !inline_buf.is_empty() {
                            inline_buf.push_str("<br>");
                        }
                        continue;
                    }

                    if matches!(
                        tag.as_str(),
                        "span" | "strong" | "b" | "em" | "i" | "u" | "s" | "strike" | "small" | "sub" | "sup" | "code" | "font"
                    ) && is_pure_inline_subtree(child)
                    {
                        if let Some(c) = style_map.get("color").and_then(|v| parse_css_color(v)) {
                            if inline_buf.trim().is_empty() {
                                inline_fg = Some(c);
                            }
                        }
                        if let Some(fs) = style_map.get("font-size").and_then(|v| parse_px(v)) {
                            if inline_buf.trim().is_empty() {
                                inline_font_size = Some(fs.clamp(10.0, 34.0));
                            }
                        }
                        serialize_inline_html(child, &mut inline_buf, self.images_allowed);
                        continue;
                    }

                    // Flush accumulated inline text before a block element.
                    flush_inline(&mut inline_buf, inline_fg, inline_font_size, inherited_align, self, &mut out);
                    inline_fg = inherited_fg;
                    inline_font_size = None;

                    if let Some(node) = self.build_block_element(child, &tag, &attrs_ref, &style_map, inherited_fg, inherited_align) {
                        out.push(node);
                    }
                }
                _ => {}
            }
        }

        flush_inline(&mut inline_buf, inline_fg, inline_font_size, inherited_align, self, &mut out);
        out
    }

    fn build_block_element(
        &mut self,
        handle: &Handle,
        tag: &str,
        attrs: &[html5ever::Attribute],
        style_map: &HashMap<String, String>,
        inherited_fg: Option<Hsla>,
        inherited_align: TextAlign,
    ) -> Option<RichNode> {
        if self.node_budget == 0 {
            return None;
        }
        self.node_budget -= 1;

        let mut box_style = box_style_from(attrs, style_map);
        if box_style.align == TextAlign::Left && inherited_align != TextAlign::Left {
            box_style.align = inherited_align;
        }
        if box_style.bg.is_some() || box_style.border_width > 0.0 || box_style.border_radius > 0.0 {
            self.has_authored_styling = true;
        }

        // Heading / paragraph / list / blockquote with pure inline content -> rich styled TextBlock
        if matches!(
            tag,
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "ul" | "ol" | "blockquote" | "pre"
        ) && is_pure_inline_subtree(handle)
        {
            let mut frag = String::new();
            serialize_inline_html(handle, &mut frag, self.images_allowed);
            let trimmed = frag.trim();
            if trimmed.is_empty() || !has_visible_text(trimmed) {
                return None;
            }
            let fg = box_style.fg.or(inherited_fg);
            // Headings already get native typographic scaling inside `TextView::html`,
            // so avoid double-scaling `font_size` on the parent wrapper.
            let font_size = if matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6") {
                None
            } else {
                box_style.font_size
            };
            let tb = RichNode::TextBlock {
                id: self.alloc_id(),
                html: trimmed.to_owned().into(),
                fg,
                font_size,
                align: box_style.align,
            };
            if box_style.bg.is_some() || box_style.border_width > 0.0 || box_style.pad.iter().any(|&p| p >= 2.0) {
                return Some(RichNode::Container {
                    style: box_style,
                    horizontal: false,
                    children: vec![tb],
                });
            }
            return Some(tb);
        }

        // Table cell button pattern: `<td bgcolor="#..." style="border-radius:..."><a href="...">CTA</a></td>`
        if matches!(tag, "td" | "th") && (box_style.bg.is_some() || box_style.border_width > 0.0) {
            if let Some(btn) = self.try_build_cell_button(handle, &box_style) {
                self.has_authored_styling = true;
                return Some(btn);
            }
        }

        let child_fg = box_style.fg.or(inherited_fg);
        let child_align = box_style.align;

        // Multi-column table row `<tr>` with 2..=4 non-empty cells renders horizontally.
        if tag == "tr" {
            let mut cells = Vec::new();
            for child in handle.children.borrow().iter() {
                if let NodeData::Element { name, attrs, .. } = &child.data {
                    let ctag = name.local.as_ref().to_ascii_lowercase();
                    if matches!(ctag.as_str(), "td" | "th") {
                        let cattrs = attrs.borrow();
                        let cmap = parse_style_attr(&cattrs);
                        if is_hidden_element(&cmap, &cattrs) {
                            continue;
                        }
                        if let Some(cell_node) = self.build_block_element(child, &ctag, &cattrs, &cmap, child_fg, child_align) {
                            cells.push(cell_node);
                        }
                    }
                }
            }
            let cells = prune_empty_nodes(cells);
            if cells.is_empty() {
                return None;
            }
            if cells.len() == 1 && !box_style.has_visual_box() {
                return cells.into_iter().next();
            }
            let horizontal = cells.len() >= 2 && cells.len() <= 4;
            return Some(RichNode::Container {
                style: box_style,
                horizontal,
                children: cells,
            });
        }

        let children = prune_empty_nodes(self.build_children(handle, child_fg, child_align));
        if children.is_empty() {
            return None;
        }

        // Flatten redundant unstyled single-child wrappers (`table > tbody > tr > td > div`).
        if children.len() == 1 && !box_style.has_visual_box() {
            return children.into_iter().next();
        }

        // Collapse wrapper with no box styling into its children if nested inside same direction.
        Some(RichNode::Container {
            style: box_style,
            horizontal: false,
            children,
        })
    }

    fn try_build_button_link(
        &mut self,
        handle: &Handle,
        attrs: &[html5ever::Attribute],
        style_map: &HashMap<String, String>,
        inherited_align: TextAlign,
    ) -> Option<RichNode> {
        let href = attr_val(attrs, "href")?.trim().to_owned();
        if !is_safe_link(&href) {
            return None;
        }
        let bg = parse_bg_color(attrs, style_map);
        let (border_color, border_w) = parse_border(style_map);
        let display = style_map
            .get("display")
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let pad = parse_padding(style_map);
        let is_button_like = bg.is_some()
            || (border_w > 0.0 && (display.contains("block") || pad.iter().any(|&p| p >= 4.0)));
        if !is_button_like {
            return None;
        }
        let label = collect_plain_text(handle).trim().to_owned();
        if label.is_empty() || label.len() > 80 {
            return None;
        }
        let fg = style_map.get("color").and_then(|v| parse_css_color(v));
        let radius = style_map
            .get("border-radius")
            .and_then(|v| parse_px(v))
            .unwrap_or(6.0)
            .clamp(0.0, 999.0);
        let pad_y = pad[0].max(pad[2]).max(8.0).min(20.0);
        let pad_x = pad[1].max(pad[3]).max(16.0).min(36.0);
        let font_size = style_map
            .get("font-size")
            .and_then(|v| parse_px(v))
            .map(|v| v.clamp(11.0, 22.0));
        let bold = style_map
            .get("font-weight")
            .is_some_and(|w| w.contains("bold") || w.parse::<u32>().is_ok_and(|n| n >= 600));

        Some(RichNode::ButtonLink {
            id: self.alloc_id(),
            label,
            href,
            bg,
            fg,
            border_color,
            radius,
            pad_x,
            pad_y,
            font_size,
            bold,
            align: parse_align(attrs, style_map).unwrap_or(inherited_align),
        })
    }

    fn try_build_cell_button(&mut self, cell: &Handle, cell_style: &BoxStyle) -> Option<RichNode> {
        let mut links = Vec::new();
        let mut non_link_text = String::new();
        for child in cell.children.borrow().iter() {
            match &child.data {
                NodeData::Text { contents } => {
                    let t = contents.borrow();
                    if !t.trim().is_empty() {
                        non_link_text.push_str(t.trim());
                    }
                }
                NodeData::Element { name, .. } => {
                    if name.local.as_ref().eq_ignore_ascii_case("a") {
                        links.push(child.clone());
                    } else {
                        return None;
                    }
                }
                _ => {}
            }
        }
        if links.len() != 1 || !non_link_text.is_empty() {
            return None;
        }
        let link = &links[0];
        let NodeData::Element { attrs, .. } = &link.data else {
            return None;
        };
        let attrs_ref = attrs.borrow();
        let href = attr_val(&attrs_ref, "href")?.trim().to_owned();
        if !is_safe_link(&href) {
            return None;
        }
        let label = collect_plain_text(link).trim().to_owned();
        if label.is_empty() || label.len() > 64 {
            return None;
        }
        // Only treat compact colored cells as CTA buttons (avoid whole-email colored wrappers).
        if cell_style.max_width.is_some_and(|w| w > 380.0) {
            return None;
        }
        let link_map = parse_style_attr(&attrs_ref);
        let fg = link_map
            .get("color")
            .and_then(|v| parse_css_color(v))
            .or(cell_style.fg);
        let pad_y = cell_style.pad[0].max(cell_style.pad[2]).max(9.0).min(20.0);
        let pad_x = cell_style.pad[1].max(cell_style.pad[3]).max(18.0).min(36.0);
        let radius = if cell_style.border_radius > 0.0 {
            cell_style.border_radius
        } else {
            6.0
        };
        Some(RichNode::ButtonLink {
            id: self.alloc_id(),
            label,
            href,
            bg: cell_style.bg,
            fg,
            border_color: cell_style.border_color,
            radius,
            pad_x,
            pad_y,
            font_size: cell_style.font_size,
            bold: true,
            align: cell_style.align,
        })
    }

    fn try_build_linked_image(
        &mut self,
        link: &Handle,
        link_attrs: &[html5ever::Attribute],
        inherited_align: TextAlign,
    ) -> Option<RichNode> {
        let href = attr_val(link_attrs, "href")
            .map(|s| s.trim().to_owned())
            .filter(|s| is_safe_link(s));
        let mut found_img = None;
        for child in link.children.borrow().iter() {
            match &child.data {
                NodeData::Text { contents } => {
                    if !is_zero_width_or_blank(&contents.borrow()) {
                        return None;
                    }
                }
                NodeData::Element { name, attrs, .. } => {
                    if name.local.as_ref().eq_ignore_ascii_case("img") && found_img.is_none() {
                        let a = attrs.borrow();
                        let sm = parse_style_attr(&a);
                        found_img = self.build_image(&a, &sm, href.clone(), inherited_align);
                    } else {
                        return None;
                    }
                }
                _ => {}
            }
        }
        found_img
    }

    fn build_image(
        &mut self,
        attrs: &[html5ever::Attribute],
        style_map: &HashMap<String, String>,
        href: Option<String>,
        inherited_align: TextAlign,
    ) -> Option<RichNode> {
        if !self.images_allowed {
            return None;
        }
        let src = attr_val(attrs, "src")?.trim().to_owned();
        if !(src.starts_with("https://") || src.starts_with("http://")) {
            return None;
        }
        let w = style_map
            .get("width")
            .and_then(|v| parse_px(v))
            .or_else(|| attr_val(attrs, "width").and_then(parse_px));
        let h = style_map
            .get("height")
            .and_then(|v| parse_px(v))
            .or_else(|| attr_val(attrs, "height").and_then(parse_px));

        // Drop 0x0 / 1x1 / 2x2 tracking pixels and spacer GIFs.
        if w.is_some_and(|px| px <= 2.0) || h.is_some_and(|px| px <= 2.0) {
            return None;
        }
        let lower_src = src.to_ascii_lowercase();
        if lower_src.contains("open.gif")
            || lower_src.contains("pixel.gif")
            || lower_src.contains("/track/open")
            || lower_src.contains("spacer.gif")
        {
            return None;
        }

        let radius = style_map
            .get("border-radius")
            .and_then(|v| parse_px(v))
            .unwrap_or(0.0)
            .clamp(0.0, 999.0);
        let align = parse_align(attrs, style_map).unwrap_or(inherited_align);

        Some(RichNode::Image {
            id: self.alloc_id(),
            src,
            width: w.map(|v| v.clamp(12.0, 720.0)),
            height: h.map(|v| v.clamp(12.0, 520.0)),
            radius,
            href,
            align,
        })
    }
}

fn render_node(
    node: &RichNode,
    parent_bg: Hsla,
    parent_fg: Hsla,
    tokens: &S2Tokens,
    revision: u64,
    scale: f32,
) -> AnyElement {
    match node {
        RichNode::Container {
            style,
            horizontal,
            children,
        } => {
            let bg = style.bg.unwrap_or(parent_bg);
            let fg = if let Some(explicit) = style.fg {
                ensure_readable(explicit, bg)
            } else if style.bg.is_some() {
                contrast_ink_for_bg(bg)
            } else {
                parent_fg
            };

            let mut el = div().w_full().min_w_0().flex();
            if *horizontal {
                el = el
                    .flex_row()
                    .flex_wrap()
                    .items_start()
                    .gap(px((SP_8 * scale).round()));
            } else {
                el = el.flex_col().gap(px((SP_6 * scale).round()));
            }

            if let Some(bg_col) = style.bg {
                el = el.bg(bg_col);
            }
            el = el.text_color(fg);
            if style.border_width > 0.0 {
                el = el
                    .border_1()
                    .border_color(style.border_color.unwrap_or(tokens.border));
            }
            if style.border_radius > 0.0 {
                el = el.rounded(px(style.border_radius.min(24.0)));
            }
            let [pt, pr, pb, pl] = style.pad;
            if pt > 0.0 {
                el = el.pt(px((pt * scale).min(40.0)));
            }
            if pr > 0.0 {
                el = el.pr(px((pr * scale).min(40.0)));
            }
            if pb > 0.0 {
                el = el.pb(px((pb * scale).min(40.0)));
            }
            if pl > 0.0 {
                el = el.pl(px((pl * scale).min(40.0)));
            }
            if let Some(mw) = style.max_width {
                el = el.max_w(px((mw * scale).clamp(180.0, tokens.reader_max_w()))).mx_auto();
            }
            if !*horizontal {
                match style.align {
                    TextAlign::Center => el = el.items_center(),
                    TextAlign::Right => el = el.items_end(),
                    TextAlign::Left => {}
                }
            }

            for child in children {
                let child_el = render_node(child, bg, fg, tokens, revision, scale);
                if *horizontal {
                    el = el.child(div().flex_1().min_w_0().child(child_el));
                } else {
                    el = el.child(child_el);
                }
            }
            el.into_any_element()
        }
        RichNode::ButtonLink {
            id,
            label,
            href,
            bg,
            fg,
            border_color,
            radius,
            pad_x,
            pad_y,
            font_size,
            bold,
            align,
        } => {
            let btn_bg = bg.unwrap_or(tokens.accent);
            let btn_fg = fg
                .map(|c| ensure_readable(c, btn_bg))
                .unwrap_or_else(|| contrast_ink_for_bg(btn_bg));
            let href_click = href.clone();
            let mut btn = div()
                .id(("rich-cta", revision.wrapping_mul(10000).wrapping_add(*id as u64)))
                .px(px((*pad_x * scale).round()))
                .py(px((*pad_y * scale).round()))
                .rounded(px(radius.min(999.0)))
                .bg(btn_bg)
                .text_color(btn_fg)
                .text_size(px((font_size.unwrap_or(TYPE_BODY) * scale).round()))
                .font_weight(if *bold { WEIGHT_BOLD } else { WEIGHT_MEDIUM })
                .cursor_pointer()
                .on_click(move |_, _, _| open_external_url(&href_click))
                .child(label.clone());
            if let Some(bc) = border_color {
                btn = btn.border_1().border_color(*bc);
            }
            let mut row = div().w_full().py(px(4.0)).flex().flex_row();
            match align {
                TextAlign::Center => row = row.justify_center(),
                TextAlign::Right => row = row.justify_end(),
                TextAlign::Left => row = row.justify_start(),
            }
            row.child(btn).into_any_element()
        }
        RichNode::Image {
            id,
            src,
            width,
            height,
            radius,
            href,
            align,
        } => {
            let uri: SharedUri = src.clone().into();
            let mut image = img(uri).object_fit(ObjectFit::Contain).max_w_full();
            if let Some(w) = width {
                image = image.w(px((*w * scale).min(tokens.reader_max_w() - 32.0)));
            }
            if let Some(h) = height {
                image = image.max_h(px((*h * scale).min(520.0)));
            } else {
                image = image.max_h(px(460.0));
            }
            if *radius > 0.0 {
                image = image.rounded(px(radius.min(24.0)));
            }
            let inner: AnyElement = if let Some(url) = href.clone() {
                div()
                    .id(("rich-img", revision.wrapping_mul(10000).wrapping_add(*id as u64)))
                    .cursor_pointer()
                    .on_click(move |_, _, _| open_external_url(&url))
                    .child(image)
                    .into_any_element()
            } else {
                image.into_any_element()
            };
            let mut row = div().w_full().flex().flex_row();
            match align {
                TextAlign::Center => row = row.justify_center(),
                TextAlign::Right => row = row.justify_end(),
                TextAlign::Left => row = row.justify_start(),
            }
            row.child(inner).into_any_element()
        }
        RichNode::TextBlock {
            id,
            html,
            fg,
            font_size,
            align,
        } => {
            let text_color = fg
                .map(|c| ensure_readable(c, parent_bg))
                .unwrap_or(parent_fg);
            let fsize = font_size.unwrap_or(TYPE_BODY) * scale;
            let mut box_el = div()
                .w_full()
                .min_w_0()
                .text_color(text_color)
                .text_size(px(fsize.round()))
                .child(
                    TextView::html(
                        ("rich-text", revision.wrapping_mul(10000).wrapping_add(*id as u64)),
                        html.clone(),
                    )
                    .selectable(true)
                    .scrollable(false),
                );
            if *align == TextAlign::Center {
                box_el = box_el.flex().flex_col().items_center();
            } else if *align == TextAlign::Right {
                box_el = box_el.flex().flex_col().items_end();
            }
            box_el.into_any_element()
        }
        RichNode::Rule { color } => div()
            .w_full()
            .h(px(1.0))
            .my(px(4.0))
            .bg(color.unwrap_or(tokens.border))
            .into_any_element(),
    }
}

fn ensure_readable(fg: Hsla, bg: Hsla) -> Hsla {
    let l1 = relative_luminance(fg);
    let l2 = relative_luminance(bg);
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    let ratio = (hi + 0.05) / (lo + 0.05);
    if ratio < 2.6 {
        contrast_ink_for_bg(bg)
    } else {
        fg
    }
}

fn pick_readable_fg(fg: Option<Hsla>, bg: Hsla) -> Hsla {
    match fg {
        Some(c) => ensure_readable(c, bg),
        None => contrast_ink_for_bg(bg),
    }
}

fn prune_empty_nodes(nodes: Vec<RichNode>) -> Vec<RichNode> {
    let mut out = Vec::with_capacity(nodes.len());
    for node in nodes {
        match node {
            RichNode::Container {
                style,
                horizontal,
                children,
            } => {
                let children = prune_empty_nodes(children);
                if children.is_empty() {
                    continue;
                }
                if children.len() == 1 && !style.has_visual_box() {
                    out.push(children.into_iter().next().unwrap());
                } else {
                    out.push(RichNode::Container {
                        style,
                        horizontal,
                        children,
                    });
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn is_pure_inline_subtree(handle: &Handle) -> bool {
    for child in handle.children.borrow().iter() {
        if let NodeData::Element { name, attrs, .. } = &child.data {
            let tag = name.local.as_ref().to_ascii_lowercase();
            if matches!(
                tag.as_str(),
                "table" | "tbody" | "thead" | "tfoot" | "tr" | "td" | "th" | "div" | "section" | "article" | "header" | "footer" | "img" | "hr"
            ) {
                return false;
            }
            if tag == "a" {
                let a = attrs.borrow();
                let sm = parse_style_attr(&a);
                if parse_bg_color(&a, &sm).is_some() {
                    return false;
                }
            }
            if !is_pure_inline_subtree(child) {
                return false;
            }
        }
    }
    true
}

fn serialize_inline_html(handle: &Handle, out: &mut String, images_allowed: bool) {
    match &handle.data {
        NodeData::Text { contents } => {
            let text = contents.borrow();
            if !is_zero_width_or_blank(&text) {
                out.push_str(&escape_html_text(&text));
            } else if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
        }
        NodeData::Element { name, attrs, .. } => {
            let tag = name.local.as_ref().to_ascii_lowercase();
            if matches!(
                tag.as_str(),
                "head" | "style" | "script" | "noscript" | "title" | "meta" | "link" | "svg"
            ) {
                return;
            }
            let attrs_ref = attrs.borrow();
            let sm = parse_style_attr(&attrs_ref);
            if is_hidden_element(&sm, &attrs_ref) {
                return;
            }
            if tag == "img" {
                if images_allowed
                    && let Some(src) = attr_val(&attrs_ref, "src")
                    && (src.starts_with("https://") || src.starts_with("http://"))
                {
                    out.push_str(&format!("<img src=\"{}\">", escape_html_attr(src)));
                }
                return;
            }
            if tag == "br" {
                out.push_str("<br>");
                return;
            }
            let kept = match tag.as_str() {
                "a" => {
                    if let Some(href) = attr_val(&attrs_ref, "href").filter(|u| is_safe_link(u)) {
                        out.push_str(&format!("<a href=\"{}\">", escape_html_attr(href)));
                        true
                    } else {
                        false
                    }
                }
                "b" | "strong" | "i" | "em" | "u" | "s" | "code" | "pre" | "p" | "ul" | "ol"
                | "li" | "blockquote" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    out.push('<');
                    out.push_str(&tag);
                    out.push('>');
                    true
                }
                _ => false,
            };
            for child in handle.children.borrow().iter() {
                serialize_inline_html(child, out, images_allowed);
            }
            if kept {
                out.push_str("</");
                out.push_str(&tag);
                out.push('>');
            }
        }
        _ => {}
    }
}

fn collect_plain_text(handle: &Handle) -> String {
    let mut out = String::new();
    match &handle.data {
        NodeData::Text { contents } => out.push_str(&contents.borrow()),
        NodeData::Element { .. } => {
            for child in handle.children.borrow().iter() {
                out.push_str(&collect_plain_text(child));
            }
        }
        _ => {}
    }
    out
}

fn parse_element_style(handle: &Handle) -> BoxStyle {
    if let NodeData::Element { attrs, .. } = &handle.data {
        let a = attrs.borrow();
        let sm = parse_style_attr(&a);
        return box_style_from(&a, &sm);
    }
    BoxStyle::default()
}

fn box_style_from(attrs: &[html5ever::Attribute], style_map: &HashMap<String, String>) -> BoxStyle {
    let bg = parse_bg_color(attrs, style_map);
    let fg = style_map.get("color").and_then(|v| parse_css_color(v));
    let (border_color, border_width) = parse_border(style_map);
    let border_radius = style_map
        .get("border-radius")
        .and_then(|v| parse_px(v))
        .unwrap_or(0.0)
        .clamp(0.0, 28.0);
    let pad = parse_padding(style_map);
    let max_width = style_map
        .get("max-width")
        .and_then(|v| parse_px(v))
        .or_else(|| {
            let w_attr = attr_val(attrs, "width").and_then(parse_px);
            w_attr.filter(|&w| w >= 280.0 && w <= 760.0)
        });
    let align = parse_align(attrs, style_map).unwrap_or(TextAlign::Left);
    let font_size = style_map
        .get("font-size")
        .and_then(|v| parse_px(v))
        .map(|v| v.clamp(10.0, 34.0));

    BoxStyle {
        bg,
        fg,
        border_color,
        border_width,
        border_radius,
        pad,
        max_width,
        align,
        font_size,
    }
}

fn attr_val<'a>(attrs: &'a [html5ever::Attribute], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|a| a.name.local.as_ref().eq_ignore_ascii_case(name))
        .map(|a| a.value.as_ref())
}

fn parse_style_attr(attrs: &[html5ever::Attribute]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(raw) = attr_val(attrs, "style") else {
        return map;
    };
    for decl in raw.split(';') {
        if let Some((k, v)) = decl.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().trim_end_matches("!important").trim().to_owned();
            if !key.is_empty() && !val.is_empty() {
                map.insert(key, val);
            }
        }
    }
    map
}

fn is_hidden_element(style: &HashMap<String, String>, attrs: &[html5ever::Attribute]) -> bool {
    if attr_val(attrs, "hidden").is_some() {
        return true;
    }
    if style
        .get("display")
        .is_some_and(|v| v.eq_ignore_ascii_case("none"))
    {
        return true;
    }
    if style
        .get("visibility")
        .is_some_and(|v| v.eq_ignore_ascii_case("hidden"))
    {
        return true;
    }
    if style
        .get("mso-hide")
        .is_some_and(|v| v.eq_ignore_ascii_case("all"))
    {
        return true;
    }
    if style
        .get("opacity")
        .and_then(|v| v.parse::<f32>().ok())
        .is_some_and(|o| o <= 0.01)
    {
        return true;
    }
    if style
        .get("max-height")
        .and_then(|v| parse_px(v))
        .is_some_and(|h| h <= 0.5)
    {
        return true;
    }
    false
}

fn parse_bg_color(
    attrs: &[html5ever::Attribute],
    style_map: &HashMap<String, String>,
) -> Option<Hsla> {
    if let Some(bg) = style_map.get("background-color").and_then(|v| parse_css_color(v)) {
        return Some(bg);
    }
    if let Some(bg_short) = style_map.get("background") {
        for token in bg_short.split_whitespace() {
            if let Some(c) = parse_css_color(token) {
                return Some(c);
            }
        }
        // Check rgb(...) / rgba(...) inside shorthand
        if let Some(idx) = bg_short.to_ascii_lowercase().find("rgb") {
            if let Some(end) = bg_short[idx..].find(')') {
                if let Some(c) = parse_css_color(&bg_short[idx..=idx + end]) {
                    return Some(c);
                }
            }
        }
    }
    if let Some(bgcolor) = attr_val(attrs, "bgcolor") {
        let candidate = if !bgcolor.starts_with('#') && bgcolor.len() == 6 && bgcolor.chars().all(|c| c.is_ascii_hexdigit()) {
            format!("#{bgcolor}")
        } else {
            bgcolor.to_owned()
        };
        if let Some(c) = parse_css_color(&candidate) {
            return Some(c);
        }
    }
    None
}

fn parse_border(style_map: &HashMap<String, String>) -> (Option<Hsla>, f32) {
    let mut color = style_map
        .get("border-color")
        .and_then(|v| parse_css_color(v));
    let mut width = style_map
        .get("border-width")
        .and_then(|v| parse_px(v))
        .unwrap_or(0.0);

    if let Some(b) = style_map.get("border") {
        let lower = b.to_ascii_lowercase();
        if !lower.contains("none") && !lower.starts_with("0") {
            for tok in b.split_whitespace() {
                if width == 0.0
                    && let Some(px_v) = parse_px(tok)
                    && px_v > 0.0
                {
                    width = px_v.min(3.0);
                }
                if color.is_none()
                    && let Some(c) = parse_css_color(tok)
                {
                    color = Some(c);
                }
            }
            if color.is_none()
                && let Some(idx) = lower.find("rgb")
                && let Some(end) = b[idx..].find(')')
            {
                color = parse_css_color(&b[idx..=idx + end]);
            }
        }
    }
    (color, width)
}

fn parse_padding(style_map: &HashMap<String, String>) -> [f32; 4] {
    let mut pad = [0.0f32; 4];
    if let Some(p) = style_map.get("padding") {
        let vals: Vec<f32> = p
            .split_whitespace()
            .filter_map(parse_px)
            .map(|v| v.clamp(0.0, 48.0))
            .collect();
        match vals.len() {
            1 => pad = [vals[0], vals[0], vals[0], vals[0]],
            2 => pad = [vals[0], vals[1], vals[0], vals[1]],
            3 => pad = [vals[0], vals[1], vals[2], vals[1]],
            4.. => pad = [vals[0], vals[1], vals[2], vals[3]],
            _ => {}
        }
    }
    if let Some(v) = style_map.get("padding-top").and_then(|s| parse_px(s)) {
        pad[0] = v.clamp(0.0, 48.0);
    }
    if let Some(v) = style_map.get("padding-right").and_then(|s| parse_px(s)) {
        pad[1] = v.clamp(0.0, 48.0);
    }
    if let Some(v) = style_map.get("padding-bottom").and_then(|s| parse_px(s)) {
        pad[2] = v.clamp(0.0, 48.0);
    }
    if let Some(v) = style_map.get("padding-left").and_then(|s| parse_px(s)) {
        pad[3] = v.clamp(0.0, 48.0);
    }
    pad
}

fn parse_align(
    attrs: &[html5ever::Attribute],
    style_map: &HashMap<String, String>,
) -> Option<TextAlign> {
    let raw = style_map
        .get("text-align")
        .map(String::as_str)
        .or_else(|| attr_val(attrs, "align"))?;
    match raw.trim().to_ascii_lowercase().as_str() {
        "center" => Some(TextAlign::Center),
        "right" => Some(TextAlign::Right),
        "left" => Some(TextAlign::Left),
        _ => None,
    }
}

fn parse_px(raw: &str) -> Option<f32> {
    let s = raw.trim().to_ascii_lowercase();
    if s.ends_with('%') || s == "auto" {
        return None;
    }
    if let Some(n) = s.strip_suffix("px") {
        return n.trim().parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0);
    }
    if let Some(n) = s.strip_suffix("pt") {
        return n.trim().parse::<f32>().ok().map(|v| v * 1.333);
    }
    if let Some(n) = s.strip_suffix("rem").or_else(|| s.strip_suffix("em")) {
        return n.trim().parse::<f32>().ok().map(|v| v * 14.0);
    }
    s.parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0)
}

fn is_safe_link(url: &str) -> bool {
    let t = url.trim();
    t.starts_with("https://") || t.starts_with("http://") || t.starts_with("mailto:")
}

fn is_zero_width_or_blank(s: &str) -> bool {
    s.chars().all(|c| {
        c.is_whitespace()
            || matches!(
                c,
                '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{200e}' | '\u{200f}' | '\u{feff}' | '\u{034f}' | '\u{00a0}'
            )
    })
}

fn has_visible_text(html_frag: &str) -> bool {
    let mut in_tag = false;
    for ch in html_frag.chars() {
        if ch == '<' {
            in_tag = true;
        } else if ch == '>' {
            in_tag = false;
        } else if !in_tag && !is_zero_width_or_blank(&ch.to_string()) {
            return true;
        }
    }
    false
}

fn escape_html_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

fn escape_html_attr(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rich_doc_preserves_css_backgrounds_cta_buttons_and_drops_tracking_pixels() {
        let html = r##"
        <html>
          <head>
            <style>
              body { background-color: #f4f5f7; color: #111827; }
              .card { background-color: #ffffff; border: 1px solid #e5e7eb; border-radius: 12px; padding: 24px; }
              .cta { background-color: #1473e6; color: #ffffff; padding: 12px 24px; border-radius: 8px; display: inline-block; }
            </style>
          </head>
          <body>
            <div style="display:none">Hidden preheader text</div>
            <img src="https://track.example.com/open.gif" width="1" height="1" />
            <div class="card">
              <h2>Welcome to Wise</h2>
              <p>Your transfer of <strong>$250.00</strong> is complete.</p>
              <a class="cta" href="https://wise.com/transfer/123">View receipt</a>
              <img src="https://wise.com/hero.png" width="480" />
            </div>
          </body>
        </html>
        "##;

        let doc = RichDoc::from_html(html, true);
        assert!(doc.canvas_bg.is_some());
        assert!(doc.has_authored_styling);
        assert!(!doc.is_empty());

        fn walk(nodes: &[RichNode], saw_bg: &mut bool, saw_cta: &mut bool, saw_hero: &mut bool, saw_pixel: &mut bool) {
            for n in nodes {
                match n {
                    RichNode::Container { style, children, .. } => {
                        if style.bg.is_some() {
                            *saw_bg = true;
                        }
                        walk(children, saw_bg, saw_cta, saw_hero, saw_pixel);
                    }
                    RichNode::ButtonLink { label, href, bg, .. } => {
                        if label == "View receipt" && href.contains("wise.com") && bg.is_some() {
                            *saw_cta = true;
                        }
                    }
                    RichNode::Image { src, .. } => {
                        if src.contains("hero.png") {
                            *saw_hero = true;
                        }
                        if src.contains("open.gif") {
                            *saw_pixel = true;
                        }
                    }
                    _ => {}
                }
            }
        }
        let (mut saw_bg, mut saw_cta, mut saw_hero, mut saw_pixel) = (false, false, false, false);
        walk(&doc.nodes, &mut saw_bg, &mut saw_cta, &mut saw_hero, &mut saw_pixel);
        assert!(saw_bg, "card background was lost");
        assert!(saw_cta, "CTA button was lost");
        assert!(saw_hero, "hero image was lost");
        assert!(!saw_pixel, "1x1 tracking pixel was not filtered");
    }
}
