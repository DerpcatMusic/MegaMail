//! Sender picture / brand logo cache lookups and DMARC-gated background fetching.
//!
//! Zero image decoding dependencies are needed here: GPUI Kit's `Avatar::src`
//! decodes cached PNGs natively on the GPU. Reads are purely path lookups and
//! file-metadata checks (cached in memory inside `MailStore`), and background
//! fetches run strictly off the UI thread for DMARC-`Pass` non-shared domains.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use megamail_core::config;

const LOGO_FETCH_MAX: usize = 512 * 1024;
const MIN_PNG_BYTES: u64 = 64;
const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const RETRY_AFTER: Duration = Duration::from_secs(7 * 24 * 3600);

/// Mailbox providers whose domain says nothing about the sender organization.
const SHARED_DOMAINS: &[&str] = &[
    "gmail.com",
    "googlemail.com",
    "outlook.com",
    "hotmail.com",
    "live.com",
    "msn.com",
    "yahoo.com",
    "ymail.com",
    "icloud.com",
    "me.com",
    "mac.com",
    "aol.com",
    "proton.me",
    "protonmail.com",
    "pm.me",
    "gmx.com",
    "gmx.de",
    "gmx.net",
    "web.de",
    "mail.com",
    "zoho.com",
    "yandex.com",
    "yandex.ru",
    "fastmail.com",
    "tutanota.com",
    "tuta.io",
    "hey.com",
    "walla.co.il",
    "walla.com",
    "bezeqint.net",
    "012.net.il",
    "netvision.net.il",
    "qq.com",
    "163.com",
    "naver.com",
    "seznam.cz",
    "libero.it",
    "orange.fr",
    "free.fr",
    "t-online.de",
    "comcast.net",
    "verizon.net",
    "att.net",
    "btinternet.com",
];

/// The organisation's domain for a sender subdomain (`em.github.com` → `github.com`,
/// `mail.bbc.co.uk` → `bbc.co.uk`).
pub fn organization_domain(email_or_domain: &str) -> Option<String> {
    let domain = email_or_domain
        .rsplit_once('@')
        .map_or(email_or_domain, |(_, d)| d)
        .trim()
        .trim_end_matches('>')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if domain.is_empty()
        || domain.len() > 253
        || !domain.contains('.')
        || !domain
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
    {
        return None;
    }
    let labels: Vec<&str> = domain.split('.').filter(|l| !l.is_empty()).collect();
    if labels.len() < 2 {
        return None;
    }
    let second = labels[labels.len() - 2];
    let tld = labels[labels.len() - 1];
    let keep = if labels.len() >= 3
        && tld.len() == 2
        && matches!(
            second,
            "co" | "com" | "org" | "net" | "ac" | "gov" | "edu" | "ltd" | "plc" | "or" | "ne"
        ) {
        3
    } else {
        2
    };
    Some(labels[labels.len() - keep..].join("."))
}

/// True for shared mailbox providers where a domain logo would misrepresent the person.
pub fn is_shared_domain(domain: &str) -> bool {
    let lower = domain.trim().to_ascii_lowercase();
    SHARED_DOMAINS.contains(&lower.as_str())
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Disk path for a domain's cached brand logo PNG (`avatars.v2/logos/<hex(domain)>.png`).
pub fn logo_cache_path(domain: &str) -> Option<PathBuf> {
    let normalized = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    if normalized.is_empty() {
        return None;
    }
    Some(
        config::data_base()?
            .join("avatars.v2")
            .join("logos")
            .join(format!("{}.png", hex(normalized.as_bytes()))),
    )
}

/// Disk path for an email's cached Gravatar PNG (`avatars.v2/gravatar/<sha256(email)>.png`).
pub fn gravatar_cache_path(email: &str) -> Option<PathBuf> {
    let normalized = email.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return None;
    }
    Some(
        config::data_base()?
            .join("avatars.v2")
            .join("gravatar")
            .join(format!("{}.png", sha256_hex(normalized.as_bytes()))),
    )
}

fn is_valid_cached_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() > MIN_PNG_BYTES)
}

/// Return an already-cached avatar PNG path for `email` without hitting the network.
/// Checks non-shared domain logo first, then Gravatar cache.
pub fn cached_avatar_path(email: &str) -> Option<PathBuf> {
    if let Some(org) = organization_domain(email)
        && !is_shared_domain(&org)
        && let Some(path) = logo_cache_path(&org)
        && is_valid_cached_file(&path)
    {
        return Some(path);
    }
    if let Some(path) = gravatar_cache_path(email)
        && is_valid_cached_file(&path)
    {
        return Some(path);
    }
    None
}

fn recently_missed(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| {
        meta.len() == 0
            && meta
                .modified()
                .ok()
                .and_then(|at| SystemTime::now().duration_since(at).ok())
                .is_some_and(|age| age < RETRY_AFTER)
    })
}

fn write_atomic(path: &Path, bytes: &[u8]) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return false;
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    if std::fs::write(&tmp, bytes).is_err() {
        return false;
    }
    std::fs::rename(&tmp, path).is_ok()
}

/// Fetch and cache a domain's `apple-touch-icon.png` if missing.
/// **Blocking:** call ONLY from a background thread for DMARC-`Pass` senders.
pub fn fetch_brand_logo_if_missing(email: &str) -> Option<PathBuf> {
    let org = organization_domain(email)?;
    if is_shared_domain(&org) {
        return None;
    }
    let path = logo_cache_path(&org)?;
    if is_valid_cached_file(&path) {
        return Some(path);
    }
    if recently_missed(&path) {
        return None;
    }

    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(3))
        .redirects(3)
        .user_agent("MegaMail/0.1 (sender pictures)")
        .build();

    let urls = [
        format!("https://{org}/apple-touch-icon.png"),
        format!("https://www.{org}/apple-touch-icon.png"),
    ];
    for url in urls {
        let Ok(resp) = agent.get(&url).call() else {
            continue;
        };
        if resp.status() != 200 {
            continue;
        }
        let mut bytes = Vec::new();
        if resp
            .into_reader()
            .take((LOGO_FETCH_MAX + 1) as u64)
            .read_to_end(&mut bytes)
            .is_err()
        {
            continue;
        }
        if bytes.len() <= LOGO_FETCH_MAX
            && bytes.len() as u64 > MIN_PNG_BYTES
            && bytes.starts_with(PNG_MAGIC)
            && write_atomic(&path, &bytes)
        {
            return Some(path);
        }
    }

    // Record a 0-byte miss marker so failed domains are retried after a week.
    let _ = write_atomic(&path, &[]);
    None
}

/// Minimal pure-Rust FIPS 180-4 SHA-256 (avoids adding a `sha2` dependency).
fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9 + 63) & !63);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut digest = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        digest[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    hex(&digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn org_domain_and_shared_domain_rules() {
        assert_eq!(
            organization_domain("news@em.github.com"),
            Some("github.com".into())
        );
        assert_eq!(
            organization_domain("editor@mail.bbc.co.uk"),
            Some("bbc.co.uk".into())
        );
        assert_eq!(
            organization_domain("user@sub.example.org."),
            Some("example.org".into())
        );
        assert_eq!(organization_domain("localhost"), None);
        assert_eq!(organization_domain("bad domain!.com"), None);
        assert!(is_shared_domain("gmail.com"));
        assert!(is_shared_domain("Outlook.COM"));
        assert!(!is_shared_domain("github.com"));
    }

    #[test]
    fn logo_and_gravatar_cache_paths() {
        let logo = logo_cache_path("github.com").expect("data base");
        assert!(
            logo.ends_with("avatars.v2/logos/6769746875622e636f6d.png"),
            "unexpected path: {}",
            logo.display()
        );
        let g1 = gravatar_cache_path("  Alice@Example.COM ").expect("data base");
        let g2 = gravatar_cache_path("alice@example.com").expect("data base");
        assert_eq!(g1, g2);
        assert!(
            g1.to_string_lossy()
                .contains("avatars.v2/gravatar/")
        );
        assert!(g1.to_string_lossy().ends_with(".png"));
    }

    #[test]
    fn sha256_matches_fips_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
