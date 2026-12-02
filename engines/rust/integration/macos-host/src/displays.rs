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
    #[serde(skip)]
    virtual_display: bool,
}

pub(crate) struct Inventory(Vec<Display>);

pub(crate) struct PreparedDisplay {
    pub request: Uuid,
    pub display: u32,
    pub permit: Option<Zeroizing<String>>,
}

pub(crate) const SESSION_PATH: &str = "/v1/displays/session";
pub(crate) const SESSION_BODY_LIMIT: usize = 1024;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SessionAction {
    List,
    Capture(u32),
    Unsupported(&'static str),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionCommand {
    session_id: String,
    action: String,
    key: Option<String>,
    expected_count: Option<i32>,
    width: Option<i32>,
    height: Option<i32>,
    fps: Option<i32>,
    exclusive: Option<bool>,
}

pub(crate) fn session_request(body: &[u8]) -> Result<(Uuid, SessionAction), SelectionError> {
    let command: SessionCommand = serde_json::from_slice(body).map_err(|_| INVALID)?;
    let session = request_id(&command.session_id)?;
    let key = command.key.as_deref();
    let output_key = key.is_some_and(|key| {
        display_id(key).is_some() || key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit())
    });
    let action = command.action.as_str();
    if (action != "stream-mode" && command.fps.is_some())
        || (!matches!(
            action,
            "stream-mode" | "resize" | "resize-stream" | "resize-display-stream"
        ) && (command.width.is_some() || command.height.is_some()))
        || (action != "create" && command.expected_count.is_some())
    {
        return Err(INVALID);
    }
    let dimensions = command.width.zip(command.height);
    let action = match action {
        "list" if key.is_none() => SessionAction::List,
        "capture" => SessionAction::Capture(key.and_then(display_id).ok_or(INVALID)?),
        "enable" | "disable" if output_key => SessionAction::Unsupported("output_protected"),
        "create"
            if key.is_none() && command.expected_count.is_some_and(|n| (0..16).contains(&n)) =>
        {
            SessionAction::Unsupported("output_unavailable")
        }
        "resize" | "resize-stream" | "resize-display-stream"
            if output_key && dimensions.is_some_and(|(w, h)| w > 0 && h > 0) =>
        {
            SessionAction::Unsupported("display_mode_unavailable")
        }
        "stream-mode"
            if output_key
                && command.fps.is_some_and(|fps| (15..=240).contains(&fps))
                && dimensions.is_some_and(|(w, h)| {
                    (320..=8192).contains(&w)
                        && (240..=8192).contains(&h)
                        && w % 2 == 0
                        && h % 2 == 0
                }) =>
        {
            SessionAction::Unsupported("display_mode_unavailable")
        }
        _ => return Err(INVALID),
    };
    let action = if command.exclusive == Some(true) {
        SessionAction::Unsupported("output_protected")
    } else {
        action
    };
    Ok((session, action))
}

fn display_id(device: &str) -> Option<u32> {
    let id = device.strip_prefix("macos:")?.parse().ok()?;
    (id != 0).then_some(id)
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
    pub(crate) fn mark_virtual(&mut self, ids: &[u32]) {
        for display in &mut self.0 {
            display.virtual_display = ids.contains(&display.id);
        }
    }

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
        let displays: Vec<_> = self
            .0
            .iter()
            .enumerate()
            .map(|(index, display)| {
                json!({
                        "captureIndex": index,
                        "deviceId": format!("macos:{}", display.id),
                        "name": display_name(display, index),
                        "isPrimary": display.main,
                "isVirtual": display.virtual_display,
                        "width": display.width,
                        "height": display.height,
                        "isSelected": selected == Some(display.id),
                    })
            })
            .collect();
        json!({
            "exclusiveDisplay": false,
            "displays": displays,
            "virtualResolutions": [],
            "virtualRefreshRates": [],
            "supportsWindowGathering": false,
            "supportsDisplayScaling": false,
            "supportsSessionDisplays": true,
            "supportsVirtualDesktopResize": false,
        })
    }

    pub fn contains(&self, id: u32) -> bool {
        self.0.iter().any(|display| display.id == id)
    }

    pub fn session_response(&self, selected: u32, width: u32, height: u32, fps: u32) -> Value {
        let outputs: Vec<_> = self
            .0
            .iter()
            .enumerate()
            .map(|(index, display)| {
                json!({
                    "key": format!("macos:{}", display.id),
                    "name": display_name(display, index),
                    "active": true,
                "virtual": display.virtual_display,
                    "capture": display.id == selected,
                })
            })
            .collect();
        json!({
            "outputs": outputs,
            "virtualCount": null,
            "createStatus": "unsupported",
            "virtualDesktop": null,
            "captureDesktop": null,
            "encodedVideo": {"width": width, "height": height, "fps": fps},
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
            Some(device) => Some(display_id(&device).ok_or(INVALID)?),
            None => fallback.or_else(|| {
                self.0
                    .iter()
                    .find(|display| display.main)
                    .map(|display| display.id)
            }),
        };
        let target = target.filter(|id| self.contains(*id)).ok_or(UNSUPPORTED)?;
        Ok(PreparedDisplay {
            request: id,
            display: target,
            permit: request.access_permit.map(Zeroizing::new),
        })
    }
}

fn display_name(display: &Display, index: usize) -> String {
    if display.virtual_display {
        format!("虚拟显示器 {}", index + 1)
    } else if display.main {
        "主显示器".to_string()
    } else {
        format!("显示器 {}", index + 1)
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
        assert_eq!(response["supportsSessionDisplays"], true);
        assert_eq!(response["supportsVirtualDesktopResize"], false);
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
    fn only_host_owned_displays_are_marked_virtual_and_remain_selectable() {
        let mut inventory = inventory();
        inventory.mark_virtual(&[2, 99]);
        let inventory_json = inventory.response(Some(2));
        assert_eq!(inventory_json["displays"].as_array().unwrap().len(), 2);
        assert_eq!(inventory_json["displays"][0]["isVirtual"], false);
        assert_eq!(inventory_json["displays"][1]["isVirtual"], true);
        assert_eq!(inventory_json["supportsVirtualDesktopResize"], false);
        let current = inventory.session_response(2, 1280, 720, 30);
        assert_eq!(current["outputs"][1]["virtual"], true);
        assert_eq!(current["outputs"][1]["capture"], true);
        let selection = json!({"requestId": REQUEST, "deviceId": "macos:2"});
        assert_eq!(
            inventory
                .selection(selection.to_string().as_bytes(), None)
                .unwrap()
                .display,
            2
        );
    }

    #[test]
    fn live_display_state_identifies_captured_physical_output_and_encoder() {
        let response = inventory().session_response(2, 1600, 900, 60);
        assert_eq!(
            response,
            json!({
                "outputs": [
                    {"key":"macos:1", "name":"主显示器", "active":true, "virtual":false, "capture":false},
                    {"key":"macos:2", "name":"显示器 2", "active":true, "virtual":false, "capture":true},
                ],
                "virtualCount":null,
                "createStatus":"unsupported",
                "virtualDesktop":null,
                "captureDesktop":null,
                "encodedVideo":{"width":1600,"height":900,"fps":60},
            })
        );
    }

    #[test]
    fn live_commands_check_identifiers_and_windows_action_shapes() {
        let parse = |action: Value| {
            let mut body = json!({"sessionId": REQUEST});
            body.as_object_mut()
                .unwrap()
                .extend(action.as_object().unwrap().clone());
            session_request(&serde_json::to_vec(&body).unwrap()).map(|(_, action)| action)
        };
        for (command, expected) in [
            (json!({"action":"list"}), SessionAction::List),
            (
                json!({"action":"capture","key":"macos:2"}),
                SessionAction::Capture(2),
            ),
            (
                json!({"action":"disable","key":"macos:2"}),
                SessionAction::Unsupported("output_protected"),
            ),
            (
                json!({"action":"capture","key":"macos:2","exclusive":true}),
                SessionAction::Unsupported("output_protected"),
            ),
            (
                json!({"action":"create","expectedCount":0}),
                SessionAction::Unsupported("output_unavailable"),
            ),
            (
                json!({"action":"resize","key":"a".repeat(64),"width":1,"height":1}),
                SessionAction::Unsupported("display_mode_unavailable"),
            ),
            (
                json!({"action":"stream-mode","key":"macos:2","width":1920,"height":1080,"fps":60}),
                SessionAction::Unsupported("display_mode_unavailable"),
            ),
        ] {
            assert_eq!(parse(command).unwrap(), expected);
        }
        for command in [
            json!({"action":"list","key":"macos:2"}),
            json!({"action":"capture","key":"macos:0"}),
            json!({"action":"capture","key":"macos:2","expectedCount":0}),
            json!({"action":"enable","key":"wrong"}),
            json!({"action":"create","expectedCount":16}),
            json!({"action":"resize","key":"macos:2","width":0,"height":300}),
            json!({"action":"stream-mode","key":"macos:2","width":1921,"height":1080,"fps":60}),
            json!({"action":"exclusive","key":"macos:2"}),
        ] {
            assert_eq!(parse(command).unwrap_err().status, 400);
        }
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
