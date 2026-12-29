//! A reply follows message headers, never addresses found in the body.
use megamail_core::worker::{invalid_recipient, parse_recipients};
use std::collections::HashSet;

pub fn email_domain(addr: &str) -> Option<&str> {
    let (_, domain) = addr.trim().rsplit_once('@')?;
    let domain = domain.trim().trim_end_matches('.');
    if domain.is_empty() {
        None
    } else {
        Some(domain)
    }
}

/// Extract the organizational (registrable) domain from a host, handling common
/// two-label public suffixes such as `co.uk` or `com.au`.
pub fn org_domain(host: &str) -> String {
    let lower = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let labels: Vec<&str> = lower.split('.').filter(|s| !s.is_empty()).collect();
    if labels.len() <= 2 {
        return lower;
    }
    let last2 = format!("{}.{}", labels[labels.len() - 2], labels[labels.len() - 1]);
    let take = if matches!(
        last2.as_str(),
        "co.uk"
            | "org.uk"
            | "ac.uk"
            | "gov.uk"
            | "com.au"
            | "net.au"
            | "org.au"
            | "edu.au"
            | "gov.au"
            | "co.nz"
            | "co.jp"
            | "ne.jp"
            | "or.jp"
            | "com.br"
            | "co.in"
            | "com.mx"
            | "co.za"
            | "com.sg"
            | "com.hk"
            | "com.tw"
            | "co.kr"
    ) {
        3
    } else {
        2
    };
    if labels.len() <= take {
        lower
    } else {
        labels[labels.len() - take..].join(".")
    }
}

/// True when two email addresses belong to the same organizational domain
/// (e.g. `mail@notifications.polar.sh` and `support@polar.sh`).
pub fn same_org_domain(a: &str, b: &str) -> bool {
    let (Some(da), Some(db)) = (email_domain(a), email_domain(b)) else {
        return false;
    };
    da.eq_ignore_ascii_case(db) || org_domain(da) == org_domain(db)
}

fn is_shared_webmail_domain(org: &str) -> bool {
    matches!(
        org,
        "gmail.com"
            | "googlemail.com"
            | "outlook.com"
            | "hotmail.com"
            | "live.com"
            | "msn.com"
            | "yahoo.com"
            | "ymail.com"
            | "icloud.com"
            | "me.com"
            | "mac.com"
            | "proton.me"
            | "protonmail.com"
            | "pm.me"
            | "fastmail.com"
            | "aol.com"
            | "zoho.com"
            | "gmx.com"
            | "gmx.net"
            | "yandex.com"
    )
}

#[derive(Debug, PartialEq)]
pub struct Recipients {
    pub to: String,
    pub cc: String,
    pub redirected: bool,
}

pub fn recipients(
    from: &str,
    reply_to: &str,
    to: &str,
    cc: &str,
    own: &[String],
    all: bool,
) -> Result<Recipients, &'static str> {
    let mut seen: HashSet<_> = own.iter().map(|s| s.trim().to_ascii_lowercase()).collect();
    let sender = from.trim().to_ascii_lowercase();
    let sent_by_me = seen.contains(&sender);
    let mut external = |header: &str| {
        if header.contains(['\r', '\n']) || invalid_recipient(header).is_some() {
            return Err("Invalid recipient header. Choose the recipient manually.");
        }
        Ok(parse_recipients(header)
            .into_iter()
            .map(|(_, address)| address)
            .filter(|a| seen.insert(a.to_ascii_lowercase()))
            .collect::<Vec<_>>())
    };
    let explicit = !reply_to.trim().is_empty();
    let targets = if explicit {
        external(reply_to)?
    } else if sent_by_me {
        external(to)?
    } else {
        external(from)?
    };
    if targets.is_empty() {
        return Err("No external reply address. Choose the recipient manually.");
    }
    let same_org_single = targets.len() == 1
        && (targets[0].eq_ignore_ascii_case(&sender)
            || (same_org_domain(&sender, &targets[0])
                && email_domain(&sender)
                    .map(org_domain)
                    .is_some_and(|dom| !is_shared_webmail_domain(&dom))));
    let redirected = explicit && !same_org_single;
    let copies = if all {
        let mut copies = external(to)?;
        copies.extend(external(cc)?);
        copies.join(", ")
    } else {
        String::new()
    };
    Ok(Recipients {
        to: targets.join(", "),
        cc: copies,
        redirected,
    })
}

pub fn references(prior: &str, parent: &str) -> String {
    let parent = parent.trim().trim_matches(['<', '>']);
    if parent.is_empty() {
        return String::new();
    }
    prior
        .split_whitespace()
        .map(|id| id.trim_matches(['<', '>']))
        .filter(|id| !id.is_empty() && *id != parent)
        .chain([parent])
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn quote(date: &str, sender: &str, body: &str) -> String {
    let mut result = format!(
        "\n\n> On {}, {} wrote:",
        date.replace(['\n', '\r'], " "),
        sender.replace(['\n', '\r'], " ")
    );
    for line in body.lines() {
        result.push_str("\n> ");
        result.push_str(line);
    }
    result
}

pub fn split_quote(body: &str) -> (&str, Option<&str>) {
    if let Some((answer, quote)) = body.rsplit_once("\n\n> On ")
        && quote.lines().next().is_some_and(|s| s.ends_with(" wrote:"))
        && quote.lines().skip(1).all(|s| s.starts_with('>'))
    {
        return (answer, Some(&body[answer.len() + 2..]));
    }
    (body, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relay_targets_only_header_and_excludes_aliases_from_copies() {
        let own: [String; 2] = ["desk@example.org".into(), "alias@example.org".into()];
        let r = recipients(
            &own[0],
            "\"Last, First\" <client@example.net>",
            &own[0],
            "ALIAS@example.org, CLIENT@example.net, bob@example.net, Bob@example.net",
            &own,
            true,
        )
        .unwrap();
        assert_eq!(
            r,
            Recipients {
                to: "client@example.net".into(),
                cc: "bob@example.net".into(),
                redirected: true
            }
        );
        assert!(recipients(&own[0], "", &own[1], "", &own, false).is_err());
        assert!(recipients("sender@example.org", "malformed", "", "", &own, false).is_err());
        assert_eq!(
            recipients(&own[1], "", "client@example.org", "", &own, false)
                .unwrap()
                .to,
            "client@example.org"
        );
        assert_eq!(references("<a> b c", "c"), "a b c");
    }

    #[test]
    fn org_domain_allows_same_org_subdomains_and_flags_cross_domain_or_webmail() {
        let own = ["me@example.com".to_owned()];
        // Subdomain notification -> org root support (e.g. Polar) is NOT redirected
        let polar = recipients(
            "mail@notifications.polar.sh",
            "support@polar.sh",
            "me@example.com",
            "",
            &own,
            false,
        )
        .unwrap();
        assert_eq!(polar.to, "support@polar.sh");
        assert!(!polar.redirected);
        assert!(same_org_domain(
            "mail@notifications.polar.sh",
            "support@polar.sh"
        ));
        assert!(same_org_domain("a@mail.acme.co.uk", "b@support.acme.co.uk"));
        assert!(!same_org_domain("a@acme.co.uk", "b@other.co.uk"));
        assert!(!same_org_domain("a@notpolar.sh", "b@polar.sh"));

        // Different person on shared webmail still flags as redirected
        let webmail = recipients(
            "alice@gmail.com",
            "bob@gmail.com",
            "me@example.com",
            "",
            &own,
            false,
        )
        .unwrap();
        assert!(webmail.redirected);
    }
}
