use super::{desktop_id, pinned_http_call, valid_pin, DEFAULT_COMPANION_PORT};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use uuid::Uuid;
use zeroize::Zeroizing;

pub fn prepare_desktop(
    host: &str,
    pin: &str,
    cert_pem: &[u8],
    key_pem: &[u8],
    permit: &str,
    request_id: &str,
) -> Result<(), String> {
    prepare_desktop_on_display_at(
        host,
        DEFAULT_COMPANION_PORT,
        pin,
        cert_pem,
        key_pem,
        permit,
        request_id,
        "",
        false,
    )
}

pub fn prepare_desktop_on_display(
    host: &str,
    pin: &str,
    cert: &[u8],
    key: &[u8],
    permit: &str,
    request_id: &str,
    device_id: &str,
    exclusive: bool,
) -> Result<(), String> {
    prepare_desktop_on_display_at(
        host,
        DEFAULT_COMPANION_PORT,
        pin,
        cert,
        key,
        permit,
        request_id,
        device_id,
        exclusive,
    )
}

// The Windows and macOS Hosts can retain a disconnected session for 12 seconds.
pub(super) const DESKTOP_PREPARE_RETRY_LIMIT: Duration = Duration::from_secs(16);
const DESKTOP_PREPARE_REQUEST_LIMIT: Duration = Duration::from_secs(19);
const DESKTOP_PREPARE_POLL_INTERVAL: Duration = Duration::from_millis(350);

pub(super) fn desktop_prepare_conflict(status: u16, error: &str) -> Option<&'static str> {
    match (status, error) {
        (409, "display_recovering") => Some("display_recovering"),
        (409, "stream_active") => Some("stream_active"),
        (409, "display_preparing") => Some("display_preparing"),
        _ => None,
    }
}

pub(super) fn retry_prepared_desktop(
    elapsed: Duration,
    conflict: Option<&'static str>,
    retry_same_permit: bool,
) -> bool {
    conflict.is_some()
        && retry_same_permit
        && elapsed.saturating_add(DESKTOP_PREPARE_POLL_INTERVAL) < DESKTOP_PREPARE_RETRY_LIMIT
}

pub fn prepare_desktop_on_display_at(
    host: &str,
    companion_port: u16,
    pin: &str,
    cert: &[u8],
    key: &[u8],
    permit: &str,
    request_id: &str,
    device_id: &str,
    exclusive: bool,
) -> Result<(), String> {
    if !valid_pin(permit)
        || request_id.len() != 36
        || Uuid::parse_str(request_id).is_err()
        || (!device_id.is_empty() && !desktop_id(device_id))
        || (exclusive && device_id.is_empty())
    {
        return Err("invalid desktop selection".into());
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Selection<'a> {
        exclusive: bool,
        request_id: &'a str,
        access_permit: &'a str,
        #[serde(skip_serializing_if = "str::is_empty")]
        device_id: &'a str,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Reply {
        #[serde(default)]
        status: String,
        #[serde(default)]
        request_id: String,
        #[serde(default)]
        error: String,
        #[serde(default)]
        retry_same_permit: bool,
    }
    let body = Zeroizing::new(
        serde_json::to_vec(&Selection {
            exclusive,
            request_id,
            access_permit: permit,
            device_id,
        })
        .map_err(|e| e.to_string())?,
    );
    let start = std::time::Instant::now();
    loop {
        let timeout = DESKTOP_PREPARE_REQUEST_LIMIT.saturating_sub(start.elapsed());
        if timeout.is_zero() {
            return Err("Host did not confirm this desktop request".into());
        }
        let (status, response) = pinned_http_call(
            host,
            companion_port,
            pin,
            cert,
            key,
            "/v1/displays/select",
            "application/json",
            Some(&body),
            timeout,
            4096,
        )?;
        let reply = serde_json::from_slice::<Reply>(&response).ok();
        if let Some(reply) = &reply {
            let conflict = desktop_prepare_conflict(status, &reply.error);
            if retry_prepared_desktop(start.elapsed(), conflict, reply.retry_same_permit) {
                std::thread::sleep(DESKTOP_PREPARE_POLL_INTERVAL);
                continue;
            }
            if let Some(reason) = conflict {
                return Err(format!("Host could not prepare the desktop ({status}: {reason})"));
            }
        }
        if status != 200 {
            if let Some(reason) = reply.as_ref().map(|r| r.error.trim()).filter(|e| !e.is_empty()) {
                return Err(format!("Host could not prepare the desktop ({status}: {reason})"));
            }
            return Err(format!("Host could not prepare the desktop ({status})"));
        }
        return match reply {
            Some(reply)
                if reply.status == "ready" && reply.request_id.eq_ignore_ascii_case(request_id) =>
            {
                Ok(())
            }
            _ => Err("Host did not confirm this desktop request".into()),
        };
    }
}

pub fn abort_desktop(
    host: &str,
    pin: &str,
    cert: &[u8],
    key: &[u8],
    request_id: &str,
) -> Result<(), String> {
    abort_desktop_at(host, DEFAULT_COMPANION_PORT, pin, cert, key, request_id)
}

pub fn abort_desktop_at(
    host: &str,
    companion_port: u16,
    pin: &str,
    cert: &[u8],
    key: &[u8],
    request_id: &str,
) -> Result<(), String> {
    if request_id.len() != 36 || Uuid::parse_str(request_id).is_err() {
        return Err("invalid desktop lease ID".into());
    }
    let payload =
        serde_json::to_vec(&serde_json::json!({"requestId": request_id, "action": "abort"}))
            .map_err(|e| e.to_string())?;
    let (status, body) = pinned_http_call(
        host,
        companion_port,
        pin,
        cert,
        key,
        "/v1/displays/lease",
        "application/json",
        Some(&payload),
        Duration::from_secs(5),
        4096,
    )?;
    if status != 200 {
        return Err(format!(
            "Host could not release the desktop lease ({status})"
        ));
    }
    let reply: serde_json::Value =
        serde_json::from_slice(&body).map_err(|_| "invalid desktop lease reply")?;
    if reply["status"].as_str() != Some("accepted") {
        return Err("Host did not confirm desktop lease release".into());
    }
    Ok(())
}
