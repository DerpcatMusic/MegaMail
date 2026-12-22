//! Safe formatting and explicit browser links for the native reader; never fetches mail resources.
use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use std::collections::HashSet;
use std::rc::Rc;

const MAX_READER_HTML_BYTES: usize = 2 * 1024 * 1024;
const MAX_READER_DOM_NODES: usize = 65_536;
const MAX_READER_DOM_DEPTH: usize = 128;
// ponytail: larger messages use a readable fallback until the native renderer can stream them.
const READER_HTML_LIMIT_MESSAGE: &str = "<p>This message is too large to display safely.</p>";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextDirection {
    Ltr,
    Rtl,
    Auto,
}

impl TextDirection {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "ltr" => Some(Self::Ltr),
            "rtl" => Some(Self::Rtl),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Ltr => "ltr",
            Self::Rtl => "rtl",
            Self::Auto => "auto",
        }
    }
}

enum ReaderWalk {
    Enter {
        node: Handle,
        depth: usize,
        direction: Option<TextDirection>,
        layout_table: bool,
    },
    Exit(&'static str),
}

/// Only explicit inline hiding is interpreted by the native semantic reader.
/// This prevents invisible mail preheaders/duplicate fallbacks becoming visible
/// when sender CSS is discarded; it does not evaluate stylesheets or fetch CSS.
fn hidden_inline_style(style: &str) -> bool {
    style.split(';').any(|declaration| {
        let Some((name, value)) = declaration.split_once(':') else {
            return false;
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim().to_ascii_lowercase();
        let value = value.strip_suffix("!important").unwrap_or(&value).trim();
        matches!(
            (name.as_str(), value),
            ("display", "none") | ("visibility", "hidden" | "collapse") | ("mso-hide", "all")
        )
    })
}

/// Returns a bounded, formatting-preserving HTML fragment for the native mail reader.
///
/// Only semantic text markup and explicit HTTP(S) links survive. Message CSS,
/// alignment, dimensions, remote resources, active content, and form controls do not.
pub fn reader_html(html: &str) -> String {
    render_reader_html(html, Hide::Nothing)
        .ok()
        .flatten()
        .unwrap_or_else(|| READER_HTML_LIMIT_MESSAGE.to_owned())
}

/// Renders a sanitized fragment without its final blockquote, if one is present.
pub fn reader_html_without_quote(safe_html: &str) -> Option<String> {
    render_reader_html(safe_html, Hide::TrailingBlockquotes)
        .ok()
        .flatten()
}

/// Sanitized fragment without the quoted reply history, detected on the
/// sender's raw HTML where client markers still exist (Gmail, Apple Mail,
/// Outlook, Thunderbird, Yahoo, Proton, Zoho and localized "wrote:" lines).
/// Everything from the first history marker to the end is folded, the way
/// Talon and the big clients do; `None` when there is no history, or when it
/// would leave nothing (a bare forward).
pub fn reader_html_without_history(raw_html: &str) -> Option<String> {
    render_reader_html(raw_html, Hide::History).ok().flatten()
}

/// The sender's raw HTML with the quoted history removed (for the original
/// layout renderer, which shows mail unsanitized but without script or network).
pub fn raw_html_without_history(raw_html: &str) -> Option<String> {
    if raw_html.len() > MAX_READER_HTML_BYTES {
        return None;
    }
    let dom = html5ever::parse_document(RcDom::default(), Default::default()).one(raw_html);
    let hidden = history_nodes(&dom.document);
    if hidden.is_empty() {
        return None;
    }
    let mut stack = vec![dom.document.clone()];
    while let Some(node) = stack.pop() {
        node.children
            .borrow_mut()
            .retain(|child| !hidden.contains(&(Rc::as_ptr(child) as usize)));
        stack.extend(node.children.borrow().iter().cloned());
    }
    let mut bytes = Vec::new();
    let document: markup5ever_rcdom::SerializableHandle = dom.document.clone().into();
    html5ever::serialize(&mut bytes, &document, Default::default()).ok()?;
    String::from_utf8(bytes).ok()
}

#[derive(Clone, Copy, PartialEq)]
enum Hide {
    Nothing,
    TrailingBlockquotes,
    History,
}

fn render_reader_html(html: &str, hide: Hide) -> Result<Option<String>, ()> {
    if html.len() > MAX_READER_HTML_BYTES {
        return Err(());
    }

    let dom = html5ever::parse_document(RcDom::default(), Default::default()).one(html);
    let hidden_quotes = match hide {
        Hide::Nothing => HashSet::new(),
        Hide::TrailingBlockquotes | Hide::History => {
            let quotes = if hide == Hide::History {
                history_nodes(&dom.document)
            } else {
                trailing_blockquotes(&dom.document)?
            };
            if quotes.is_empty() {
                return Ok(None);
            }
            quotes
        }
    };

    let mut output = String::new();
    let mut pending = vec![ReaderWalk::Enter {
        // RcDom's drop clears descendants, even when their handles are queued below.
        node: dom.document.clone(),
        depth: 0,
        direction: None,
        layout_table: false,
    }];
    let mut visited = 0usize;

    while let Some(task) = pending.pop() {
        match task {
            ReaderWalk::Exit(tag) => push_reader(&mut output, &format!("</{tag}>"))?,
            ReaderWalk::Enter {
                node,
                depth,
                direction,
                layout_table,
            } => {
                visited += 1;
                if visited > MAX_READER_DOM_NODES || depth > MAX_READER_DOM_DEPTH {
                    return Err(());
                }
                if hidden_quotes.contains(&(Rc::as_ptr(&node) as usize)) {
                    continue;
                }

                let (direction, tag, layout_table, drop_subtree, image_alt, link) = match &node.data
                {
                    NodeData::Text { contents } => {
                        push_reader_text(&mut output, &contents.borrow())?;
                        continue;
                    }
                    NodeData::Element { name, attrs, .. } => {
                        let name = name.local.as_ref();
                        let attrs = attrs.borrow();
                        let node_direction = attrs
                            .iter()
                            .find(|attribute| attribute.name.local.as_ref() == "dir")
                            .and_then(|attribute| TextDirection::parse(&attribute.value));
                        let direction = node_direction.or(direction);

                        let hidden = attrs.iter().any(|attr| {
                            (attr.name.local.as_ref() == "hidden")
                                || (attr.name.local.as_ref() == "style"
                                    && hidden_inline_style(&attr.value))
                        });
                        if hidden || drops_reader_subtree(name) {
                            (direction, None, layout_table, true, None, None)
                        } else if name == "img" {
                            let alt = attrs
                                .iter()
                                .find(|attribute| attribute.name.local.as_ref() == "alt")
                                .map(|attribute| attribute.value.to_string());
                            (direction, None, layout_table, true, alt, None)
                        } else {
                            let table_layout = if name == "table" {
                                !is_data_table(&node)
                            } else {
                                layout_table
                            };
                            let link = if name == "a" {
                                attrs
                                    .iter()
                                    .find(|attribute| attribute.name.local.as_ref() == "href")
                                    .map(|attribute| attribute.value.to_string())
                                    .filter(|url| safe_browser_url(url))
                            } else {
                                None
                            };
                            let tag = match name {
                                // The document wrapper carries children; its direction is inherited.
                                "html" => None,
                                "body" if direction.is_some() => Some("div"),
                                "body" => None,
                                "a" if link.is_none() => None,
                                "a" => Some("a"),
                                "table" | "tr" if table_layout => None,
                                "td" | "th" if layout_table => Some("div"),
                                "tbody" | "thead" | "tfoot" if layout_table => None,
                                "thead" | "tfoot" => Some("tbody"),
                                "hr" | "wbr" => Some("br"),
                                "strike" => Some("s"),
                                "p" => Some("p"),
                                "div" => Some("div"),
                                "h1" => Some("h1"),
                                "h2" => Some("h2"),
                                "h3" => Some("h3"),
                                "h4" => Some("h4"),
                                "h5" => Some("h5"),
                                "h6" => Some("h6"),
                                "br" => Some("br"),
                                "strong" => Some("strong"),
                                "b" => Some("b"),
                                "em" => Some("em"),
                                "i" => Some("i"),
                                "u" => Some("u"),
                                "s" => Some("s"),
                                "del" => Some("del"),
                                "code" => Some("code"),
                                "pre" => Some("pre"),
                                "blockquote" => Some("blockquote"),
                                "ul" => Some("ul"),
                                "ol" => Some("ol"),
                                "li" => Some("li"),
                                "table" => Some("table"),
                                "tbody" => Some("tbody"),
                                "tr" => Some("tr"),
                                "td" => Some("td"),
                                "th" => Some("th"),
                                "span" => Some("span"),
                                "caption" => Some("caption"),
                                _ => None,
                            };
                            (direction, tag, table_layout, false, None, link)
                        }
                    }
                    _ => (direction, None, layout_table, false, None, None),
                };

                if let Some(alt) = image_alt {
                    push_reader_text(&mut output, &alt)?;
                }
                if drop_subtree {
                    continue;
                }

                let mut emitted_tag = tag;
                if let Some(tag) = tag {
                    if matches!(tag, "br") {
                        push_reader(&mut output, "<br>")?;
                    } else {
                        push_reader(&mut output, "<")?;
                        push_reader(&mut output, tag)?;
                        if let Some(direction) = direction {
                            push_reader(&mut output, " dir=\"")?;
                            push_reader(&mut output, direction.as_str())?;
                            push_reader(&mut output, "\"")?;
                        }
                        if tag == "a" {
                            if let Some(url) = link.as_deref() {
                                push_reader(&mut output, " href=\"")?;
                                push_reader_attr(&mut output, url)?;
                                push_reader(&mut output, "\"")?;
                            }
                        }
                        push_reader(&mut output, ">")?;
                        if matches!(tag, "hr" | "img" | "input" | "meta" | "link") {
                            emitted_tag = None;
                        }
                    }
                }

                if let Some(tag) = emitted_tag.filter(|tag| *tag != "br") {
                    pending.push(ReaderWalk::Exit(tag));
                }
                let children = node.children.borrow();
                if pending.len().saturating_add(children.len()) > MAX_READER_DOM_NODES * 2 {
                    return Err(());
                }
                pending.extend(children.iter().rev().map(|child| ReaderWalk::Enter {
                    node: child.clone(),
                    depth: depth + 1,
                    direction,
                    layout_table,
                }));
            }
        }
    }

    Ok(Some(output))
}

fn drops_reader_subtree(name: &str) -> bool {
    matches!(
        name,
        "script"
            | "style"
            | "template"
            | "head"
            | "title"
            | "meta"
            | "link"
            | "base"
            | "form"
            | "input"
            | "button"
            | "select"
            | "textarea"
            | "option"
            | "optgroup"
            | "datalist"
            | "iframe"
            | "frame"
            | "frameset"
            | "object"
            | "embed"
            | "applet"
            | "svg"
            | "math"
            | "video"
            | "audio"
            | "source"
            | "track"
            | "canvas"
    )
}

fn is_data_table(table: &Handle) -> bool {
    let NodeData::Element { attrs, .. } = &table.data else {
        return false;
    };
    if attrs.borrow().iter().any(|attribute| {
        attribute.name.local.as_ref() == "role"
            && matches!(
                attribute.value.trim().to_ascii_lowercase().as_str(),
                "presentation" | "none"
            )
    }) {
        return false;
    }

    let mut pending = table
        .children
        .borrow()
        .iter()
        .rev()
        .cloned()
        .collect::<Vec<_>>();
    let mut rows = 0usize;
    let mut widest_row = 0usize;
    let mut has_header = false;
    let mut has_caption = false;
    let mut visited = 0usize;
    while let Some(node) = pending.pop() {
        visited += 1;
        if visited > MAX_READER_DOM_NODES {
            return false;
        }
        let NodeData::Element { name, .. } = &node.data else {
            continue;
        };
        match name.local.as_ref() {
            "table" => continue,
            "caption" => has_caption = true,
            "tr" => {
                rows += 1;
                let mut cells = 0usize;
                for child in node.children.borrow().iter() {
                    if let NodeData::Element { name, .. } = &child.data {
                        match name.local.as_ref() {
                            "td" => cells += 1,
                            "th" => {
                                cells += 1;
                                has_header = true;
                            }
                            _ => {}
                        }
                    }
                }
                widest_row = widest_row.max(cells);
            }
            _ => pending.extend(node.children.borrow().iter().rev().cloned()),
        }
    }

    has_header || has_caption || (rows >= 2 && widest_row >= 2)
}

/// Text of an element, at most `limit` bytes (None when longer).
fn bounded_text(node: &Handle, limit: usize) -> Option<String> {
    let mut out = String::new();
    let mut stack = vec![node.clone()];
    while let Some(next) = stack.pop() {
        match &next.data {
            NodeData::Text { contents } => {
                out.push_str(&contents.borrow());
                if out.len() > limit {
                    return None;
                }
            }
            NodeData::Element { name, .. }
                if matches!(name.local.as_ref(), "style" | "script" | "head" | "title") => {}
            _ => {
                if matches!(&next.data, NodeData::Element { name, .. } if matches!(name.local.as_ref(), "br" | "p" | "div"))
                {
                    out.push('\n');
                }
                for child in next.children.borrow().iter().rev() {
                    stack.push(child.clone());
                }
            }
        }
    }
    Some(out)
}

/// The first `limit` bytes of an element's text.
fn leading_text(node: &Handle, limit: usize) -> String {
    let mut out = String::new();
    let mut stack = vec![node.clone()];
    while let Some(next) = stack.pop() {
        if out.len() >= limit {
            break;
        }
        match &next.data {
            NodeData::Text { contents } => out.push_str(&contents.borrow()),
            NodeData::Element { name, .. }
                if matches!(name.local.as_ref(), "style" | "script" | "head" | "title") => {}
            _ => {
                for child in next.children.borrow().iter().rev() {
                    stack.push(child.clone());
                }
            }
        }
    }
    out
}

/// A localized reply attribution ("On … wrote:") or separator line.
pub fn is_attribution_line(line: &str) -> bool {
    let line = line
        .trim()
        .trim_matches(['\u{200e}', '\u{200f}', '\u{a0}'])
        .trim();
    if line.is_empty() || line.len() > 400 {
        return false;
    }
    let lower = line.to_lowercase();
    let squashed: String = lower.chars().filter(|c| !c.is_whitespace()).collect();
    if squashed.contains("-----originalmessage-----")
        || squashed.contains("-----ursprünglichenachricht-----")
        || squashed.contains("-----messaged'origine-----")
        || squashed.contains("-----mensajeoriginal-----")
        || squashed.contains("-----הודעהמקורית-----")
    {
        return true;
    }
    let ends = |suffixes: &[&str]| suffixes.iter().any(|s| lower.trim_end().ends_with(s));
    (lower.starts_with("on ") && ends(&["wrote:", "wrote :"]))
        || (lower.starts_with("le ") && ends(&["a écrit :", "a écrit:"]))
        || (lower.starts_with("am ") && lower.contains("schrieb") && lower.ends_with(':'))
        || (lower.starts_with("el ") && ends(&["escribió:", "escribió :"]))
        || (lower.starts_with("il ") && ends(&["ha scritto:", "ha scritto :"]))
        || (lower.starts_with("op ") && lower.contains("schreef") && lower.ends_with(':'))
        || (lower.starts_with("em ") && ends(&["escreveu:", "escreveu :"]))
        || (lower.starts_with("w dniu ") && lower.contains("napisał") && lower.ends_with(':'))
        || (lower.contains("написал") && lower.ends_with(':'))
        || ((lower.contains("כתב") || lower.contains("כתבה")) && lower.ends_with(':'))
        || (lower.contains("كتب") && lower.ends_with(':'))
        || (lower.contains("のメッセージ") && lower.ends_with(':'))
}

fn has_class(attrs: &[html5ever::Attribute], wanted: &[&str]) -> bool {
    attrs.iter().any(|a| {
        a.name.local.as_ref() == "class"
            && a.value
                .split_whitespace()
                .any(|c| wanted.iter().any(|w| c.eq_ignore_ascii_case(w)))
    })
}

fn attr_is(attrs: &[html5ever::Attribute], name: &str, wanted: &[&str]) -> bool {
    attrs.iter().any(|a| {
        a.name.local.as_ref() == name
            && wanted
                .iter()
                .any(|w| a.value.trim().eq_ignore_ascii_case(w))
    })
}

/// The quoted history: the first client marker after some authored text,
/// plus everything that follows it in document order.
fn history_nodes(root: &Handle) -> HashSet<usize> {
    // Document-order walk, counting authored text before each element.
    let mut stack = vec![(root.clone(), 0usize)];
    let mut authored = 0usize;
    let mut boundary: Option<Handle> = None;
    let mut visited = 0usize;
    while let Some((node, depth)) = stack.pop() {
        visited += 1;
        if visited > MAX_READER_DOM_NODES || depth > MAX_READER_DOM_DEPTH {
            return HashSet::new();
        }
        match &node.data {
            NodeData::Text { contents } => {
                authored += contents.borrow().trim().chars().count();
                continue;
            }
            NodeData::Element { name, attrs, .. } => {
                let tag = name.local.as_ref();
                if matches!(tag, "style" | "script" | "head" | "title") {
                    continue;
                }
                let attrs = attrs.borrow();
                let marker = has_class(
                    &attrs,
                    &[
                        "gmail_quote",
                        "gmail_quote_container",
                        "gmail_attr",
                        "moz-cite-prefix",
                        "yahoo_quoted",
                        "protonmail_quote",
                        "zmail_extra",
                        "OutlookMessageHeader",
                        "x_gmail_quote",
                        "ms-outlook-mobile-reference-message",
                    ],
                ) || attr_is(
                    &attrs,
                    "id",
                    &[
                        "divRplyFwdMsg",
                        "x_divRplyFwdMsg",
                        "appendonsend",
                        "mail-editor-reference-message-container",
                        "stopSpelling",
                    ],
                ) || (tag == "blockquote" && attr_is(&attrs, "type", &["cite"]))
                    || (matches!(tag, "div" | "p" | "span" | "font" | "td")
                        && bounded_text(&node, 400).is_some_and(|text| {
                            let lines: Vec<&str> = text
                                .lines()
                                .map(str::trim)
                                .filter(|l| !l.is_empty())
                                .collect();
                            match lines.as_slice() {
                                [only] => is_attribution_line(only),
                                [first, rest @ ..] => {
                                    // Outlook header block: From + Sent/Date + Subject.
                                    let low = |l: &str| l.to_lowercase();
                                    let from = ["from:", "von:", "de:", "מאת:", "da:", "van:"]
                                        .iter()
                                        .any(|p| low(first).starts_with(p));
                                    from && rest.iter().any(|l| {
                                        [
                                            "sent:",
                                            "date:",
                                            "gesendet:",
                                            "envoyé:",
                                            "enviado:",
                                            "נשלח:",
                                            "datum:",
                                        ]
                                        .iter()
                                        .any(|p| low(l).starts_with(p))
                                    }) && rest.iter().any(|l| {
                                        [
                                            "subject:",
                                            "betreff:",
                                            "objet:",
                                            "asunto:",
                                            "נושא:",
                                            "oggetto:",
                                            "onderwerp:",
                                        ]
                                        .iter()
                                        .any(|p| low(l).starts_with(p))
                                    })
                                }
                                _ => false,
                            }
                        }));
                if marker && authored > 0 {
                    // A forward keeps its content visible.
                    let lead = leading_text(&node, 300).to_lowercase();
                    let forward =
                        lead.contains("forwarded message") || lead.contains("begin forwarded");
                    if !forward {
                        boundary = Some(node.clone());
                        break;
                    }
                }
            }
            _ => {}
        }
        for child in node.children.borrow().iter().rev() {
            stack.push((child.clone(), depth + 1));
        }
    }
    let Some(boundary) = boundary else {
        return HashSet::new();
    };
    // The boundary, its following siblings, and the following siblings of
    // every ancestor: the rest of the document.
    let mut hidden = HashSet::new();
    hidden.insert(Rc::as_ptr(&boundary) as usize);
    let mut current = boundary;
    loop {
        let parent = current.parent.take();
        current.parent.set(parent.clone());
        let Some(parent) = parent.and_then(|weak| weak.upgrade()) else {
            break;
        };
        let children = parent.children.borrow();
        if let Some(index) = children
            .iter()
            .position(|child| Rc::ptr_eq(child, &current))
        {
            for sibling in &children[index + 1..] {
                hidden.insert(Rc::as_ptr(sibling) as usize);
            }
        }
        drop(children);
        if matches!(&parent.data, NodeData::Document) {
            break;
        }
        current = parent;
    }
    hidden
}

fn trailing_blockquotes(root: &Handle) -> Result<HashSet<usize>, ()> {
    let mut container = root.clone();
    let mut visited = 0usize;
    for _ in 0..MAX_READER_DOM_DEPTH {
        let child = container
            .children
            .borrow()
            .iter()
            .rev()
            .find(|child| match &child.data {
                NodeData::Text { contents } => !contents.borrow().trim().is_empty(),
                NodeData::Comment { .. } | NodeData::Doctype { .. } => false,
                _ => true,
            })
            .cloned();
        let Some(child) = child else {
            return Ok(HashSet::new());
        };
        visited += 1;
        if visited > MAX_READER_DOM_NODES {
            return Err(());
        }
        let NodeData::Element { name, .. } = &child.data else {
            return Ok(HashSet::new());
        };
        if name.local.as_ref() == "blockquote" {
            let mut quotes = HashSet::new();
            quotes.insert(Rc::as_ptr(&child) as usize);
            let children = container.children.borrow();
            if let Some(index) = children.iter().position(|node| Rc::ptr_eq(node, &child)) {
                for sibling in children[..index].iter().rev() {
                    match &sibling.data {
                        NodeData::Text { contents } if contents.borrow().trim().is_empty() => {
                            continue;
                        }
                        NodeData::Comment { .. } => continue,
                        NodeData::Element { name, .. } if name.local.as_ref() == "blockquote" => {
                            quotes.insert(Rc::as_ptr(sibling) as usize);
                        }
                        _ => break,
                    }
                }
            }
            return Ok(quotes);
        }
        let wrapper = matches!(
            name.local.as_ref(),
            "html" | "body" | "div" | "section" | "article" | "main" | "aside"
        );
        if !wrapper {
            return Ok(HashSet::new());
        }
        container = child;
    }
    Err(())
}

fn push_reader(output: &mut String, value: &str) -> Result<(), ()> {
    if output.len().saturating_add(value.len()) > MAX_READER_HTML_BYTES {
        return Err(());
    }
    output.push_str(value);
    Ok(())
}

fn push_reader_text(output: &mut String, value: &str) -> Result<(), ()> {
    push_reader_escaped(output, value, false)
}

fn push_reader_attr(output: &mut String, value: &str) -> Result<(), ()> {
    push_reader_escaped(output, value, true)
}

fn push_reader_escaped(output: &mut String, value: &str, attribute: bool) -> Result<(), ()> {
    let mut start = 0usize;
    for (index, character) in value.char_indices() {
        let entity = match character {
            '&' => Some("&amp;"),
            '<' => Some("&lt;"),
            '>' => Some("&gt;"),
            '"' if attribute => Some("&quot;"),
            _ => None,
        };
        if let Some(entity) = entity {
            push_reader(output, &value[start..index])?;
            push_reader(output, entity)?;
            start = index + character.len_utf8();
        }
    }
    push_reader(output, &value[start..])
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MailLink {
    pub label: String,
    pub url: String,
}

pub fn extract_links(html: &str) -> Vec<MailLink> {
    // ponytail: oversized mail remains readable as text; parse links up to 2 MiB.
    if html.len() > 2 * 1024 * 1024 {
        return Vec::new();
    }
    let dom = html5ever::parse_document(RcDom::default(), Default::default()).one(html);
    let mut pending = vec![dom.document.clone()];
    let mut links = Vec::new();
    while let Some(node) = pending.pop() {
        if let NodeData::Element { name, attrs, .. } = &node.data {
            if matches!(name.local.as_ref(), "script" | "style" | "template") {
                continue;
            }
            if name.local.as_ref() == "a" {
                if let Some(attr) = attrs
                    .borrow()
                    .iter()
                    .find(|a| a.name.local.as_ref() == "href")
                {
                    let url = attr.value.trim().to_string();
                    if safe_browser_url(&url)
                        && !links.iter().any(|link: &MailLink| link.url == url)
                    {
                        let label = anchor_text(&node);
                        links.push(MailLink {
                            label: if label.is_empty() { url.clone() } else { label },
                            url,
                        });
                        if links.len() == 32 {
                            break;
                        }
                    }
                }
            }
        }
        pending.extend(node.children.borrow().iter().rev().cloned());
    }
    links
}

pub fn safe_browser_url(url: &str) -> bool {
    url.len() <= 4096
        && !url.chars().any(char::is_control)
        && glib::Uri::parse(url, glib::UriFlags::NONE).is_ok_and(|uri| {
            matches!(uri.scheme().as_str(), "http" | "https")
                && uri.host().is_some_and(|host| !host.is_empty())
                && uri.userinfo().is_none()
        })
}

fn anchor_text(node: &Handle) -> String {
    let mut pending = vec![node.clone()];
    let mut text = String::new();
    while let Some(node) = pending.pop() {
        match &node.data {
            NodeData::Text { contents } => text.extend(
                contents
                    .borrow()
                    .chars()
                    .take(120usize.saturating_sub(text.chars().count())),
            ),
            NodeData::Element { name, .. }
                if matches!(name.local.as_ref(), "script" | "style" | "template") =>
            {
                continue;
            }
            _ => {}
        }
        if text.chars().count() >= 120 {
            break;
        }
        pending.extend(node.children.borrow().iter().rev().cloned());
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semantic_reader_omits_hidden_preheaders_without_hiding_visible_prose() {
        let html = reader_html(
            "<div style=' DISPLAY : none !important'>Duplicate preheader</div><p hidden>Hidden fallback</p><div style='mso-hide:all'>Outlook preheader</div><p style='color:red'>Visible reply</p>",
        );
        assert!(!html.contains("preheader"));
        assert!(!html.contains("Hidden fallback"));
        assert!(html.contains("Visible reply"));
        assert!(reader_html("<p style='display:block'>Visible</p>").contains("Visible"));
    }
    #[test]
    fn keeps_cta_destination_and_decodes_entities_without_fetching_images() {
        assert!(safe_browser_url("https://example.com/login?a=1&b=2"));
        let links = extract_links(
            r#"<img src="https://tracker.example/pixel"><a href="https://example.com/login?a=1&amp;b=2">Sign <b>in</b></a>"#,
        );
        assert_eq!(
            links,
            vec![MailLink {
                label: "Sign in".into(),
                url: "https://example.com/login?a=1&b=2".into()
            }]
        );
    }

    #[test]
    fn rejects_executable_relative_and_credential_urls() {
        for url in [
            "javascript:alert(1)",
            "file:///tmp/private",
            "data:text/html,test",
            "//example.com",
            "/login",
            "https://u:p@example.com",
            "https://example.com/\n",
        ] {
            assert!(!safe_browser_url(url), "{url}");
        }
        assert!(extract_links(r#"<script><a href="https://example.com">hidden</a></script><a href="javascript:alert(1)">bad</a>"#).is_empty());
    }

    #[test]
    fn deduplicates_and_bounds_link_count_and_labels() {
        let html = (0..50)
            .map(|i| format!("<a href='https://example.com/{i}'>{}</a>", "a".repeat(500)))
            .collect::<String>();
        let links = extract_links(&html);
        assert_eq!(links.len(), 32);
        assert!(links.iter().all(|link| link.label.len() <= 120));
        assert_eq!(
            extract_links("<a href='https://example.com'>a</a><a href='https://example.com'>b</a>")
                .len(),
            1
        );
        assert!(extract_links(&" ".repeat(2 * 1024 * 1024 + 1)).is_empty());
    }

    #[test]
    fn reader_keeps_semantic_formatting_and_safe_links_but_drops_email_styles() {
        let html = reader_html(
            r#"<html dir="RTL"><head><title>hidden title</title><style>.x{color:red}</style></head><body><h2 align="center" style="font-size:90px;color:red">שלום</h2><p dir="ltr">Hi <strong>there</strong>, <em>friend</em>. <a href="https://example.com/path?a=1&amp;b=2" title="ignored" style="color:red">Open</a> <a href="javascript:alert(1)">bad link</a><img src="https://tracker.example/pixel" alt="Logo &amp; label"></p><script>secret()</script></body></html>"#,
        );
        assert!(html.contains("<h2 dir=\"rtl\">שלום</h2>"));
        assert!(html.contains("<p dir=\"ltr\">Hi "));
        assert!(html.contains("<strong dir=\"ltr\">there</strong>"));
        assert!(html.contains("<em dir=\"ltr\">friend</em>"));
        assert!(
            html.contains("<a dir=\"ltr\" href=\"https://example.com/path?a=1&amp;b=2\">Open</a>")
        );
        assert!(html.contains("Logo &amp; label"));
        for removed in [
            "font-size",
            "color:",
            "align=",
            "javascript:",
            "tracker.example",
            "hidden title",
            "secret()",
            "title=",
        ] {
            assert!(!html.contains(removed), "unexpected {removed} in {html}");
        }
    }

    #[test]
    fn reader_preserves_lists_quotes_preformatted_text_and_real_tables() {
        let html = reader_html(
            "<ol><li>First</li><li>Second</li></ol><blockquote><p>Quoted</p></blockquote><pre>  one\n\ttwo &amp; &lt;</pre><table role='presentation'><tr><td>left</td><td>right</td></tr></table><table><tr><td>single cell</td></tr></table><table><tr><th>Name</th><th>Value</th></tr><tr><td>A</td><td>B</td></tr></table>",
        );
        assert!(html.contains("<ol><li>First</li><li>Second</li></ol>"));
        assert!(html.contains("<blockquote><p>Quoted</p></blockquote>"));
        assert!(html.contains("<pre>  one\n\ttwo &amp; &lt;</pre>"));
        assert!(!html.contains("role="));
        assert_eq!(html.matches("<table>").count(), 1);
        assert!(html.contains("left"));
        assert!(html.contains("right"));
        assert!(html.contains("<div>single cell</div>"));
    }

    #[test]
    fn reader_quote_toggle_removes_only_a_trailing_blockquote() {
        let html = reader_html("<p>My reply</p><blockquote><p>Earlier message</p></blockquote>");
        let without_quote = reader_html_without_quote(&html).unwrap();
        assert!(without_quote.contains("My reply"));
        assert!(!without_quote.contains("Earlier message"));
        assert!(reader_html_without_quote("<p>No quote</p>").is_none());
    }

    #[test]
    fn history_markers_from_major_clients_fold_from_marker_to_end() {
        let gmail = r#"<div dir="ltr">Sounds good, ship it.</div><br><div class="gmail_quote"><div dir="ltr" class="gmail_attr">On Mon, Nov 16, 2026 at 9:00 AM Ada &lt;ada@x.test&gt; wrote:<br></div><blockquote class="gmail_quote">Can we ship?</blockquote></div>"#;
        let out = reader_html_without_history(gmail).unwrap();
        assert!(
            out.contains("Sounds good") && !out.contains("wrote:") && !out.contains("Can we ship"),
            "{out}"
        );

        let outlook = r#"<div>Thanks!</div><hr><div id="divRplyFwdMsg"><b>From:</b> Bob<br><b>Sent:</b> Monday<br><b>Subject:</b> Hi</div><div>Old body</div>"#;
        let out = reader_html_without_history(outlook).unwrap();
        assert!(
            out.contains("Thanks") && !out.contains("Old body") && !out.contains("Sent:"),
            "{out}"
        );

        let apple = r#"<div>Yes.</div><div><br><blockquote type="cite"><div>On 16 Nov 2026, at 09:00, Ada wrote:</div><div>Question?</div></blockquote></div>"#;
        assert!(!reader_html_without_history(apple)
            .unwrap()
            .contains("Question"));

        let french = r#"<p>D'accord.</p><p>Le lun. 16 nov. 2026 à 09:00, Ada a écrit :</p><blockquote>Question ?</blockquote>"#;
        let out = reader_html_without_history(french).unwrap();
        assert!(
            out.contains("accord") && !out.contains("a écrit") && !out.contains("Question"),
            "{out}"
        );

        let raw = raw_html_without_history(gmail).unwrap();
        assert!(
            raw.contains("Sounds good") && !raw.contains("Can we ship"),
            "{raw}"
        );

        let desktop = r#"<p>See below.</p><div style="border-top:solid #E1E1E1 1pt"><p><b>From:</b> Bob<br><b>Sent:</b> Mon<br><b>To:</b> Me<br><b>Subject:</b> Plan</p></div><p>Old plan</p>"#;
        assert!(!reader_html_without_history(desktop)
            .unwrap()
            .contains("Old plan"));
    }

    #[test]
    fn forwards_and_messages_without_history_are_left_whole() {
        assert!(reader_html_without_history("<p>Just a note.</p>").is_none());
        let bare_forward = r#"<div class="gmail_quote">---------- Forwarded message ---------<br>From: Ada</div><p>Body</p>"#;
        assert!(reader_html_without_history(bare_forward).is_none());
        let noted_forward = r#"<p>FYI</p><div class="gmail_quote"><div class="gmail_attr">---------- Forwarded message ---------<br>From: Ada</div><p>Body</p></div>"#;
        assert!(reader_html_without_history(noted_forward).is_none());
        // Prose that merely mentions "wrote:" mid-paragraph is not a marker.
        assert!(reader_html_without_history(
            "<p>Hi</p><p>She wrote: the plan is fine, and more text follows here.</p>"
        )
        .is_none());

        let html = reader_html(
            "<p>Reply</p><blockquote>First quote</blockquote><blockquote>Older quote</blockquote>",
        );
        let without_quotes = reader_html_without_quote(&html).unwrap();
        assert!(without_quotes.contains("Reply"));
        assert!(!without_quotes.contains("First quote"));
        assert!(!without_quotes.contains("Older quote"));
    }

    #[test]
    fn reader_returns_bounded_fallback_instead_of_truncated_markup() {
        let expanded = reader_html(&"&".repeat(600_000));
        assert_eq!(expanded, READER_HTML_LIMIT_MESSAGE);
        assert_eq!(
            reader_html(&"<b>x</b>".repeat(MAX_READER_DOM_NODES / 2 + 100)),
            READER_HTML_LIMIT_MESSAGE
        );
        assert_eq!(
            reader_html(&" ".repeat(MAX_READER_HTML_BYTES + 1)),
            READER_HTML_LIMIT_MESSAGE
        );
    }
}
