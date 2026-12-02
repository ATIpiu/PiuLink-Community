use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Deserialize)]
struct Display {
    id: u32,
    width: u32,
    height: u32,
    main: bool,
}

pub(crate) struct Inventory(Vec<Display>);

pub(crate) struct PreparedDisplay {
    pub request: Uuid,
    pub display: u32,
    pub permit: Option<Zeroizing<String>>,
}

#[derive(Debug)]
pub(crate) struct SelectionError {
    pub status: u16,
    pub code: &'static str,
}

const INVALID: SelectionError = SelectionError {
    status: 400,
    code: "invalid_request",
};
const UNSUPPORTED: SelectionError = SelectionError {
    status: 409,
    code: "display_mode_unavailable",
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Selection {
    request_id: String,
    device_id: Option<String>,
    #[serde(default)]
    exclusive: bool,
    gather_windows: Option<bool>,
    scale_percent: Option<u32>,
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<u32>,
    access_permit: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LeaseRequest {
    request_id: String,
    action: String,
}

fn request_id(value: &str) -> Result<Uuid, SelectionError> {
    if value.len() != 36 {
        return Err(INVALID);
    }
    let id = Uuid::parse_str(value).map_err(|_| INVALID)?;
    if id.is_nil() {
        return Err(INVALID);
    }
    Ok(id)
}

pub(crate) fn abort_request(body: &[u8]) -> Result<Uuid, SelectionError> {
    let request: LeaseRequest = serde_json::from_slice(body).map_err(|_| INVALID)?;
    if request.action != "abort" {
        return Err(INVALID);
    }
    request_id(&request.request_id)
}

impl Inventory {
    pub fn read(capture: &Path) -> Result<Self> {
        let mut child = Command::new(capture)
            .arg("--list-displays")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("start display inventory helper")?;
        let deadline = Instant::now() + Duration::from_secs(2);
        let result = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
                Ok(None) => break Err(anyhow::anyhow!("display inventory timed out")),
                Err(error) => break Err(error.into()),
            }
        };
        match result {
            Ok(status) if status.success() => {
                let output = child.wait_with_output()?;
                Self::decode(&output.stdout)
            }
            Ok(status) => bail!("display inventory helper failed ({status})"),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(error)
            }
        }
    }

    fn decode(data: &[u8]) -> Result<Self> {
        ensure!(data.len() <= 16_384, "display inventory exceeds size limit");
        let rows: Vec<Display> =
            serde_json::from_slice(data).context("decode display inventory")?;
        ensure!(rows.len() <= 128, "too many active displays");
        let mut ids = HashSet::new();
        ensure!(
            rows.iter().all(|d| {
                d.id != 0
                    && (100..=99_999).contains(&d.width)
                    && (100..=99_999).contains(&d.height)
                    && ids.insert(d.id)
            }),
            "invalid display inventory"
        );
        Ok(Self(rows))
    }

    pub fn response(&self, selected: Option<u32>) -> Value {
        let selected =
            selected.or_else(|| self.0.iter().find(|display| display.main).map(|d| d.id));
        let displays: Vec<_> = self.0.iter().enumerate().map(|(index, display)| json!({
            "captureIndex": index,
            "deviceId": format!("macos:{}", display.id),
            "name": if display.main { "主显示器".to_string() } else { format!("显示器 {}", index + 1) },
            "isPrimary": display.main,
            "isVirtual": false,
            "width": display.width,
            "height": display.height,
            "isSelected": selected == Some(display.id),
        })).collect();
        json!({
            "exclusiveDisplay": false,
            "displays": displays,
            "virtualResolutions": [],
            "virtualRefreshRates": [],
            "supportsWindowGathering": false,
            "supportsDisplayScaling": false,
            "supportsVirtualDesktopResize": false,
        })
    }

    pub fn selection(
        &self,
        body: &[u8],
        fallback: Option<u32>,
    ) -> Result<PreparedDisplay, SelectionError> {
        let request: Selection = serde_json::from_slice(body).map_err(|_| INVALID)?;
        let id = request_id(&request.request_id)?;
        if request.exclusive
            || request.gather_windows == Some(true)
            || request.scale_percent.is_some()
            || request.width.is_some()
            || request.height.is_some()
            || request.fps.is_some()
        {
            return Err(UNSUPPORTED);
        }
        let target = match request.device_id {
            Some(device) => Some(
                device
                    .strip_prefix("macos:")
                    .ok_or(INVALID)?
                    .parse()
                    .map_err(|_| INVALID)?,
            ),
            None => fallback.or_else(|| {
                self.0
                    .iter()
                    .find(|display| display.main)
                    .map(|display| display.id)
            }),
        };
        let target = target
            .filter(|id| self.0.iter().any(|display| display.id == *id))
            .ok_or(UNSUPPORTED)?;
        Ok(PreparedDisplay {
            request: id,
            display: target,
            permit: request.access_permit.map(Zeroizing::new),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REQUEST: &str = "2bf7721b-6186-4ce9-be53-c88f852a2ee3";

    fn inventory() -> Inventory {
        Inventory::decode(br#"[{"id":1,"width":1280,"height":720,"main":true},{"id":2,"width":1920,"height":1080,"main":false}]"#).unwrap()
    }

    #[test]
    fn compatible_inventory_and_selection() {
        let inventory = inventory();
        let response = inventory.response(Some(2));
        assert_eq!(response["displays"][1]["deviceId"], "macos:2");
        assert_eq!(response["displays"][1]["isSelected"], true);
        assert_eq!(response["displays"][0]["isPrimary"], true);
        let body = json!({"requestId": REQUEST, "deviceId": "macos:2", "exclusive": false});
        assert_eq!(
            inventory
                .selection(body.to_string().as_bytes(), None)
                .unwrap()
                .display,
            2
        );
        let body = json!({"requestId": REQUEST, "deviceId": null, "exclusive": false});
        assert_eq!(
            inventory
                .selection(body.to_string().as_bytes(), Some(2))
                .unwrap()
                .display,
            2
        );
        assert_eq!(
            inventory
                .selection(body.to_string().as_bytes(), None)
                .unwrap()
                .display,
            1
        );
    }

    #[test]
    fn rejects_unavailable_display_and_unsupported_modes() {
        let inventory = inventory();
        for request in [
            json!({"requestId": REQUEST, "deviceId": "macos:3"}),
            json!({"requestId": REQUEST, "deviceId": "macos:2", "exclusive": true}),
        ] {
            assert_eq!(
                inventory
                    .selection(request.to_string().as_bytes(), None)
                    .err()
                    .unwrap()
                    .status,
                409
            );
        }
        assert!(Inventory::decode(br#"[{"id":1,"width":1280,"height":720,"main":true},{"id":1,"width":640,"height":480,"main":false}]"#).is_err());
        assert_eq!(
            abort_request(
                json!({"requestId": REQUEST, "action": "abort"})
                    .to_string()
                    .as_bytes()
            )
            .unwrap()
            .to_string(),
            REQUEST
        );
    }
}
