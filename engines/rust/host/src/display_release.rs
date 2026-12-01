use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayRelease {
    pub delay: Duration,
    on_disconnect: bool,
}

impl Default for DisplayRelease {
    fn default() -> Self {
        Self {
            delay: Duration::from_secs(3),
            on_disconnect: false,
        }
    }
}

impl DisplayRelease {
    pub fn read(delay: Option<&str>, on_disconnect: Option<&str>) -> Self {
        let delay = delay
            .and_then(|value| {
                let value = value
                    .strip_prefix('"')
                    .and_then(|text| text.strip_suffix('"'))
                    .unwrap_or(value);
                if let Some(hex) = value.strip_prefix("0x") {
                    i32::from_str_radix(hex, 16).ok()
                } else {
                    value.parse::<i32>().ok()
                }
            })
            .and_then(|value| u64::try_from(value).ok())
            .map(Duration::from_millis)
            .unwrap_or_else(|| Self::default().delay);
        let on_disconnect = on_disconnect.is_some_and(|value| {
            matches!(value, "true" | "yes" | "enable" | "enabled" | "on") || value.contains('1')
        });
        Self {
            delay,
            on_disconnect,
        }
    }

    pub fn wait_for_application(self, application_running: bool) -> bool {
        application_running && !self.on_disconnect
    }
}
