//! Reusable fancy email signatures & rich Markdown-to-HTML email composer serializer.
//!
//! Persists signatures in `~/.config/megamail/signatures.json` with per-account defaults,
//! tasteful email-client-safe inline CSS templates, and clean plain-text fallbacks.

use std::collections::HashMap;
use std::io::Read as _;
use std::path::Path;

use serde::{Deserialize, Serialize};

const FILE: &str = "signatures.json";
const MAX_BYTES: u64 = 512 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignatureStyle {
    Minimal,
    #[default]
    AccentBar,
    ExecutiveCard,
}

impl SignatureStyle {
    pub const ALL: [SignatureStyle; 3] = [
        SignatureStyle::Minimal,
        SignatureStyle::AccentBar,
        SignatureStyle::ExecutiveCard,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SignatureStyle::Minimal => "Minimal",
            SignatureStyle::AccentBar => "Accent Bar",
            SignatureStyle::ExecutiveCard => "Executive Card",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EmailSignature {
    pub id: String,
    pub name: String,
    pub style: SignatureStyle,
    pub full_name: String,
    pub role: String,
    pub company: String,
    pub website: String,
    pub tagline: String,
    pub accent_hex: String,
}

impl Default for EmailSignature {
    fn default() -> Self {
        Self {
            id: "sig-accent".into(),
            name: "Studio Accent".into(),
            style: SignatureStyle::AccentBar,
            full_name: String::new(),
            role: String::new(),
            company: String::new(),
            website: String::new(),
            tagline: String::new(),
            accent_hex: "#4F46E5".into(),
        }
    }
}

impl EmailSignature {
    /// Clean email-client-safe inline-CSS HTML signature block.
    pub fn to_html(&self) -> String {
        let name = escape_html(self.full_name.trim());
        let role = escape_html(self.role.trim());
        let company = escape_html(self.company.trim());
        let website = self.website.trim();
        let tagline = escape_html(self.tagline.trim());
        let accent = sanitize_hex(&self.accent_hex);

        let role_line = match (role.is_empty(), company.is_empty()) {
            (false, false) => format!("{role} · {company}"),
            (false, true) => role,
            (true, false) => company,
            (true, true) => String::new(),
        };

        let link_html = if !website.is_empty() {
            let href = if website.starts_with("https://") || website.starts_with("http://") {
                website.to_owned()
            } else {
                format!("https://{website}")
            };
            let display = website
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .trim_end_matches('/');
            format!(
                "<div style=\"margin-top:4px;\"><a href=\"{}\" style=\"color:{accent};text-decoration:none;font-weight:500;\">{}</a></div>",
                escape_html(&href),
                escape_html(display),
            )
        } else {
            String::new()
        };

        let tagline_html = if !tagline.is_empty() {
            format!("<div style=\"margin-top:6px;font-size:12px;color:#71717A;font-style:italic;\">{tagline}</div>")
        } else {
            String::new()
        };

        let role_html = if !role_line.is_empty() {
            format!("<div style=\"font-size:13px;color:#52525B;margin-top:2px;\">{role_line}</div>")
        } else {
            String::new()
        };

        match self.style {
            SignatureStyle::Minimal => format!(
                "<div style=\"margin-top:20px;padding-top:12px;border-top:1px solid #E4E4E7;font-family:-apple-system,BlinkMacSystemFont,'Inter',sans-serif;font-size:13.5px;line-height:1.45;color:#18181B;\">\
                 <div style=\"font-weight:600;\">{name}</div>\
                 {role_html}{link_html}{tagline_html}\
                 </div>"
            ),
            SignatureStyle::AccentBar => format!(
                "<div style=\"margin-top:20px;padding:6px 0 6px 14px;border-left:3px solid {accent};font-family:-apple-system,BlinkMacSystemFont,'Inter',sans-serif;font-size:13.5px;line-height:1.45;color:#18181B;\">\
                 <div style=\"font-weight:700;font-size:14.5px;color:#18181B;\">{name}</div>\
                 {role_html}{link_html}{tagline_html}\
                 </div>"
            ),
            SignatureStyle::ExecutiveCard => format!(
                "<div style=\"margin-top:20px;padding:14px 16px;background-color:#F8FAFC;border:1px solid #E2E8F0;border-left:4px solid {accent};border-radius:10px;font-family:-apple-system,BlinkMacSystemFont,'Inter',sans-serif;font-size:13.5px;line-height:1.45;color:#0F172A;\">\
                 <div style=\"font-weight:700;font-size:15px;color:#0F172A;\">{name}</div>\
                 {role_html}{link_html}{tagline_html}\
                 </div>"
            ),
        }
    }

    /// Clean plain-text signature fallback (`text/plain`).
    pub fn to_plain_text(&self) -> String {
        let mut lines = vec!["--".to_owned()];
        if !self.full_name.trim().is_empty() {
            lines.push(self.full_name.trim().to_owned());
        }
        let role_line = match (self.role.trim().is_empty(), self.company.trim().is_empty()) {
            (false, false) => format!("{} · {}", self.role.trim(), self.company.trim()),
            (false, true) => self.role.trim().to_owned(),
            (true, false) => self.company.trim().to_owned(),
            (true, true) => String::new(),
        };
        if !role_line.is_empty() {
            lines.push(role_line);
        }
        if !self.website.trim().is_empty() {
            lines.push(self.website.trim().to_owned());
        }
        if !self.tagline.trim().is_empty() {
            lines.push(self.tagline.trim().to_owned());
        }
        lines.join("\n")
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SignatureStore {
    pub signatures: Vec<EmailSignature>,
    pub default_for_account: HashMap<String, String>,
}

impl SignatureStore {
    pub fn load_or_seed(primary_name: &str, primary_domain: &str) -> Self {
        let loaded = megamail_core::config::config_base()
            .map(|dir| Self::load_from(&dir.join(FILE)))
            .unwrap_or_default();
        if !loaded.signatures.is_empty() {
            return loaded;
        }
        Self::seeded(primary_name, primary_domain)
    }

    pub fn seeded(primary_name: &str, primary_domain: &str) -> Self {
        let display_name = if primary_name.trim().is_empty() {
            "Daniel".to_owned()
        } else {
            primary_name.trim().to_owned()
        };
        let site = if primary_domain.is_empty()
            || matches!(
                primary_domain,
                "gmail.com" | "outlook.com" | "icloud.com" | "yahoo.com" | "proton.me"
            )
        {
            String::new()
        } else {
            primary_domain.to_owned()
        };

        Self {
            signatures: vec![
                EmailSignature {
                    id: "sig-accent".into(),
                    name: "Studio Accent".into(),
                    style: SignatureStyle::AccentBar,
                    full_name: display_name.clone(),
                    role: "Founder & Audio Engineer".into(),
                    company: String::new(),
                    website: site.clone(),
                    tagline: String::new(),
                    accent_hex: "#4F46E5".into(),
                },
                EmailSignature {
                    id: "sig-executive".into(),
                    name: "Executive Card".into(),
                    style: SignatureStyle::ExecutiveCard,
                    full_name: display_name.clone(),
                    role: "Creative Director".into(),
                    company: String::new(),
                    website: site.clone(),
                    tagline: "Sent via MegaMail".into(),
                    accent_hex: "#1473E6".into(),
                },
                EmailSignature {
                    id: "sig-minimal".into(),
                    name: "Minimal Sign-off".into(),
                    style: SignatureStyle::Minimal,
                    full_name: display_name,
                    role: String::new(),
                    company: String::new(),
                    website: site,
                    tagline: String::new(),
                    accent_hex: "#0F766E".into(),
                },
            ],
            default_for_account: HashMap::new(),
        }
    }

    pub fn load_from(path: &Path) -> Self {
        let mut bytes = Vec::new();
        let ok = std::fs::File::open(path)
            .and_then(|f| f.take(MAX_BYTES).read_to_end(&mut bytes))
            .is_ok();
        if !ok {
            return Self::default();
        }
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = megamail_core::config::config_base()
            .ok_or_else(|| "Signature config directory unavailable.".to_owned())?;
        self.save_to(&dir.join(FILE))
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Could not encode signatures: {e}"))?;
        megamail_core::config::write_private_file(path, &json)
            .map_err(|e| format!("Could not save signatures: {e}"))
    }

    pub fn get(&self, id: &str) -> Option<&EmailSignature> {
        self.signatures.iter().find(|s| s.id == id)
    }

    pub fn default_for(&self, account_id: &str) -> Option<&EmailSignature> {
        if let Some(id) = self.default_for_account.get(account_id) {
            if id.is_empty() {
                return None;
            }
            if let Some(sig) = self.get(id) {
                return Some(sig);
            }
        }
        self.signatures.first()
    }

    pub fn upsert(&mut self, sig: EmailSignature) {
        if let Some(existing) = self.signatures.iter_mut().find(|s| s.id == sig.id) {
            *existing = sig;
        } else {
            self.signatures.push(sig);
        }
    }

    pub fn delete(&mut self, id: &str) {
        self.signatures.retain(|s| s.id != id);
        self.default_for_account.retain(|_, v| v != id);
    }
}

/// Convert composer rich-markdown body + optional fancy signature into clean multipart HTML.
pub fn compose_body_to_html(body: &str, signature: Option<&EmailSignature>) -> String {
    let mut html = String::with_capacity(body.len() + 512);
    html.push_str(
        "<div style=\"font-family:-apple-system,BlinkMacSystemFont,'Inter','Segoe UI',sans-serif;font-size:14.5px;line-height:1.6;color:#18181B;\">",
    );

    let mut in_ul = false;
    let mut in_quote = false;
    let mut para_buf: Vec<String> = Vec::new();

    let flush_para = |buf: &mut Vec<String>, out: &mut String| {
        if !buf.is_empty() {
            out.push_str("<p style=\"margin:0 0 10px 0;\">");
            out.push_str(&buf.join("<br>"));
            out.push_str("</p>");
            buf.clear();
        }
    };

    for raw in body.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            flush_para(&mut para_buf, &mut html);
            if in_ul {
                html.push_str("</ul>");
                in_ul = false;
            }
            if in_quote {
                html.push_str("</blockquote>");
                in_quote = false;
            }
            continue;
        }
        if trimmed == "---" || trimmed == "***" {
            flush_para(&mut para_buf, &mut html);
            if in_ul {
                html.push_str("</ul>");
                in_ul = false;
            }
            if in_quote {
                html.push_str("</blockquote>");
                in_quote = false;
            }
            html.push_str("<hr style=\"border:0;border-top:1px solid #E4E4E7;margin:14px 0;\">");
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("## ") {
            flush_para(&mut para_buf, &mut html);
            if in_ul {
                html.push_str("</ul>");
                in_ul = false;
            }
            html.push_str(&format!(
                "<h3 style=\"margin:14px 0 6px 0;font-size:16px;font-weight:700;\">{}</h3>",
                render_inline_md(rest)
            ));
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("# ") {
            flush_para(&mut para_buf, &mut html);
            if in_ul {
                html.push_str("</ul>");
                in_ul = false;
            }
            html.push_str(&format!(
                "<h2 style=\"margin:14px 0 8px 0;font-size:19px;font-weight:700;\">{}</h2>",
                render_inline_md(rest)
            ));
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            flush_para(&mut para_buf, &mut html);
            if in_quote {
                html.push_str("</blockquote>");
                in_quote = false;
            }
            if !in_ul {
                html.push_str("<ul style=\"margin:0 0 10px 0;padding-left:20px;\">");
                in_ul = true;
            }
            html.push_str(&format!("<li>{}</li>", render_inline_md(rest)));
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('>') {
            flush_para(&mut para_buf, &mut html);
            if in_ul {
                html.push_str("</ul>");
                in_ul = false;
            }
            if !in_quote {
                html.push_str(
                    "<blockquote style=\"margin:8px 0;padding:4px 12px;border-left:3px solid #D4D4D8;color:#52525B;\">",
                );
                in_quote = true;
            } else {
                html.push_str("<br>");
            }
            html.push_str(&render_inline_md(rest.trim_start()));
            continue;
        }

        if in_ul {
            html.push_str("</ul>");
            in_ul = false;
        }
        if in_quote {
            html.push_str("</blockquote>");
            in_quote = false;
        }
        para_buf.push(render_inline_md(raw));
    }

    flush_para(&mut para_buf, &mut html);
    if in_ul {
        html.push_str("</ul>");
    }
    if in_quote {
        html.push_str("</blockquote>");
    }

    if let Some(sig) = signature {
        html.push_str(&sig.to_html());
    }
    html.push_str("</div>");
    html
}

/// Compose final `text/plain` body appending plain signature when present.
pub fn compose_body_to_plain(body: &str, signature: Option<&EmailSignature>) -> String {
    let trimmed = body.trim_end();
    match signature {
        Some(sig) => {
            let sig_txt = sig.to_plain_text();
            if trimmed.is_empty() {
                sig_txt
            } else {
                format!("{trimmed}\n\n{sig_txt}")
            }
        }
        None => trimmed.to_owned(),
    }
}

fn render_inline_md(raw: &str) -> String {
    let escaped = escape_html(raw);
    let with_links = replace_md_links(&escaped);
    let with_code = replace_delimited(&with_links, "`", "<code style=\"padding:1px 4px;border-radius:4px;background-color:#F4F4F5;font-family:monospace;font-size:13px;\">", "</code>");
    let with_bold = replace_delimited(&with_code, "**", "<strong>", "</strong>");
    let with_strike = replace_delimited(&with_bold, "~~", "<s>", "</s>");
    replace_delimited(&with_strike, "*", "<em>", "</em>")
}

fn replace_md_links(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(lb) = rest.find('[') {
        out.push_str(&rest[..lb]);
        let after_lb = &rest[lb + 1..];
        if let Some(rb) = after_lb.find("](") {
            let label = &after_lb[..rb];
            let after_url = &after_lb[rb + 2..];
            if let Some(rp) = after_url.find(')') {
                let url = after_url[..rp].trim();
                if url.starts_with("https://")
                    || url.starts_with("http://")
                    || url.starts_with("mailto:")
                {
                    out.push_str(&format!(
                        "<a href=\"{url}\" style=\"color:#1473E6;text-decoration:underline;\">{label}</a>"
                    ));
                    rest = &after_url[rp + 1..];
                    continue;
                }
            }
        }
        out.push('[');
        rest = after_lb;
    }
    out.push_str(rest);
    out
}

fn replace_delimited(s: &str, delim: &str, open: &str, close: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find(delim) {
        out.push_str(&rest[..start]);
        let after_start = &rest[start + delim.len()..];
        if let Some(end) = after_start.find(delim) {
            if end > 0 {
                out.push_str(open);
                out.push_str(&after_start[..end]);
                out.push_str(close);
                rest = &after_start[end + delim.len()..];
                continue;
            }
        }
        out.push_str(delim);
        rest = after_start;
    }
    out.push_str(rest);
    out
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

fn sanitize_hex(raw: &str) -> String {
    let t = raw.trim();
    if t.starts_with('#')
        && (t.len() == 4 || t.len() == 7)
        && t[1..].chars().all(|c| c.is_ascii_hexdigit())
    {
        t.to_owned()
    } else {
        "#4F46E5".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_html_and_markdown_compose() {
        let sig = EmailSignature {
            id: "s1".into(),
            name: "Studio".into(),
            style: SignatureStyle::ExecutiveCard,
            full_name: "Daniel".into(),
            role: "Founder".into(),
            company: "Matari Audio".into(),
            website: "matari-audio.com".into(),
            tagline: "Crafted with precision".into(),
            accent_hex: "#4F46E5".into(),
        };
        let html = compose_body_to_html(
            "## Quick Update\n\nHere is **bold**, *italic*, `code`, and [Matari](https://matari-audio.com).\n\n- Item one\n- Item two",
            Some(&sig),
        );
        assert!(html.contains("<strong>bold</strong>"));
        assert!(html.contains("<em>italic</em>"));
        assert!(html.contains("Matari Audio"));
        assert!(html.contains("border-left:4px solid #4F46E5"));
        assert!(html.contains("https://matari-audio.com"));

        let plain = compose_body_to_plain("Hello world", Some(&sig));
        assert!(plain.contains("Hello world"));
        assert!(plain.contains("Founder · Matari Audio"));
    }
}
