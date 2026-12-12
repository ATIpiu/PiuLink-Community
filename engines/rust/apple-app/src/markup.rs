use std::collections::BTreeMap;

const MATTE_THEME_RS: &str =
    include_str!("../../../../apps/windows-client/rust-client/src/matte_theme.rs");
const MATTE_ICONS_RS: &str =
    include_str!("../../../../apps/windows-client/rust-client/src/matte_icons.rs");
const MATTE_WORKSPACE_HTML: &str =
    include_str!("../../../../apps/macos-client/src/PiuLink.Mac/MatteWorkspace.html");

fn html_escape_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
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

fn find_matching_brace(src: &str, open_idx: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate().skip(open_idx) {
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_svg_elements(body: &str) -> String {
    const TAGS: [&str; 6] = ["path", "line", "polyline", "polygon", "circle", "rect"];
    let mut out = String::new();
    let mut pos = 0usize;
    while pos < body.len() {
        let mut best: Option<(usize, &str)> = None;
        for &tag in &TAGS {
            if let Some(rel) = body[pos..].find(tag) {
                let idx = pos + rel;
                let before_ok = idx == 0
                    || !body.as_bytes()[idx - 1].is_ascii_alphanumeric()
                        && body.as_bytes()[idx - 1] != b'_';
                let after = idx + tag.len();
                let after_ok = after < body.len()
                    && body[after..].trim_start().starts_with('{');
                if before_ok && after_ok {
                    if best.map_or(true, |(b_idx, _)| idx < b_idx) {
                        best = Some((idx, tag));
                    }
                }
            }
        }
        let Some((tag_idx, tag)) = best else {
            break;
        };
        let open_brace = tag_idx + tag.len() + body[tag_idx + tag.len()..].find('{').unwrap();
        let Some(close_brace) = find_matching_brace(body, open_brace) else {
            break;
        };
        let attrs_src = &body[open_brace + 1..close_brace];
        let mut attrs = String::new();
        let mut cursor = 0usize;
        while cursor < attrs_src.len() {
            let Some(colon_rel) = attrs_src[cursor..].find(':') else {
                break;
            };
            let colon_idx = cursor + colon_rel;
            let key_raw = attrs_src[cursor..colon_idx]
                .rsplit([',', '\n', ';'])
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches('"');
            let rest = attrs_src[colon_idx + 1..].trim_start();
            let consumed_ws = attrs_src[colon_idx + 1..].len() - rest.len();
            let val_start = colon_idx + 1 + consumed_ws;
            if rest.starts_with('"') {
                if let Some(end_q) = rest[1..].find('"') {
                    let val = &rest[1..1 + end_q];
                    if !key_raw.is_empty() && !val.contains('{') {
                        let attr_name = key_raw.replace('_', "-");
                        attrs.push(' ');
                        attrs.push_str(&attr_name);
                        attrs.push_str("=\"");
                        attrs.push_str(&html_escape_attr(val));
                        attrs.push('"');
                    }
                    cursor = val_start + 1 + end_q + 1;
                    continue;
                }
            }
            cursor = colon_idx + 1;
        }
        out.push('<');
        out.push_str(tag);
        out.push_str(&attrs);
        out.push_str("/>");
        pos = close_brace + 1;
    }
    out
}

pub fn build_canonical_icons() -> BTreeMap<String, String> {
    let mut icons = BTreeMap::new();
    let mut pos = 0usize;
    while let Some(rel) = MATTE_ICONS_RS[pos..].find("IconKind::") {
        let start = pos + rel + "IconKind::".len();
        let name_len = MATTE_ICONS_RS[start..]
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(0);
        if name_len == 0 {
            pos = start;
            continue;
        }
        let name = &MATTE_ICONS_RS[start..start + name_len];
        let after_name = &MATTE_ICONS_RS[start + name_len..];
        let trimmed = after_name.trim_start();
        if !trimmed.starts_with("=>") {
            pos = start + name_len;
            continue;
        }
        let rsx_pos = start + name_len + after_name.find("rsx!").unwrap_or(0);
        let Some(open_rel) = MATTE_ICONS_RS[rsx_pos..].find('{') else {
            break;
        };
        let open_idx = rsx_pos + open_rel;
        let Some(close_idx) = find_matching_brace(MATTE_ICONS_RS, open_idx) else {
            break;
        };
        let body = &MATTE_ICONS_RS[open_idx + 1..close_idx];
        let svg = parse_svg_elements(body);
        if !svg.is_empty() {
            icons.insert(name.to_owned(), svg);
        }
        pos = close_idx + 1;
    }

    // Extract canonical PiuLinkMark (3 path `d` attributes).
    if let Some(mark_start) = MATTE_ICONS_RS.find("pub fn PiuLinkMark") {
        let mark_end = MATTE_ICONS_RS[mark_start..]
            .find("pub fn Icon")
            .map(|r| mark_start + r)
            .unwrap_or(MATTE_ICONS_RS.len());
        let mark_src = &MATTE_ICONS_RS[mark_start..mark_end];
        let mut paths = Vec::new();
        let mut p = 0usize;
        while let Some(rel) = mark_src[p..].find("d: \"") {
            let s = p + rel + 4;
            if let Some(end) = mark_src[s..].find('"') {
                paths.push(html_escape_attr(&mark_src[s..s + end]));
                p = s + end + 1;
            } else {
                break;
            }
        }
        if paths.len() >= 3 {
            icons.insert(
                "Mark".to_owned(),
                format!(
                    r#"<g fill="none" stroke="currentColor" stroke-width="88" stroke-linecap="round" stroke-linejoin="round"><path d="{}"/><path d="{}"/></g><path d="{}" fill="currentColor" stroke="none"/>"#,
                    paths[0], paths[1], paths[2]
                ),
            );
        }
    }

    icons
}

pub fn build_canonical_theme() -> Result<&'static str, &'static str> {
    const START: &str = "r#\"";
    const END: &str = "\"#;";
    let s = MATTE_THEME_RS.find(START).ok_or("missing theme start")? + START.len();
    let e = MATTE_THEME_RS.rfind(END).ok_or("missing theme end")?;
    if e <= s {
        return Err("invalid theme bounds");
    }
    Ok(&MATTE_THEME_RS[s..e])
}

/// Builds the complete macOS Matte Glass HTML document purely in Rust (zero C#).
pub fn build_macos_matte_html() -> Result<String, &'static str> {
    let theme = build_canonical_theme()?;
    let icons = build_canonical_icons();
    if icons.len() < 40 || !icons.contains_key("Mark") {
        return Err("failed to extract canonical Matte Glass icons");
    }
    let icons_json = serde_json::to_string(&icons).map_err(|_| "failed to serialize icons")?;
    Ok(MATTE_WORKSPACE_HTML
        .replace("/* PIULINK_CANONICAL_THEME */", theme)
        .replace("/* PIULINK_CANONICAL_ICONS */", &icons_json))
}
