use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt::Write;

fn structured(value: &str) -> bool {
    value.starts_with('[')
        || value.strip_prefix('{').is_some_and(|body| {
            let body = body.trim_start();
            body.is_empty() || body.starts_with(['"', '}'])
        })
}

// Sunshine options can span lines inside a list, including lists for other settings.
// Treat # and brackets inside a JSON string as literal command characters.
fn entries(config: &str) -> impl Iterator<Item = (&str, String)> {
    let mut lines = config.trim_start_matches('\u{feff}').lines();
    std::iter::from_fn(move || {
        while let Some(line) = lines.next() {
            let Some((key, raw)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            if key.is_empty() || key.contains('#') {
                continue;
            }
            let raw = raw.trim_start();
            if !structured(raw) {
                let value = raw.split('#').next().unwrap_or("");
                if !value.trim_end().is_empty() {
                    return Some((key, value.to_owned()));
                }
                continue;
            }
            let mut data = String::new();
            let mut depth = 0usize;
            let mut quoted = false;
            let mut escaped = false;
            'list: for part in std::iter::once(raw).chain(lines.by_ref()) {
                for c in part.chars() {
                    if !quoted && c == '#' {
                        break;
                    }
                    data.push(c);
                    if quoted {
                        if escaped {
                            escaped = false;
                        } else if c == '\\' {
                            escaped = true;
                        } else if c == '"' {
                            quoted = false;
                        }
                    } else {
                        match c {
                            '"' => quoted = true,
                            '[' | '{' => depth += 1,
                            ']' | '}' => {
                                depth -= 1;
                                if depth == 0 {
                                    break 'list;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                data.push('\n');
            }
            return Some((key, data));
        }
        None
    })
}

pub fn option(config: &str, name: &str) -> Option<String> {
    entries(config).find_map(|(key, value)| {
        (key == name).then(|| {
            if structured(&value) {
                value
            } else {
                value.trim_end().to_owned()
            }
        })
    })
}

pub fn options(config: &str) -> BTreeMap<&str, String> {
    let mut options = BTreeMap::new();
    for (key, value) in entries(config) {
        options.entry(key).or_insert(value);
    }
    options
}

pub fn serialize(document: &Value) -> Result<String> {
    let entries = document
        .as_object()
        .context("expected a configuration object")?;
    let mut output = String::new();
    for (key, value) in entries {
        ensure!(
            !key.is_empty()
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
            "invalid configuration option name"
        );
        let value = match value {
            Value::Null => continue,
            Value::String(text) if text.is_empty() => continue,
            Value::String(text) if structured(text.trim_start()) => {
                serde_json::from_str::<Value>(text)
                    .with_context(|| format!("invalid JSON value for {key}"))?;
                text.clone()
            }
            Value::String(text) => {
                ensure!(
                    !text.contains(['\r', '\n', '\0', '#']),
                    "invalid scalar value for {key}"
                );
                text.clone()
            }
            other => other.to_string(),
        };
        writeln!(output, "{key} = {value}")?;
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn configuration_round_trips_guid_and_multiline_object() {
        let display = "{03359fa9-133a-53b3-9115-3abcc2342abd}";
        let mapping = "{\n  \"mixed\":[{\"note\":\"leave # and ] as text\"}]\n}";
        let settings =
            serialize(&json!({"output_name":display,"dd_mode_remapping":mapping})).unwrap();
        let options = options(&settings);
        assert_eq!(options["output_name"], display);
        assert_eq!(options["dd_mode_remapping"], mapping);
        assert!(serialize(&json!({"encoder":"software\nport = 80"})).is_err());
    }

    #[test]
    fn upnp_requires_an_explicit_affirmative_option() {
        for config in [
            "",
            "upnp=0",
            "upnp=disabled",
            "upnp=invalid1",
            "upnp=0\nupnp=1",
        ] {
            assert!(!upnp_enabled(config));
        }
        for value in ["1", "true", "yes", "enable", "enabled", "on"] {
            assert!(upnp_enabled(&format!("upnp = {value} # saved option")));
        }
    }
}

// Match bool_f for existing Sunshine profiles, including legacy values containing '1'.
pub fn stream_audio(config: &str) -> bool {
    enabled(config, "stream_audio")
}

pub fn upnp_enabled(config: &str) -> bool {
    option(config, "upnp").is_some_and(|value| {
        matches!(
            value.as_str(),
            "1" | "true" | "yes" | "enable" | "enabled" | "on"
        )
    })
}

pub fn enabled(config: &str, key: &str) -> bool {
    option(config, key).is_none_or(|value| {
        matches!(value.as_str(), "true" | "yes" | "enable" | "enabled" | "on")
            || value.contains('1')
    })
}

pub fn locale(config: &str) -> String {
    const LOCALES: &[&str] = &[
        "bg", "cs", "de", "en", "en_GB", "en_US", "es", "fr", "hu", "it", "ja", "ko", "pl", "pt",
        "pt_BR", "ru", "sv", "tr", "uk", "vi", "zh", "zh_TW",
    ];
    // The original restricted option tests the untrimmed value before
    // accepting a locale. In particular, "zh # comment" falls back to "en".
    entries(config)
        .find_map(|(key, value)| (key == "locale").then_some(value))
        .filter(|value| LOCALES.contains(&value.as_str()))
        .unwrap_or_else(|| "en".into())
}

#[derive(Default)]
pub struct VideoSettings {
    pub capture: Option<String>,
    pub encoder: Option<String>,
    pub output: Option<String>,
    pub hevc: i32,
    pub av1: i32,
}

impl VideoSettings {
    pub fn read(config: &str) -> Self {
        let mode = |key| {
            option(config, key)
                .and_then(|value| value.parse().ok())
                .filter(|value| (0..=3).contains(value))
                .unwrap_or(0)
        };
        Self {
            capture: option(config, "capture"),
            encoder: option(config, "encoder"),
            output: option(config, "output_name"),
            hevc: mode("hevc_mode"),
            av1: mode("av1_mode"),
        }
    }
}

#[derive(Clone, Default)]
pub struct AudioSinks {
    pub physical: Option<String>,
    pub virtual_sink: Option<String>,
}

impl AudioSinks {
    pub fn read(config: &str) -> Self {
        Self {
            physical: option(config, "audio_sink"),
            virtual_sink: option(config, "virtual_sink"),
        }
    }
}
