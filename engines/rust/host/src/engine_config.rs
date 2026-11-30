// Sunshine options can span lines inside a list, including lists for other settings.
// Treat # and brackets inside a JSON string as literal command characters.
pub fn option(config: &str, name: &str) -> Option<String> {
    let mut lines = config.trim_start_matches('\u{feff}').lines();
    while let Some(line) = lines.next() {
        let Some((key, raw)) = line.split_once('=') else {
            continue;
        };
        if key.contains('#') {
            continue;
        }
        let wanted = key.trim() == name;
        let raw = raw.trim_start();
        if !raw.starts_with('[') {
            let value = raw.split('#').next().unwrap_or("").trim();
            if wanted && !value.is_empty() {
                return Some(value.to_owned());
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
                if wanted {
                    data.push(c);
                }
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
                        '[' => depth += 1,
                        ']' => {
                            depth -= 1;
                            if depth == 0 {
                                break 'list;
                            }
                        }
                        _ => {}
                    }
                }
            }
            if wanted {
                data.push('\n');
            }
        }
        if wanted {
            return Some(data);
        }
    }
    None
}

// Match bool_f for existing Sunshine profiles, including legacy values containing '1'.
pub fn stream_audio(config: &str) -> bool {
    enabled(config, "stream_audio")
}

pub fn enabled(config: &str, key: &str) -> bool {
    option(config, key).is_none_or(|value| {
        matches!(value.as_str(), "true" | "yes" | "enable" | "enabled" | "on") || value.contains('1')
    })
}

#[derive(Default)]
pub struct VideoSettings {
    pub capture: Option<String>,
    pub encoder: Option<String>,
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
