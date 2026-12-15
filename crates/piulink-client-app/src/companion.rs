use anyhow::{bail, Context, Result};
use serde::{Deserialize, Deserializer, Serialize};

fn deserialize_null_default<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// Models aligned with `contracts/companion-v1.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Resolution {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayMode {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayInfo {
    pub capture_index: u32,
    pub device_id: String,
    pub name: String,
    #[serde(default)]
    pub windows_name: String,
    #[serde(default)]
    pub session_output_key: Option<String>,
    #[serde(default)]
    pub bounds: Option<DisplayBounds>,
    pub is_primary: bool,
    pub is_virtual: bool,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub refresh_rate: Option<u32>,
    #[serde(default)]
    pub scale_percent: Option<u32>,
    #[serde(default)]
    pub scale_options: Vec<u32>,
    #[serde(default)]
    pub modes: Vec<DisplayMode>,
    pub is_selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionInventory {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub exclusive_display: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub supports_session_displays: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub supports_session_output_keys: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub supports_virtual_desktop_resize: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub supports_window_gathering: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub supports_display_scaling: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub virtual_resolutions: Vec<Resolution>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub virtual_refresh_rates: Vec<u32>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub displays: Vec<DisplayInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplaySelectionRequest {
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub exclusive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionReady {
    pub status: String,
}

impl CompanionReady {
    pub fn is_ready(&self) -> bool {
        self.status.eq_ignore_ascii_case("ready")
    }
}

impl CompanionInventory {
    pub fn from_json(raw: &str) -> Result<Self> {
        serde_json::from_str(raw).context("parse companion inventory JSON")
    }

    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string(self).context("serialize companion inventory JSON")
    }

    pub fn selected_display(&self) -> Option<&DisplayInfo> {
        self.displays.iter().find(|d| d.is_selected)
    }

    pub fn virtual_display(&self) -> Option<&DisplayInfo> {
        self.displays.iter().find(|d| d.is_virtual)
    }

    pub fn find_by_device_id(&self, device_id: &str) -> Option<&DisplayInfo> {
        self.displays
            .iter()
            .find(|d| d.device_id.eq_ignore_ascii_case(device_id.trim()))
    }

    /// Builds a validated selection request for a display in this inventory.
    pub fn build_selection_request(
        &self,
        device_id: Option<&str>,
        exclusive: bool,
        mode: Option<DisplayMode>,
    ) -> Result<DisplaySelectionRequest> {
        if let Some(id) = device_id {
            let Some(disp) = self.find_by_device_id(id) else {
                bail!("display deviceId not found in inventory: {id}");
            };
            if let Some(m) = mode {
                if disp.is_virtual && !disp.modes.is_empty() && !disp.modes.contains(&m) {
                    bail!(
                        "requested virtual display mode {}x{}@{} is not supported by {}",
                        m.width,
                        m.height,
                        m.fps,
                        disp.device_id
                    );
                }
                return Ok(DisplaySelectionRequest {
                    device_id: Some(disp.device_id.clone()),
                    exclusive,
                    width: Some(m.width),
                    height: Some(m.height),
                    fps: Some(m.fps),
                });
            }
            Ok(DisplaySelectionRequest {
                device_id: Some(disp.device_id.clone()),
                exclusive,
                width: None,
                height: None,
                fps: None,
            })
        } else {
            Ok(DisplaySelectionRequest {
                device_id: None,
                exclusive,
                width: None,
                height: None,
                fps: None,
            })
        }
    }
}

impl DisplaySelectionRequest {
    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string(self).context("serialize display selection request")
    }

    pub fn from_json(raw: &str) -> Result<Self> {
        serde_json::from_str(raw).context("parse display selection request")
    }
}

pub fn parse_ready_response(raw: &str) -> Result<CompanionReady> {
    serde_json::from_str(raw).context("parse companion ready response")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_selection_accepts_explicit_null_boolean_fields() {
        let req = DisplaySelectionRequest::from_json(
            r#"{"deviceId":"linux-x11-DP-0","exclusive":null,"width":null,"height":null,"fps":null}"#,
        )
        .expect("explicit null exclusive boolean must default to false");
        assert_eq!(req.device_id.as_deref(), Some("linux-x11-DP-0"));
        assert!(!req.exclusive);
        assert_eq!(req.width, None);
        assert_eq!(req.height, None);
        assert_eq!(req.fps, None);
    }
}
