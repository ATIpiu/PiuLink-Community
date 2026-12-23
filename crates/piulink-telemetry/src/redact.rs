//! Unified secret redaction and network scope classification.
//!
//! Designed with zero regex dependencies so it builds fast offline and runs
//! deterministically across all six PiuLink platforms.

use std::net::IpAddr;

pub const REDACTED: &str = "[REDACTED]";

const SENSITIVE_KEYS: &[&str] = &[
    "authorization",
    "access_token",
    "refresh_token",
    "session_token",
    "auth_token",
    "id_token",
    "api_key",
    "apikey",
    "client_secret",
    "private_key",
    "pairing_pin",
    "set-cookie",
    "invite_code",
    "password",
    "passwd",
    "secret",
    "invite",
    "token",
    "cookie",
    "credential",
    "pwd",
    "sig",
    "signature",
];

const URL_SCHEMES: &[&str] = &[
    "https://",
    "http://",
    "rtsp://",
    "wss://",
    "ws://",
    "piulink://",
];

/// Classify an IP address (or `ip:port` / `[ipv6]:port`) before redaction.
///
/// Returns one of: `"loopback"`, `"lan"`, `"cgnat"`, `"public_v4"`,
/// `"public_v6"`, or `"unknown"`.
pub fn classify_net_scope(addr: &str) -> &'static str {
    let trimmed = addr.trim();
    if trimmed.is_empty() {
        return "unknown";
    }

    let ip = parse_ip_lenient(trimmed);
    let Some(ip) = ip else {
        return "unknown";
    };

    classify_ip(ip)
}

pub fn classify_ip(ip: IpAddr) -> &'static str {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            if v4.is_loopback() {
                "loopback"
            } else if o[0] == 100 && (64..=127).contains(&o[1]) {
                // RFC 6598 CGNAT: 100.64.0.0/10
                "cgnat"
            } else if v4.is_private() || v4.is_link_local() {
                "lan"
            } else {
                "public_v4"
            }
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return classify_ip(IpAddr::V4(mapped));
            }
            if v6.is_loopback() {
                "loopback"
            } else {
                let s = v6.segments();
                // ULA fc00::/7 or link-local fe80::/10
                if (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80 {
                    "lan"
                } else {
                    "public_v6"
                }
            }
        }
    }
}

fn parse_ip_lenient(s: &str) -> Option<IpAddr> {
    if let Ok(ip) = s.parse::<IpAddr>() {
        return Some(ip);
    }
    if let Some(rest) = s.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            return rest[..end].parse::<IpAddr>().ok();
        }
    }
    // Strip single trailing :port for IPv4
    if s.matches(':').count() == 1 {
        if let Some((host, port)) = s.rsplit_once(':') {
            if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) {
                return host.parse::<IpAddr>().ok();
            }
        }
    }
    None
}

/// Redact secrets across Bearer tokens, URLs (userinfo + sensitive query params),
/// JSON quoted `"key":"value"` pairs, and unquoted `key=value` / `key: value` pairs.
pub fn redact_str(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let s = redact_bearer(input);
    let s = redact_urls(&s);
    let s = redact_json_quoted_pairs(&s);
    redact_kv_pairs(&s)
}

/// Redact string values recursively inside a `serde_json::Value`.
pub fn redact_json_value(val: &mut serde_json::Value) {
    match val {
        serde_json::Value::String(s) => {
            *s = redact_str(s);
        }
        serde_json::Value::Array(items) => {
            for item in items {
                redact_json_value(item);
            }
        }
        serde_json::Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if is_sensitive_key(k) {
                    *v = serde_json::Value::String(REDACTED.to_string());
                } else {
                    redact_json_value(v);
                }
            }
        }
        _ => {}
    }
}

/// Zero-allocation redaction into a caller-provided stack buffer (for panic/SEH hooks).
pub fn redact_in_place_stack(input: &[u8], out: &mut [u8]) -> usize {
    if out.is_empty() {
        return 0;
    }
    let mut i = 0;
    let mut w = 0;
    let n = input.len();
    let max_w = out.len();

    while i < n && w < max_w {
        // Bearer <token>
        if starts_with_ignore_ascii_case(&input[i..], b"bearer ")
            && (i == 0 || !is_ident_byte(input[i - 1]))
        {
            w += copy_slice(b"Bearer [REDACTED]", &mut out[w..]);
            i += 7;
            while i < n && is_token_value_byte(input[i]) {
                i += 1;
            }
            continue;
        }

        // JSON quoted "key":"value"
        if input[i] == b'"' {
            if let Some((key_end, val_start, val_end)) = match_json_sensitive_kv(input, i) {
                w += copy_slice(&input[i..key_end], &mut out[w..]);
                w += copy_slice(&input[key_end..val_start], &mut out[w..]);
                w += copy_slice(b"[REDACTED]", &mut out[w..]);
                i = val_end;
                continue;
            }
        }

        // Unquoted key=value or key:value
        if (i == 0 || !is_ident_byte(input[i - 1])) && is_ident_byte(input[i]) {
            if let Some((sep_end, val_end)) = match_unquoted_sensitive_kv(input, i) {
                w += copy_slice(&input[i..sep_end], &mut out[w..]);
                w += copy_slice(b"[REDACTED]", &mut out[w..]);
                i = val_end;
                continue;
            }
        }

        out[w] = input[i];
        w += 1;
        i += 1;
    }
    w
}

fn redact_bearer(input: &str) -> String {
    let bytes = input.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0;
    while i < n {
        if starts_with_ignore_ascii_case(&bytes[i..], b"bearer ")
            && (i == 0 || !is_ident_byte(bytes[i - 1]))
        {
            out.push_str("Bearer ");
            out.push_str(REDACTED);
            i += 7;
            while i < n && is_token_value_byte(bytes[i]) {
                i += 1;
            }
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_urls(input: &str) -> String {
    let bytes = input.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0;

    while i < n {
        if let Some(scheme_len) = match_url_scheme(&bytes[i..]) {
            // Find end of URL
            let mut end = i + scheme_len;
            while end < n && !is_url_terminator(bytes[end]) {
                end += 1;
            }
            let url_slice = &input[i..end];
            redact_single_url(url_slice, scheme_len, &mut out);
            i = end;
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_single_url(url: &str, scheme_len: usize, out: &mut String) {
    out.push_str(&url[..scheme_len]);
    let rest = &url[scheme_len..];

    // Split authority from path/query
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    let tail = &rest[auth_end..];

    // Scrub userinfo (user:pass@host)
    if let Some(at_pos) = authority.rfind('@') {
        out.push_str(REDACTED);
        out.push('@');
        out.push_str(&authority[at_pos + 1..]);
    } else {
        out.push_str(authority);
    }

    // Scrub query string values for sensitive keys
    if let Some(q_pos) = tail.find('?') {
        out.push_str(&tail[..q_pos + 1]);
        let after_q = &tail[q_pos + 1..];
        let (query, frag) = match after_q.find('#') {
            Some(f) => (&after_q[..f], &after_q[f..]),
            None => (after_q, ""),
        };
        let mut first = true;
        for part in query.split('&') {
            if !first {
                out.push('&');
            }
            first = false;
            if let Some((k, _v)) = part.split_once('=') {
                out.push_str(k);
                out.push('=');
                if is_sensitive_key(k) || k.eq_ignore_ascii_case("key") || k.eq_ignore_ascii_case("code") {
                    out.push_str(REDACTED);
                } else {
                    out.push_str(_v);
                }
            } else {
                out.push_str(part);
            }
        }
        out.push_str(frag);
    } else {
        out.push_str(tail);
    }
}

fn redact_json_quoted_pairs(input: &str) -> String {
    let bytes = input.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0;

    while i < n {
        if bytes[i] == b'"' {
            if let Some((key_end, val_start, val_end)) = match_json_sensitive_kv(bytes, i) {
                out.push_str(&input[i..key_end]);
                out.push_str(&input[key_end..val_start]);
                out.push_str(REDACTED);
                i = val_end;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_kv_pairs(input: &str) -> String {
    let bytes = input.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0;

    while i < n {
        if (i == 0 || !is_ident_byte(bytes[i - 1])) && is_ident_byte(bytes[i]) {
            if let Some((sep_end, val_end)) = match_unquoted_sensitive_kv(bytes, i) {
                out.push_str(&input[i..sep_end]);
                out.push_str(REDACTED);
                i = val_end;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Match `"sensitive_key" : "value"` starting at `start` (pointing at opening `"`).
/// Returns `(key_quote_end, val_content_start, val_content_end)`.
fn match_json_sensitive_kv(bytes: &[u8], start: usize) -> Option<(usize, usize, usize)> {
    let n = bytes.len();
    if bytes.get(start) != Some(&b'"') {
        return None;
    }
    let key_start = start + 1;
    let mut j = key_start;
    while j < n && bytes[j] != b'"' {
        if bytes[j] == b'\\' {
            return None;
        }
        j += 1;
    }
    if j >= n {
        return None;
    }
    let key_bytes = &bytes[key_start..j];
    let key_str = std::str::from_utf8(key_bytes).ok()?;
    if !is_sensitive_key(key_str) {
        return None;
    }
    let key_end = j + 1;
    let mut k = key_end;
    while k < n && bytes[k].is_ascii_whitespace() {
        k += 1;
    }
    if bytes.get(k) != Some(&b':') {
        return None;
    }
    k += 1;
    while k < n && bytes[k].is_ascii_whitespace() {
        k += 1;
    }
    if bytes.get(k) != Some(&b'"') {
        return None;
    }
    let val_start = k + 1;
    let mut v = val_start;
    while v < n {
        if bytes[v] == b'\\' && v + 1 < n {
            v += 2;
            continue;
        }
        if bytes[v] == b'"' {
            // Avoid double-redacting already redacted values
            if &bytes[val_start..v] == REDACTED.as_bytes() {
                return None;
            }
            return Some((key_end, val_start, v));
        }
        v += 1;
    }
    None
}

/// Match `sensitive_key=value` or `sensitive_key: value` starting at `start`.
/// Returns `(sep_end, val_end)`.
fn match_unquoted_sensitive_kv(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
    let n = bytes.len();
    let mut j = start;
    while j < n && is_ident_byte(bytes[j]) {
        j += 1;
    }
    if j == start {
        return None;
    }
    let key = std::str::from_utf8(&bytes[start..j]).ok()?;
    if !is_sensitive_key(key) {
        return None;
    }
    let mut k = j;
    // Allow optional whitespace before `=` or `:`
    while k < n && (bytes[k] == b' ' || bytes[k] == b'\t') {
        k += 1;
    }
    if k >= n || (bytes[k] != b'=' && bytes[k] != b':') {
        return None;
    }
    k += 1;
    while k < n && (bytes[k] == b' ' || bytes[k] == b'\t') {
        k += 1;
    }
    // If value starts with quote, leave for JSON/quoted handler unless it's plain
    if k >= n || bytes[k] == b'"' || bytes[k] == b'\'' {
        return None;
    }
    // Skip if already `[REDACTED]` or `Bearer [REDACTED]`
    if bytes[k..].starts_with(REDACTED.as_bytes())
        || starts_with_ignore_ascii_case(&bytes[k..], b"bearer [REDACTED]")
    {
        return None;
    }
    let val_start = k;
    let mut v = val_start;
    while v < n && is_kv_value_byte(bytes[v]) {
        v += 1;
    }
    if v == val_start {
        return None;
    }
    Some((val_start, v))
}

pub fn is_sensitive_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    if SENSITIVE_KEYS.iter().any(|k| *k == lower) {
        return true;
    }
    lower.ends_with("_token")
        || lower.ends_with("_secret")
        || lower.ends_with("_password")
        || lower.ends_with("_apikey")
        || lower.ends_with("_api_key")
}

fn match_url_scheme(bytes: &[u8]) -> Option<usize> {
    for scheme in URL_SCHEMES {
        let sb = scheme.as_bytes();
        if starts_with_ignore_ascii_case(bytes, sb) {
            return Some(sb.len());
        }
    }
    None
}

fn starts_with_ignore_ascii_case(haystack: &[u8], needle: &[u8]) -> bool {
    if haystack.len() < needle.len() {
        return false;
    }
    haystack[..needle.len()].eq_ignore_ascii_case(needle)
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn is_token_value_byte(b: u8) -> bool {
    !b.is_ascii_whitespace()
        && !matches!(
            b,
            b'"' | b'\'' | b',' | b';' | b')' | b']' | b'}' | b'>' | b'<'
        )
}

fn is_kv_value_byte(b: u8) -> bool {
    !b.is_ascii_whitespace()
        && !matches!(
            b,
            b'&' | b',' | b';' | b'"' | b'\'' | b')' | b']' | b'}' | b'>'
        )
}

fn is_url_terminator(b: u8) -> bool {
    b.is_ascii_whitespace()
        || matches!(b, b'"' | b'\'' | b')' | b']' | b'}' | b'>' | b'<' | b',')
}

fn copy_slice(src: &[u8], dst: &mut [u8]) -> usize {
    let n = src.len().min(dst.len());
    dst[..n].copy_from_slice(&src[..n]);
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn net_scope_classification() {
        assert_eq!(classify_net_scope("127.0.0.1"), "loopback");
        assert_eq!(classify_net_scope("127.0.0.1:48011"), "loopback");
        assert_eq!(classify_net_scope("::1"), "loopback");
        assert_eq!(classify_net_scope("[::1]:48011"), "loopback");
        assert_eq!(classify_net_scope("192.168.1.30"), "lan");
        assert_eq!(classify_net_scope("10.0.0.5:9000"), "lan");
        assert_eq!(classify_net_scope("172.16.4.2"), "lan");
        assert_eq!(classify_net_scope("169.254.1.2"), "lan");
        assert_eq!(classify_net_scope("fd00::1"), "lan");
        assert_eq!(classify_net_scope("fe80::1"), "lan");
        assert_eq!(classify_net_scope("100.64.0.1"), "cgnat");
        assert_eq!(classify_net_scope("100.127.255.254:1234"), "cgnat");
        assert_eq!(classify_net_scope("47.93.41.226:8443"), "public_v4");
        assert_eq!(classify_net_scope("2001:4860:4860::8888"), "public_v6");
        assert_eq!(classify_net_scope("::ffff:192.168.1.10"), "lan");
        assert_eq!(classify_net_scope("not-an-ip"), "unknown");
    }

    #[test]
    fn redact_bearer_and_kv() {
        let input = "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.abc.def invite=XYZ-123 api_key=sk_live_999 apikey=k123 token=t1 secret=s1 password=pw1";
        let out = redact_str(input);
        assert!(out.contains("Bearer [REDACTED]"), "got: {out}");
        assert!(!out.contains("eyJhbGciOiJIUzI1NiJ9"));
        assert!(!out.contains("XYZ-123"));
        assert!(!out.contains("sk_live_999"));
        assert!(!out.contains("k123"));
        assert!(!out.contains("t1"));
        assert!(!out.contains("pw1"));
        assert!(out.contains("invite=[REDACTED]"));
        assert!(out.contains("api_key=[REDACTED]"));
        assert!(out.contains("apikey=[REDACTED]"));
        assert!(out.contains("token=[REDACTED]"));
        assert!(out.contains("secret=[REDACTED]"));
        assert!(out.contains("password=[REDACTED]"));
    }

    #[test]
    fn redact_urls() {
        let cases = [
            ("https://user:pass@example.com/api?token=abc123&ok=1", "abc123", "pass"),
            ("http://admin:pw@192.168.1.2:8080/x?invite=inv9", "inv9", "pw"),
            ("rtsp://u:p@10.0.0.2:48010/stream?session_token=st1", "st1", "u:p"),
            ("ws://host/ws?api_key=k999&mode=fast", "k999", "api_key=k999"),
            ("wss://host/ws?secret=sec9", "sec9", "secret=sec9"),
        ];
        for (inp, bad1, bad2) in cases {
            let out = redact_str(inp);
            assert!(!out.contains(bad1), "leaked {bad1} in {out}");
            assert!(!out.contains(bad2), "leaked {bad2} in {out}");
            assert!(out.contains(REDACTED), "missing REDACTED in {out}");
        }
    }

    #[test]
    fn redact_json_quoted_pairs() {
        let input = r#"{"token":"secret_abc","api_key":"k_123","password":"my\"pass","invite":"INV42","ok":"keep_me"}"#;
        let out = redact_str(input);
        assert!(out.contains(r#""token":"[REDACTED]""#), "got: {out}");
        assert!(out.contains(r#""api_key":"[REDACTED]""#), "got: {out}");
        assert!(out.contains(r#""password":"[REDACTED]""#), "got: {out}");
        assert!(out.contains(r#""invite":"[REDACTED]""#), "got: {out}");
        assert!(out.contains(r#""ok":"keep_me""#), "got: {out}");
    }

    #[test]
    fn stack_redact_zero_alloc() {
        let inp = br#"Bearer abcdef12345 {"token":"xyz987"} password=hunter2"#;
        let mut buf = [0u8; 256];
        let n = redact_in_place_stack(inp, &mut buf);
        let out = std::str::from_utf8(&buf[..n]).unwrap();
        assert!(!out.contains("abcdef12345"));
        assert!(!out.contains("xyz987"));
        assert!(!out.contains("hunter2"));
        assert!(out.contains(REDACTED));
    }
}
