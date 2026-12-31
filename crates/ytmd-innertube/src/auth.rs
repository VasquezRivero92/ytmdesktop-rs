use sha1::{Digest, Sha1};
use std::time::{SystemTime, UNIX_EPOCH};

const ORIGIN: &str = "https://music.youtube.com";

pub fn extract_cookie_value(cookie_header: &str, key: &str) -> Option<String> {
    for part in cookie_header.split(';') {
        let trimmed = part.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim() == key {
                let val = v.trim();
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

pub fn extract_sapisid(cookie_header: &str) -> Option<String> {
    extract_cookie_value(cookie_header, "SAPISID")
        .or_else(|| extract_cookie_value(cookie_header, "__Secure-3PAPISID"))
}

/// Normalizes pasted authentication input from:
/// 1) DevTools "Copy as cURL" (`-H 'cookie: ...'`, `-H "cookie: ..."`, `-b '...'`, `-b "..."`)
/// 2) Netscape `cookies.txt` export (tab-separated lines for `.youtube.com`)
/// 3) Direct `Cookie: ...` header or raw `KEY=VALUE; ...` string
///
/// Returns `Some(cookie_header)` only if `SAPISID` or `__Secure-3PAPISID` is present.
pub fn normalize_cookie_input(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 1) Try cURL command extraction
    if trimmed.to_ascii_lowercase().contains("curl ") {
        if let Some(extracted) = extract_cookie_from_curl(trimmed) {
            if extract_sapisid(&extracted).is_some() {
                return Some(extracted);
            }
        }
    }

    // 2) Try Netscape cookies.txt (tab-separated, >= 7 columns)
    if trimmed.contains('\t') {
        let mut pairs = Vec::new();
        for line in trimmed.lines() {
            let l = line.trim();
            if l.is_empty() || l.starts_with('#') {
                continue;
            }
            let cols: Vec<&str> = l.split('\t').collect();
            if cols.len() >= 7 {
                let domain = cols[0].to_ascii_lowercase();
                if domain.contains("youtube.com") || domain.contains("google.com") {
                    let name = cols[5].trim();
                    let value = cols[6].trim();
                    if !name.is_empty() {
                        pairs.push(format!("{name}={value}"));
                    }
                }
            }
        }
        if !pairs.is_empty() {
            let joined = pairs.join("; ");
            if extract_sapisid(&joined).is_some() {
                return Some(joined);
            }
        }
    }

    // 3) Direct Cookie header or raw cookie string
    let single_line: String = trimmed
        .lines()
        .map(|l| l.trim())
        .collect::<Vec<_>>()
        .join(" ");
    let without_prefix = if single_line
        .get(..7)
        .map(|p| p.eq_ignore_ascii_case("cookie:"))
        .unwrap_or(false)
    {
        single_line[7..].trim()
    } else {
        single_line.as_str()
    };

    if extract_sapisid(without_prefix).is_some() {
        Some(without_prefix.to_string())
    } else {
        None
    }
}

fn extract_cookie_from_curl(curl: &str) -> Option<String> {
    let lower = curl.to_ascii_lowercase();
    for (marker, quote) in [
        ("-h 'cookie:", '\''),
        ("-h \"cookie:", '"'),
        ("-b '", '\''),
        ("-b \"", '"'),
        ("--cookie '", '\''),
        ("--cookie \"", '"'),
    ] {
        if let Some(pos) = lower.find(marker) {
            let rest = &curl[pos + marker.len()..];
            if let Some(end) = rest.find(quote) {
                let val = rest[..end].trim();
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

pub fn build_sapisid_hash(sapisid: &str) -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    build_sapisid_hash_at(sapisid, ts)
}

pub fn build_sapisid_hash_at(sapisid: &str, timestamp_secs: u64) -> String {
    let input = format!("{timestamp_secs} {sapisid} {ORIGIN}");
    let mut hasher = Sha1::new();
    hasher.update(input.as_bytes());
    let digest = hex::encode(hasher.finalize());
    format!("SAPISIDHASH {timestamp_secs}_{digest}")
}

fn sha1_pair(sapisid: &str, timestamp_secs: u64) -> String {
    let input = format!("{timestamp_secs} {sapisid} {ORIGIN}");
    let mut hasher = Sha1::new();
    hasher.update(input.as_bytes());
    let digest = hex::encode(hasher.finalize());
    format!("{timestamp_secs}_{digest}")
}

pub fn build_auth_header(cookie_header: &str) -> Option<String> {
    build_auth_header_at(
        cookie_header,
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
}

pub fn build_auth_header_at(cookie_header: &str, timestamp_secs: u64) -> Option<String> {
    let primary = extract_sapisid(cookie_header)?;
    let mut parts = vec![format!(
        "SAPISIDHASH {}",
        sha1_pair(&primary, timestamp_secs)
    )];
    if let Some(p1) = extract_cookie_value(cookie_header, "__Secure-1PAPISID") {
        parts.push(format!("SAPISID1PHASH {}", sha1_pair(&p1, timestamp_secs)));
    }
    if let Some(p3) = extract_cookie_value(cookie_header, "__Secure-3PAPISID") {
        parts.push(format!("SAPISID3PHASH {}", sha1_pair(&p3, timestamp_secs)));
    }
    Some(parts.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_sapisid_from_cookie() {
        let cookie = "VISITOR_INFO1_LIVE=abc; SAPISID=my_secret_sid; SID=xyz";
        assert_eq!(extract_sapisid(cookie).as_deref(), Some("my_secret_sid"));

        let secure_cookie = "__Secure-3PAPISID=sec_sid; SID=xyz";
        assert_eq!(extract_sapisid(secure_cookie).as_deref(), Some("sec_sid"));
    }

    #[test]
    fn normalize_accepts_raw_curl_and_netscape() {
        let raw = "Cookie: SID=1; SAPISID=abc123; HSID=2";
        assert_eq!(
            normalize_cookie_input(raw).as_deref(),
            Some("SID=1; SAPISID=abc123; HSID=2")
        );

        let curl = r#"curl 'https://music.youtube.com/youtubei/v1/browse' -H 'accept: */*' -H 'cookie: SID=1; __Secure-3PAPISID=xyz999; PREF=f6=8'"#;
        assert_eq!(
            normalize_cookie_input(curl).as_deref(),
            Some("SID=1; __Secure-3PAPISID=xyz999; PREF=f6=8")
        );

        let netscape = "# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t1800000000\tSAPISID\tnet_sid\n.youtube.com\tTRUE\t/\tFALSE\t1800000000\tSID\tnet_s";
        assert_eq!(
            normalize_cookie_input(netscape).as_deref(),
            Some("SAPISID=net_sid; SID=net_s")
        );

        assert!(normalize_cookie_input("SID=1; HSID=2").is_none());
    }

    #[test]
    fn sapisid_hash_format() {
        let hash = build_sapisid_hash_at("test_sapisid", 1700000000);
        assert!(hash.starts_with("SAPISIDHASH 1700000000_"));
        assert_eq!(hash.len(), "SAPISIDHASH 1700000000_".len() + 40);
    }

    #[test]
    fn auth_header_includes_1p_and_3p_hashes_when_present() {
        let cookie = "SAPISID=base_sid; __Secure-1PAPISID=onep_sid; __Secure-3PAPISID=threep_sid";
        let header = build_auth_header_at(cookie, 1700000000).unwrap();
        assert!(header.contains("SAPISIDHASH 1700000000_"));
        assert!(header.contains("SAPISID1PHASH 1700000000_"));
        assert!(header.contains("SAPISID3PHASH 1700000000_"));
    }
}
