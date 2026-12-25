pub(super) const MAX_DIAG_LINE_CHARS: usize = 240;
pub(super) const MAX_DIAG_DESCRIPTION_CHARS: usize = 500;

fn has_diag_version_context(text: &str, start: usize) -> bool {
    let prefix = &text[..start];
    if prefix.ends_with('v') || prefix.ends_with('V') {
        let before = prefix[..prefix.len() - 1].chars().next_back();
        if before.is_none_or(|c| !c.is_ascii_alphanumeric()) {
            return true;
        }
    }
    let lower = prefix.trim_end_matches([' ', '=', ':']).to_ascii_lowercase();
    lower.ends_with("version")
        || lower.ends_with("ver")
        || lower.ends_with("build")
        || lower.ends_with("sdk")
}

fn scrub_urls(input: &str) -> String {
    const SCHEMES: [&str; 6] = [
        "https://",
        "http://",
        "piulink://",
        "rtsp://",
        "wss://",
        "ws://",
    ];
    let mut out = input.to_string();
    let mut pos = 0usize;
    while pos < out.len() {
        let lower = out[pos..].to_ascii_lowercase();
        let mut best: Option<(usize, usize)> = None;
        for scheme in SCHEMES {
            if let Some(rel) = lower.find(scheme) {
                let abs = pos + rel;
                let at_boundary = abs == 0
                    || !out[..abs]
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_ascii_alphanumeric());
                if at_boundary && best.is_none_or(|(b, _)| abs < b) {
                    best = Some((abs, scheme.len()));
                }
            }
        }
        let Some((start, _)) = best else {
            break;
        };
        let rest = &out[start..];
        let len = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')'))
            .unwrap_or(rest.len());
        out.replace_range(start..start + len, "[url]");
        pos = start + "[url]".len();
    }
    out
}

fn scrub_paths(input: &str) -> String {
    let mut out = input.to_string();

    // 1. Windows user paths: <Drive>:\Users\... or <Drive>:/Users/... or Documents and Settings
    let mut pos = 0usize;
    while pos < out.len() {
        let lower = out[pos..].to_ascii_lowercase();
        let mut found: Option<usize> = None;
        for needle in [
            ":\\users\\",
            ":/users/",
            ":\\documents and settings\\",
            ":/documents and settings/",
        ] {
            if let Some(rel) = lower.find(needle) {
                let colon_idx = pos + rel;
                if colon_idx >= 1 && out.as_bytes()[colon_idx - 1].is_ascii_alphabetic() {
                    let drive_idx = colon_idx - 1;
                    let boundary_ok = drive_idx == 0
                        || !out[..drive_idx]
                            .chars()
                            .next_back()
                            .is_some_and(|c| c.is_ascii_alphanumeric());
                    if boundary_ok && found.is_none_or(|prev| drive_idx < prev) {
                        found = Some(drive_idx);
                    }
                }
            }
        }
        let Some(start) = found else {
            break;
        };
        let rest = &out[start..];
        let mut end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
            .unwrap_or(rest.len());
        // Handle spaces inside directory names (e.g. `C:\Users\John Doe\AppData\Local\ATIPiu Labs\host.log`)
        while start + end < out.len() && out.as_bytes()[start + end] == b' ' {
            let after_space = &out[start + end + 1..];
            let next_stop = after_space
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
                .unwrap_or(after_space.len());
            let token = &after_space[..next_stop];
            if token.contains('\\') || token.contains('/') {
                end += 1 + next_stop;
            } else {
                break;
            }
        }
        out.replace_range(start..start + end, "[path]");
        pos = start + "[path]".len();
    }

    // 2. Unix user paths
    for prefix in [
        "/Users/",
        "/home/",
        "/root/",
        "/data/user/",
        "/storage/emulated/",
        "/var/mobile/",
        "/private/var/",
    ] {
        let mut p = 0usize;
        while p < out.len() {
            let Some(rel) = out[p..].find(prefix) else {
                break;
            };
            let start = p + rel;
            let boundary_ok = start == 0
                || !out[..start]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == ':');
            if !boundary_ok {
                p = start + prefix.len();
                continue;
            }
            let rest = &out[start..];
            let len = rest
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
                .unwrap_or(rest.len());
            out.replace_range(start..start + len, "[path]");
            p = start + "[path]".len();
        }
    }

    // 3. UNC paths: \\server\share...
    let mut u = 0usize;
    while u < out.len() {
        let Some(rel) = out[u..].find("\\\\") else {
            break;
        };
        let start = u + rel;
        let rest = &out[start..];
        let len = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
            .unwrap_or(rest.len());
        if len > 2 {
            out.replace_range(start..start + len, "[path]");
            u = start + "[path]".len();
        } else {
            u = start + 2;
        }
    }

    out
}

fn scrub_secrets(input: &str) -> String {
    const SECRET_KEYS: [&str; 31] = [
        "authorization",
        "access_token",
        "refresh_token",
        "x-csrf-token",
        "private_key",
        "session_key",
        "secret_key",
        "session_id",
        "set-cookie",
        "x-meshauth",
        "credential",
        "signature",
        "password",
        "api_key",
        "session",
        "apikey",
        "bearer",
        "cookie",
        "invite",
        "passwd",
        "permit",
        "secret",
        "ticket",
        "token",
        "proof",
        "auth",
        "hmac",
        "jwt",
        "pin",
        "pwd",
        "key",
    ];
    let mut out = input.to_string();

    // 1. Bearer <token>
    let mut pos = 0usize;
    while pos < out.len() {
        let lower = out[pos..].to_ascii_lowercase();
        let Some(rel) = lower.find("bearer ") else {
            break;
        };
        let start = pos + rel;
        let boundary_ok = start == 0
            || !out[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric());
        let val_start = start + "bearer ".len();
        if !boundary_ok {
            pos = val_start;
            continue;
        }
        let rest = &out[val_start..];
        let val_len = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | ')'))
            .unwrap_or(rest.len());
        if val_len > 0 && &rest[..val_len] != "[redacted]" && &rest[..val_len] != "<redacted>" {
            out.replace_range(val_start..val_start + val_len, "[redacted]");
            pos = val_start + "[redacted]".len();
        } else if val_len > 0 {
            pos = val_start + val_len;
        } else {
            pos = val_start + rest.chars().next().map_or(1, char::len_utf8);
        }
    }

    // 2. JSON `"key": "value"` and `key=value` / `key: value`
    for key in SECRET_KEYS {
        // Avoid over-matching bare `key=` on display keys like `session_output_key`; only match `key` in JSON `"key":`
        let allow_kv = key != "key";

        // JSON pattern: `"<key>"` followed by optional spaces, `:`, optional spaces, `"..."`
        let quoted_key = format!("\"{key}\"");
        let mut p = 0usize;
        while p < out.len() {
            let lower = out[p..].to_ascii_lowercase();
            let Some(rel) = lower.find(&quoted_key) else {
                break;
            };
            let k_end = p + rel + quoted_key.len();
            let after_k = &out[k_end..];
            let ws1 = after_k.len() - after_k.trim_start_matches(' ').len();
            if after_k[ws1..].starts_with(':') {
                let after_colon = &after_k[ws1 + 1..];
                let ws2 = after_colon.len() - after_colon.trim_start_matches(' ').len();
                if after_colon[ws2..].starts_with('"') {
                    let val_start = k_end + ws1 + 1 + ws2 + 1;
                    let rest = &out[val_start..];
                    let mut val_len = 0usize;
                    let mut escaped = false;
                    for (idx, ch) in rest.char_indices() {
                        if escaped {
                            escaped = false;
                            continue;
                        }
                        if ch == '\\' {
                            escaped = true;
                            continue;
                        }
                        if ch == '"' {
                            val_len = idx;
                            break;
                        }
                        val_len = rest.len();
                    }
                    if val_len > 0
                        && &rest[..val_len] != "[redacted]"
                        && &rest[..val_len] != "<redacted>"
                    {
                        out.replace_range(val_start..val_start + val_len, "[redacted]");
                        p = val_start + "[redacted]".len() + 1;
                    } else {
                        p = val_start + val_len + 1;
                    }
                    continue;
                }
            }
            p = k_end;
        }

        if !allow_kv {
            continue;
        }

        for sep in ['=', ':'] {
            let pat = format!("{key}{sep}");
            let mut kp = 0usize;
            while kp < out.len() {
                let lower = out[kp..].to_ascii_lowercase();
                let Some(rel) = lower.find(&pat) else {
                    break;
                };
                let k_start = kp + rel;
                let boundary_ok = k_start == 0
                    || !out[..k_start]
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
                let val_start = k_start + pat.len();
                if !boundary_ok {
                    kp = val_start;
                    continue;
                }
                let rest = &out[val_start..];
                let ws = if sep == ':' {
                    rest.len() - rest.trim_start_matches(' ').len()
                } else {
                    0
                };
                let actual_start = val_start + ws;
                let val_rest = &out[actual_start..];
                let val_len = val_rest
                    .find(|c: char| {
                        c.is_whitespace() || matches!(c, '&' | ';' | ',' | '"' | '\'' | ')')
                    })
                    .unwrap_or(val_rest.len());
                if val_len > 0
                    && &val_rest[..val_len] != "[redacted]"
                    && &val_rest[..val_len] != "<redacted>"
                {
                    out.replace_range(actual_start..actual_start + val_len, "[redacted]");
                    kp = actual_start + "[redacted]".len();
                } else if val_len > 0 {
                    kp = actual_start + val_len;
                } else {
                    kp = actual_start + val_rest.chars().next().map_or(1, char::len_utf8);
                }
            }
        }
    }

    out
}

fn parse_ipv4_at(bytes: &[u8], start: usize) -> Option<usize> {
    if start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'.') {
        return None;
    }
    let mut idx = start;
    for octet_i in 0..4 {
        let oct_start = idx;
        let mut val: u32 = 0;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() && idx - oct_start < 3 {
            val = val * 10 + u32::from(bytes[idx] - b'0');
            idx += 1;
        }
        if idx == oct_start || val > 255 {
            return None;
        }
        if idx < bytes.len() && bytes[idx].is_ascii_digit() {
            return None;
        }
        if octet_i < 3 {
            if idx >= bytes.len() || bytes[idx] != b'.' {
                return None;
            }
            idx += 1;
        }
    }
    if idx < bytes.len() && (bytes[idx].is_ascii_alphanumeric() || bytes[idx] == b'.') {
        return None;
    }
    // Optional `:port` suffix
    if idx + 1 < bytes.len() && bytes[idx] == b':' && bytes[idx + 1].is_ascii_digit() {
        let p_start = idx + 1;
        let mut p_end = p_start;
        while p_end < bytes.len() && bytes[p_end].is_ascii_digit() && p_end - p_start <= 5 {
            p_end += 1;
        }
        if p_end - p_start <= 5
            && (p_end == bytes.len() || !bytes[p_end].is_ascii_alphanumeric())
        {
            idx = p_end;
        }
    }
    Some(idx - start)
}

fn scrub_ips(input: &str) -> String {
    let mut out = input.to_string();
    let mut i = 0usize;
    while i < out.len() {
        let bytes = out.as_bytes();
        if bytes[i].is_ascii_digit() {
            if let Some(len) = parse_ipv4_at(bytes, i) {
                if has_diag_version_context(&out, i) {
                    i += len;
                    continue;
                }
                out.replace_range(i..i + len, "[ip]");
                i += "[ip]".len();
                continue;
            }
        }
        i += out[i..].chars().next().map_or(1, char::len_utf8);
    }
    out
}

fn redact_diag_text_inner(raw: &str, max_chars: usize, preserve_newlines: bool) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    let mut last_space = false;
    for ch in raw.trim().chars() {
        if preserve_newlines && matches!(ch, '\n' | '\t') {
            cleaned.push(ch);
            last_space = false;
            continue;
        }
        if ch.is_control() {
            continue;
        }
        if !preserve_newlines && ch.is_whitespace() {
            if !last_space && !cleaned.is_empty() {
                cleaned.push(' ');
                last_space = true;
            }
            continue;
        }
        cleaned.push(ch);
        last_space = false;
    }
    let s = scrub_urls(&cleaned);
    let s = scrub_secrets(&s);
    let s = scrub_paths(&s);
    let s = scrub_ips(&s);
    s.trim()
        .chars()
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
}

pub fn redact_diag_line(line: &str) -> String {
    redact_diag_text_inner(line, MAX_DIAG_LINE_CHARS, false)
}

pub fn redact_diag_description(description: &str) -> String {
    redact_diag_text_inner(description, MAX_DIAG_DESCRIPTION_CHARS, true)
}
