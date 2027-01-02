pub(crate) fn is_valid_configured_port(port: u16) -> bool {
    if !(1024..=65514).contains(&port) {
        return false;
    }
    let derived = [
        port,
        port - 5,
        port + 1,
        port + 9,
        port + 10,
        port + 11,
        port + 21,
    ];
    !derived.iter().any(|p| (48011..=48013).contains(p))
}

pub(crate) fn parse_configured_port(config: &str) -> Option<u16> {
    let mut selected = None;
    for raw in config.trim_start_matches('\u{feff}').lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("port") {
            if let Ok(port) = value.trim().parse::<u16>() {
                if is_valid_configured_port(port) {
                    selected = Some(port);
                }
            }
        }
    }
    selected
}
