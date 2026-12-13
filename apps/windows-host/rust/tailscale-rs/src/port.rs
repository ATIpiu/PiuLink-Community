//! The Rust port of `src/PiuLink.Host.Core/Tailscale/`.

#![forbid(unsafe_code)]

use serde_json::{Map, Value};
use std::collections::HashMap;

/// Port of `ParsePreferences` (`src/PiuLink.Host.Core/Tailscale/TailscaleControlService.cs:265`).
pub fn parse_preferences(json: String) -> Result<Option<Value>, String> {
    if json.trim().is_empty() {
        return Ok(None);
    }

    if let Some(parsed) = try_parse_json_preferences(&json) {
        return Ok(Some(parsed));
    }

    Ok(parse_legacy_preferences(&json))
}

fn try_parse_json_preferences(raw: &str) -> Option<Value> {
    let trimmed = raw.trim();
    let value = parse_relaxed_json(trimmed).or_else(|| {
        let start = trimmed.find('{')?;
        let end = trimmed.rfind('}')?;
        if end <= start {
            return None;
        }
        parse_relaxed_json(&trimmed[start..=end])
    })?;

    let Value::Object(root) = value else {
        return None;
    };

    let auto_update = match get_prop_ignore_case(&root, "AutoUpdate") {
        Some(Value::Object(obj)) => read_bool_prop(obj, "Apply"),
        Some(Value::Bool(b)) => *b,
        Some(other) => read_bool_value(other),
        None => false,
    };

    Some(serde_json::json!({
        "AcceptRoutes": read_bool_prop(&root, "RouteAll"),
        "AcceptDns": read_bool_prop(&root, "CorpDNS"),
        "ShieldsUp": read_bool_prop(&root, "ShieldsUp"),
        "RunSsh": read_bool_prop(&root, "RunSSH"),
        "RunWebClient": read_bool_prop(&root, "RunWebClient"),
        "AutoUpdate": auto_update,
        "WantRunning": read_bool_prop(&root, "WantRunning"),
    }))
}

fn parse_relaxed_json(input: &str) -> Option<Value> {
    if let Ok(v) = serde_json::from_str::<Value>(input) {
        return Some(v);
    }
    let cleaned = strip_json_comments_and_trailing_commas(input);
    serde_json::from_str::<Value>(&cleaned).ok()
}

fn strip_json_comments_and_trailing_commas(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut no_comments = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let mut in_string = false;
    let mut escape = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            no_comments.push(b);
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_string = true;
            no_comments.push(b);
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        no_comments.push(b);
        i += 1;
    }

    let mut out = Vec::with_capacity(no_comments.len());
    let mut j = 0;
    in_string = false;
    escape = false;
    while j < no_comments.len() {
        let b = no_comments[j];
        if in_string {
            out.push(b);
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_string = false;
            }
            j += 1;
            continue;
        }
        if b == b'"' {
            in_string = true;
            out.push(b);
            j += 1;
            continue;
        }
        if b == b',' {
            let mut k = j + 1;
            while k < no_comments.len() && no_comments[k].is_ascii_whitespace() {
                k += 1;
            }
            if k < no_comments.len() && (no_comments[k] == b'}' || no_comments[k] == b']') {
                j += 1;
                continue;
            }
        }
        out.push(b);
        j += 1;
    }

    String::from_utf8(out).unwrap_or_default()
}

fn get_prop_ignore_case<'a>(map: &'a Map<String, Value>, name: &str) -> Option<&'a Value> {
    if let Some(v) = map.get(name) {
        return Some(v);
    }
    map.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v)
}

fn read_bool_prop(map: &Map<String, Value>, name: &str) -> bool {
    get_prop_ignore_case(map, name)
        .map(read_bool_value)
        .unwrap_or(false)
}

fn read_bool_value(value: &Value) -> bool {
    match value {
        Value::Bool(b) => *b,
        Value::String(s) => s.trim().eq_ignore_ascii_case("true"),
        _ => false,
    }
}

fn parse_legacy_preferences(output: &str) -> Option<Value> {
    let mut values: HashMap<String, String> = HashMap::new();
    for raw_line in output.split(['\r', '\n']) {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let Some(separator) = line.find([':', '=']) else {
            continue;
        };
        if separator == 0 {
            continue;
        }
        let key = line[..separator].trim();
        let value = line[separator + 1..].trim();
        if !key.is_empty() && !value.is_empty() {
            values.insert(key.to_ascii_lowercase(), value.to_string());
        }
    }

    const KNOWN_KEYS: [&str; 7] = [
        "routeall",
        "corpdns",
        "shieldsup",
        "runssh",
        "runwebclient",
        "autoupdate",
        "wantrunning",
    ];
    if !KNOWN_KEYS.iter().any(|k| values.contains_key(*k)) {
        return None;
    }

    let parse_bool = |key: &str| -> bool {
        values
            .get(key)
            .map(|v| v.trim().eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    };

    let auto_update = values
        .get("autoupdate")
        .map(|v| {
            let lower = v.to_ascii_lowercase();
            v.trim().eq_ignore_ascii_case("true")
                || lower.contains("apply:true")
                || lower.contains("apply: true")
        })
        .unwrap_or(false);

    Some(serde_json::json!({
        "AcceptRoutes": parse_bool("routeall"),
        "AcceptDns": parse_bool("corpdns"),
        "ShieldsUp": parse_bool("shieldsup"),
        "RunSsh": parse_bool("runssh"),
        "RunWebClient": parse_bool("runwebclient"),
        "AutoUpdate": auto_update,
        "WantRunning": parse_bool("wantrunning"),
    }))
}
