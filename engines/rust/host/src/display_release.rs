use std::{collections::BTreeSet, time::Duration};

pub const RETRY_INTERVAL: Duration = Duration::from_secs(5);

pub(crate) fn reverts_at_app_exit(app_id: i32, launched_name: &str) -> bool {
    app_id > 0 && !launched_name.is_empty()
}

pub struct DisplayRetry<Device>(Option<BTreeSet<Device>>);

impl<Device: Ord> Default for DisplayRetry<Device> {
    fn default() -> Self {
        Self(None)
    }
}

impl<Device: Ord> DisplayRetry<Device> {
    pub fn should_attempt(&self, available: &BTreeSet<Device>) -> bool {
        self.0.as_ref() != Some(available)
    }

    pub fn wait_for_change(&mut self, attempted: BTreeSet<Device>) {
        self.0 = Some(attempted);
    }
}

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
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "enable" | "enabled" | "on"
            )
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

#[cfg(test)]
mod tests {
    use super::DisplayRelease;

    #[test]
    fn on_disconnect_parses_strict_boolean_tokens() {
        for truthy in ["1", " 1 ", "true", "TRUE", "yes", "enable", "enabled", "on"] {
            assert!(
                !DisplayRelease::read(None, Some(truthy)).wait_for_application(true),
                "expected {truthy:?} to be truthy"
            );
        }
        for falsy in ["0", "01", "10", "21", "false", "no", "off", ""] {
            assert!(
                DisplayRelease::read(None, Some(falsy)).wait_for_application(true),
                "expected {falsy:?} to be falsy"
            );
        }
    }
}
