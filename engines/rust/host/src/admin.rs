use crate::{admin_password, app_catalog::changes::Change, identity::certificate, listener::HostAddress, paired_clients, Host};
use anyhow::{ensure, Context, Result};
use base64ct::{Base64, Encoding};
use rustls::{ServerConnection, StreamOwned};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::{self, BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::{atomic::{AtomicUsize, Ordering}, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;
use crate::windows_credentials::WindowsVault;

#[path = "admin_csrf.rs"]
mod csrf;

struct Permit {
    owner: [u8; 32],
    address: HostAddress,
    expires: Instant,
}
struct DisplayLease {
    output: Option<String>,
    owner: [u8; 32],
    mode: String,
    ready: bool,
    shared: bool,
    expires: Instant,
}

const MAX_GRANT_SLOTS: usize = 16;

#[derive(Default)]
struct Grants {
    permits: HashMap<String, Permit>,
    displays: HashMap<String, DisplayLease>,
}

impl Grants {
    fn prune_expired(&mut self, now: Instant) {
        self.permits.retain(|_, p| p.expires > now);
        self.displays.retain(|_, l| l.expires > now);
    }
}
#[derive(Default)]
pub struct Gate(Mutex<Grants>);

#[derive(Debug, Clone, PartialEq, Eq)]
enum PrepareOutcome {
    Ready,
    Conflict(&'static str),
    DisplayNotReady(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchGateRejection {
    MissingPermit,
    DisplayNotPrepared,
    MissingPermitAndDisplay,
}

impl LaunchGateRejection {
    pub fn code(self) -> &'static str {
        match self {
            Self::MissingPermit => "launch_permit_missing",
            Self::DisplayNotPrepared => "display_not_prepared",
            Self::MissingPermitAndDisplay => "launch_gate_not_ready",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::MissingPermit => "Launch permit is missing or expired",
            Self::DisplayNotPrepared => "Display preparation gate is not ready",
            Self::MissingPermitAndDisplay => "Launch permit and display preparation gate are not ready",
        }
    }
}

impl Gate {
    fn lock(&self) -> std::sync::MutexGuard<'_, Grants> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn arm(&self, id: &str, owner: [u8; 32], address: HostAddress) -> Result<()> {
        ensure!(
            id.len() == 36 && uuid::Uuid::parse_str(id).is_ok() && !address.ip().is_unspecified(),
            "invalid launch binding"
        );
        let key = id.to_ascii_lowercase();
        let now = Instant::now();
        let mut grants = self.lock();
        grants.prune_expired(now);
        if !grants.permits.contains_key(&key) && grants.permits.len() >= MAX_GRANT_SLOTS {
            if let Some(oldest) = grants
                .permits
                .iter()
                .min_by_key(|(_, p)| p.expires)
                .map(|(k, _)| k.clone())
            {
                grants.permits.remove(&oldest);
            }
        }
        grants.permits.insert(
            key,
            Permit {
                owner,
                address,
                expires: now + Duration::from_secs(60),
            },
        );
        Ok(())
    }
    fn revoke(&self, owner: Option<[u8; 32]>) {
        let mut grants = self.lock();
        match owner {
            Some(o) => grants.permits.retain(|_, p| p.owner != o),
            None => grants.permits.clear(),
        }
    }
    fn prepare(&self, obj: &Value, busy: impl FnOnce() -> bool) -> Result<PrepareOutcome> {
        self.prepare_with_output_resolver(obj, busy, resolve_output_index_with_retry)
    }

    fn prepare_with_output_resolver(
        &self,
        obj: &Value,
        busy: impl FnOnce() -> bool,
        resolve_output: impl FnOnce(&str) -> Result<u32>,
    ) -> Result<PrepareOutcome> {
        let id = obj["requestId"]
            .as_str()
            .context("missing display request ID")?;
        let owner = digest(obj["owner"].as_str().context("missing owner")?)?;
        ensure!(
            id.len() == 36 && uuid::Uuid::parse_str(id).is_ok(),
            "invalid display request ID"
        );
        let action = obj["action"].as_str().unwrap_or("");
        let output = obj["output"].as_str().filter(|s| !s.is_empty());
        if action != "abort" {
            if !action.is_empty() {
                anyhow::bail!("unsupported display action");
            }
            if let Some(output_id) = output {
                ensure!(
                    obj["ready"] == true && output_id.len() <= 64,
                    "invalid capture selection"
                );
                ensure!(
                    uuid::Uuid::parse_str(output_id).is_ok(),
                    "invalid capture selection: output is not a valid display UUID"
                );
                if let Err(err) = resolve_output(output_id) {
                    return Ok(PrepareOutcome::DisplayNotReady(
                        sanitize_admin_error_detail(&err),
                    ));
                }
            }
        }
        let key = id.to_ascii_lowercase();
        let mut grants = self.lock();
        let now = Instant::now();
        grants.prune_expired(now);
        if action == "abort" {
            if grants
                .displays
                .get(&key)
                .is_some_and(|l| l.owner == owner)
            {
                grants.displays.remove(&key);
            }
            return Ok(PrepareOutcome::Ready);
        }
        if busy() {
            return Ok(PrepareOutcome::Conflict("stream active"));
        }
        let shared = obj["shared"] == true && output.is_none();
        if !shared {
            let other_exclusive = grants
                .displays
                .values()
                .any(|l| l.owner != owner && !l.shared);
            if other_exclusive {
                return Ok(PrepareOutcome::Conflict(
                    "another display session owns the desktop",
                ));
            }
            // Supersede any stale non-shared pre-launch lease owned by the same owner.
            grants
                .displays
                .retain(|k, l| k == &key || l.owner != owner || l.shared);
        }
        let mode = obj["mode"].as_str().unwrap_or("");
        ensure!(mode.len() <= 48, "invalid display mode");
        let ready = obj["ready"]
            .as_bool()
            .context("missing display readiness")?;
        // Keep unconsumed pre-launch display leases short (20s instead of 60s) so a
        // disconnected/monitor-off client never blocks reconnects with stale 409 lockouts.
        let expires = now + Duration::from_secs(20);
        if !grants.displays.contains_key(&key) && grants.displays.len() >= MAX_GRANT_SLOTS {
            if let Some(oldest) = grants
                .displays
                .iter()
                .min_by_key(|(_, l)| l.expires)
                .map(|(k, _)| k.clone())
            {
                grants.displays.remove(&oldest);
            }
        }
        grants.displays.insert(
            key,
            DisplayLease {
                output: output.map(str::to_owned),
                owner,
                mode: mode.into(),
                ready,
                shared,
                expires,
            },
        );
        Ok(PrepareOutcome::Ready)
    }
    pub fn launch<T>(
        &self,
        id: Option<&String>,
        cert: &[u8],
        address: HostAddress,
        mode: Option<&String>,
        start: impl FnOnce(Option<String>) -> T,
    ) -> Option<T> {
        self.launch_checked(id, cert, address, mode, |output| {
            Ok::<_, std::convert::Infallible>(Some(start(output)))
        })
        .map(|res| res.unwrap().unwrap())
    }

    pub fn launch_checked<T, E>(
        &self,
        id: Option<&String>,
        cert: &[u8],
        address: HostAddress,
        mode: Option<&String>,
        start: impl FnOnce(Option<String>) -> std::result::Result<Option<T>, E>,
    ) -> Option<std::result::Result<Option<T>, E>> {
        self.launch_checked_with_share(id, cert, address, mode, |output, _shared| start(output))
    }

    pub fn pending_state(&self) -> (bool, bool) {
        let grants = self.lock();
        let now = Instant::now();
        let launch_pending = grants.permits.values().any(|p| p.expires > now);
        let display_prepared = grants.displays.values().any(|l| l.expires > now);
        (launch_pending, display_prepared)
    }

    pub fn launch_checked_with_share<T, E>(
        &self,
        id: Option<&String>,
        cert: &[u8],
        address: HostAddress,
        mode: Option<&String>,
        start: impl FnOnce(Option<String>, bool) -> std::result::Result<Option<T>, E>,
    ) -> Option<std::result::Result<Option<T>, E>> {
        self.launch_checked_with_share_diagnosed(id, cert, address, mode, start)
            .ok()
    }

    pub fn launch_checked_with_share_diagnosed<T, E>(
        &self,
        id: Option<&String>,
        cert: &[u8],
        address: HostAddress,
        mode: Option<&String>,
        start: impl FnOnce(Option<String>, bool) -> std::result::Result<Option<T>, E>,
    ) -> std::result::Result<std::result::Result<Option<T>, E>, LaunchGateRejection> {
        let (key, permit, display, output, shared) = {
            let mut grants = self.lock();
            let owner = <[u8; 32]>::from(Sha256::digest(cert));
            let now = Instant::now();
            grants.prune_expired(now);
            let requested_key = id.map(|s| s.to_ascii_lowercase());
            let permitted = requested_key
                .as_deref()
                .and_then(|k| grants.permits.get(k))
                .is_some_and(|p| p.expires > now && p.owner == owner);
            let prepared = requested_key
                .as_deref()
                .and_then(|k| grants.displays.get(k))
                .is_some_and(|l| l.owner == owner && l.ready && l.expires > now);
            if !permitted || !prepared {
                let rejection = match (permitted, prepared) {
                    (false, true) => LaunchGateRejection::MissingPermit,
                    (true, false) => LaunchGateRejection::DisplayNotPrepared,
                    _ => LaunchGateRejection::MissingPermitAndDisplay,
                };
                let permit_address = requested_key
                    .as_deref()
                    .and_then(|k| grants.permits.get(k))
                    .map(|p| p.address);
                let display_mode = requested_key
                    .as_deref()
                    .and_then(|k| grants.displays.get(k))
                    .map(|l| l.mode.as_str());
                eprintln!(
                    "Host launch gate rejected (403, {}): permitted={permitted}, prepared={prepared}, request_id={id:?}, address={address:?}, permit_address={permit_address:?}, mode={mode:?}, display_mode={display_mode:?}",
                    rejection.code()
                );
                return Err(rejection);
            }
            let key = requested_key.unwrap();
            let Some(permit) = grants.permits.remove(&key) else {
                return Err(LaunchGateRejection::MissingPermit);
            };
            if permit.address != address {
                eprintln!(
                    "Host launch gate accepted cross-address request: request_id={id:?}, permit_address={:?}, launch_address={address:?}",
                    permit.address
                );
            }
            let Some(display) = grants.displays.remove(&key) else {
                grants.permits.insert(key, permit);
                return Err(LaunchGateRejection::DisplayNotPrepared);
            };
            let output = display.output.clone();
            let shared = display.shared;
            (key, permit, display, output, shared)
        };
        let outcome = start(output, shared);
        if !matches!(outcome, Ok(Some(_))) {
            let mut grants = self.lock();
            grants.permits.entry(key.clone()).or_insert(permit);
            grants.displays.entry(key).or_insert(display);
        }
        Ok(outcome)
    }
}

fn change_owned_display(
    host: &Host, obj: &Value,
) -> Result<crate::owned_vdd_client::State> {
    use crate::owned_vdd_client::{Action, State};
    let values = obj.as_object().context("invalid virtual display request")?;
    let action = match obj["action"].as_str() {
        Some("status") if values.len() == 1 => Action::Status,
        Some("enable") if values.len() == 3 => Action::Enable,
        Some("disable") if values.len() == 1 => Action::Disable,
        _ => anyhow::bail!("invalid virtual display command"),
    };
    let Some(client) = host.owned_vdd.as_ref() else {
        if action == Action::Status { return Ok(State::Absent); }
        anyhow::bail!("owned virtual display supervisor is unavailable");
    };

    match action {
        Action::Status => client.request(action).map_err(Into::into),
        Action::Disable => {
            // A missing or already stopped device requires no privileged mutation.
            let state = client.request(Action::Status)?;
            if matches!(state, State::Absent | State::Disabled) {
                return Ok(state);
            }
            ensure!(crate::display::safe_owned_monitor_detach()?,
                "restore the physical display topology before stopping the owned virtual display");
            client.request(action).map_err(Into::into)
        }
        Action::Enable => {
            let id = obj["requestId"].as_str().context("missing display request ID")?;
            ensure!(id.len() == 36 && uuid::Uuid::parse_str(id).is_ok(), "invalid display request ID");
            let owner = digest(obj["owner"].as_str().context("missing owner")?)?;
            let gate = host.gate.as_ref().context("device access is unavailable")?;
            let key = id.to_ascii_lowercase();
            let grants = gate.lock();
            if grants.displays.get(&key).is_some_and(|lease|
                lease.owner == owner && lease.expires > Instant::now()) {
                ensure!(!host.sessions.display_busy(&owner), "another stream owns the desktop");
                return client.request(action).map_err(Into::into);
            }
            drop(grants);
            host.sessions.with_live_capture(id, &owner, |_| client.request(action).map_err(Into::into))
        }
    }
}


fn digest(s: &str) -> Result<[u8; 32]> {
    let trimmed = s.trim();
    let stripped = trimmed
        .strip_prefix("sha256:")
        .or_else(|| trimmed.strip_prefix("SHA256:"))
        .unwrap_or(trimmed);
    let mut result = [0; 32];
    if stripped.contains(':') {
        let compact: String = stripped.chars().filter(|&c| c != ':').collect();
        hex::decode_to_slice(&compact, &mut result)
            .with_context(|| format!("invalid owner/fingerprint hex digest (len={})", compact.len()))?;
    } else {
        hex::decode_to_slice(stripped, &mut result)
            .with_context(|| format!("invalid owner/fingerprint hex digest (len={})", stripped.len()))?;
    }
    Ok(result)
}
fn prelogin_token_authenticated(header: &str) -> bool {
    if std::env::var_os("PIULINK_PROFILE_LOCALAPPDATA").is_none() {
        return false;
    }
    let Ok(expected) = std::env::var("PIULINK_PRELOGIN_ADMIN_TOKEN") else {
        return false;
    };
    if expected.len() < 32 {
        return false;
    }
    let Some(token) = header.strip_prefix("Basic ") else {
        return false;
    };
    let Ok(raw) = Base64::decode_vec(token) else {
        return false;
    };
    let raw = Zeroizing::new(raw);
    let Some((user, pass)) = std::str::from_utf8(&raw)
        .ok()
        .and_then(|s| s.split_once(':'))
    else {
        return false;
    };
    user == "piulink-prelogin"
        && bool::from(subtle::ConstantTimeEq::ct_eq(
            pass.as_bytes(),
            expected.as_bytes(),
        ))
}

fn authenticated(header: &str, state: &Value) -> bool {
    let Some(token) = header.strip_prefix("Basic ") else {
        return false;
    };
    let Ok(raw) = Base64::decode_vec(token) else {
        return false;
    };
    let raw = Zeroizing::new(raw);
    let Some((user, pass)) = std::str::from_utf8(&raw)
        .ok()
        .and_then(|s| s.split_once(':'))
    else {
        return false;
    };
    admin_password::matches(state, user, pass)
}

const LIMIT: usize = 12288;
fn line<R: BufRead>(input: &mut R, left: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    input.take(left as u64).read_until(b'\n', &mut bytes)?;
    ensure!(bytes.ends_with(b"\r\n"), "incomplete HTTP line");
    Ok(bytes)
}
fn read_body<R: BufRead>(
    input: &mut R,
    length: Option<&str>,
    encoding: Option<&str>,
) -> Result<Zeroizing<Vec<u8>>> {
    let mut body = Zeroizing::new(Vec::with_capacity(LIMIT));
    transfer_body(input, length, encoding, LIMIT, &mut *body)?;
    Ok(body)
}

fn read_body_limited<R: BufRead>(
    input: &mut R,
    length: Option<&str>,
    encoding: Option<&str>,
    limit: usize,
) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    transfer_body(input, length, encoding, limit, &mut body)?;
    Ok(body)
}

fn transfer_body<R: BufRead>(
    input: &mut R,
    length: Option<&str>,
    encoding: Option<&str>,
    limit: usize,
    destination: &mut impl Write,
) -> Result<()> {
    if let Some(length) = length {
        ensure!(encoding.is_none(), "conflicting framing");
        let n = length.parse::<usize>()?;
        ensure!(n <= limit, "oversized request");
        ensure!(io::copy(&mut input.take(n as u64), destination)? == n as u64, "incomplete body");
        return Ok(());
    }
    ensure!(
        encoding.is_some_and(|v| v.eq_ignore_ascii_case("chunked")),
        "missing body length"
    );
    let mut written = 0;
    let mut remaining = limit * 2;
    loop {
        let header = line(input, remaining.min(96))?;
        remaining -= header.len();
        let n = usize::from_str_radix(std::str::from_utf8(&header[..header.len() - 2])?, 16)?;
        ensure!(n <= limit - written, "oversized request");
        if n == 0 {
            ensure!(line(input, 2)? == b"\r\n", "unexpected trailers");
            return Ok(());
        }
        ensure!(io::copy(&mut input.take(n as u64), destination)? == n as u64, "incomplete chunk");
        written += n;
        ensure!(line(input, 2)? == b"\r\n", "invalid chunk");
    }
}

fn change_clients(host: &Host, change: paired_clients::Change<'_>) -> Result<Value> {
    let gate = host.gate.as_ref().context("device access is unavailable")?;
    // Serialize revocation with launch's owner check and session registration.
    let mut grants = gate.lock();
    let clear = matches!(change, paired_clients::Change::Clear);
    let result = host.identity.change_clients(change)?;
    if clear || !result.revoked.is_empty() {
        let digests: Vec<[u8; 32]> = result.revoked.iter()
            .map(|cert| Sha256::digest(cert.as_ref()).into())
            .collect();
        let revoked = |owner: &[u8; 32]| clear || digests.contains(owner);
        grants.permits.retain(|_, p| !revoked(&p.owner));
        grants.displays.retain(|_, lease| !revoked(&lease.owner));
        host.sessions.stop_clients(|owner| clear || result.revoked.iter().any(|cert| cert.as_ref() == owner));
    }
    Ok(json!({"status":result.found}))
}

enum Body {
    Json { value: Value, deny_frames: bool },
    Png(Arc<[u8]>),
    Text(String),
}

struct Response(u16, Body);

pub enum CredentialMode {
    Standalone,
    PreloginOnly,
    Managed { vault: WindowsVault, installed: bool },
}

impl CredentialMode {
    fn vault(&self) -> Option<&WindowsVault> {
        match self {
            Self::Standalone | Self::PreloginOnly => None,
            Self::Managed { vault, .. } => Some(vault),
        }
    }
}

impl From<(u16, Value)> for Response {
    fn from((status, body): (u16, Value)) -> Self {
        Self(status, Body::Json { value: body, deny_frames: false })
    }
}

fn prelogin_mutation_allowed(method: Option<&str>, path: Option<&str>) -> bool {
    method == Some("POST")
        && matches!(
            path,
            Some("/api/piulink/device-access" | "/api/piulink/prepared")
        )
}

fn handle<R: BufRead>(
    host: &Host,
    tokens: &csrf::Tokens,
    r: &mut R,
    restart: &mut bool,
    credentials: &CredentialMode,
) -> Result<Response> {
    let mut data = Zeroizing::new(Vec::new());
    loop {
        let next = line(r, 16384 - data.len())?;
        data.extend_from_slice(&next);
        if next == b"\r\n" {
            break;
        }
    }
    let mut headers = [httparse::EMPTY_HEADER; 40];
    let mut req = httparse::Request::new(&mut headers);
    ensure!(req.parse(&data)?.is_complete(), "incomplete headers");
    let raw_target = req.path.unwrap_or_default();
    let (route_path, query) = raw_target.split_once('?').unwrap_or((raw_target, ""));
    let req_path = (!route_path.is_empty()).then_some(route_path);
    let field = |name: &str| -> Result<Option<&str>> {
        let mut matches = req
            .headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case(name));
        let first = matches.next();
        ensure!(matches.next().is_none(), "duplicate header");
        Ok(first
            .map(|h| std::str::from_utf8(h.value))
            .transpose()?
            .map(str::trim))
    };
    let upload_cover = req.method == Some("POST") && req_path == Some("/api/covers/upload");
    let cover_limit = crate::app_catalog::cover_upload::MAX_REQUEST;
    let discard_cover_body = |input: &mut R| -> Result<()> {
        // Drain valid framing before closing a rejected Windows TLS connection.
        // The bounded discard does not retain unauthorized payloads in memory.
        transfer_body(input, field("Content-Length")?, field("Transfer-Encoding")?, cover_limit, &mut io::sink())
    };
    let change_password = req.method == Some("POST") && req_path == Some("/api/password");
    let csrf_token = req.method == Some("GET") && req_path == Some("/api/csrf-token");
    if host.gate.is_none() && !csrf_token {
        return Ok((404, json!({"status":false})).into());
    }
    let password_body = change_password
        .then(|| read_body(r, field("Content-Length")?, field("Transfer-Encoding")?));
    let save_app = req.method == Some("POST") && req_path == Some("/api/apps");
    let save_config = req.method == Some("POST") && req_path == Some("/api/config");
    let restart_route = req.method == Some("POST") && req_path == Some("/api/restart");
    let client_change = req_path.filter(|path| req.method == Some("POST") &&
        matches!(*path, "/api/clients/update" | "/api/clients/unpair" | "/api/clients/unpair-all"));
    let clear_clients = client_change == Some("/api/clients/unpair-all");
    let reset_display = req.method == Some("POST") && req_path == Some("/api/reset-display-device-persistence");
    let install_gamepad_driver = req.method == Some("POST") && req_path == Some("/api/vigembus/install");
    // Consume known, bounded management bodies before closing rejected connections.
    let body = (save_app || save_config || restart_route || client_change.is_some()).then(|| {
        let length = field("Content-Length")?;
        let encoding = field("Transfer-Encoding")?;
        if (clear_clients || restart_route) && length.is_none() && encoding.is_none() {
            Ok(Zeroizing::new(Vec::new()))
        } else {
            read_body(r, length, encoding)
        }
    });
    if install_gamepad_driver {
        let length = field("Content-Length")?;
        let encoding = field("Transfer-Encoding")?;
        if length.is_some() || encoding.is_some() {
            transfer_body(r, length, encoding, 4096, &mut io::sink())?;
        }
    }
    let mut state = host.identity.admin_state(credentials.vault())?;
    let auth_header = field("Authorization")?.unwrap_or("");
    let mut auth_ok = match credentials {
        // In pre-login SYSTEM mode, never trust Basic Auth credentials from user-writable state.json.
        CredentialMode::PreloginOnly => prelogin_token_authenticated(auth_header),
        _ => prelogin_token_authenticated(auth_header) || authenticated(auth_header, &state),
    };
    if !auth_ok && !matches!(credentials, CredentialMode::PreloginOnly) {
        if let Ok(fresh_state) = host.identity.admin_state_fresh(credentials.vault()) {
            if authenticated(auth_header, &fresh_state) {
                state = fresh_state;
                auth_ok = true;
            }
        }
    }
    if !auth_ok {
        if upload_cover {
            let _ = discard_cover_body(r);
        }
        return Ok((401, json!({"status":false})).into());
    }
    if matches!(credentials, CredentialMode::PreloginOnly)
        && req.method != Some("GET")
        && !prelogin_mutation_allowed(req.method, req_path)
    {
        if upload_cover {
            let _ = discard_cover_body(r);
        }
        return Ok((
            403,
            json!({"status":false,"error":"admin_mutation_disabled_in_prelogin_mode"}),
        )
            .into());
    }
    let origins_allowed = || -> Result<bool> {
        Ok(csrf::allowed_origins(host.port + 1, field("Origin")?, field("Referer")?))
    };
    let mutation_rejection = || -> Result<Option<Response>> {
        if matches!(credentials, CredentialMode::PreloginOnly)
            && !prelogin_mutation_allowed(req.method, req_path)
        {
            return Ok(Some(
                (
                    403,
                    json!({"status":false,"error":"admin_mutation_disabled_in_prelogin_mode"}),
                )
                    .into(),
            ));
        }
        if !origins_allowed()? {
            eprintln!("Host admin mutation rejected with 403: disallowed Origin/Referer on {req_path:?}");
            return Ok(Some((403, json!({"status":false})).into()));
        }
        let Some(token) = field("X-CSRF-Token")? else {
            let value = json!({"status":false,"status_code":403,"error":"Missing CSRF token"});
            return Ok(Some(Response(403, Body::Json { value, deny_frames: true })));
        };
        if let Err(error) = tokens.verify(csrf::scope(&state), token) {
            let value = json!({"status":false,"status_code":400,"error":error.message()});
            return Ok(Some(Response(400, Body::Json { value, deny_frames: true })));
        }
        Ok(None)
    };
    if req.method == Some("POST") && req_path == Some("/api/piulink/virtual-display") {
        if let Some(rejection) = mutation_rejection()? { return Ok(rejection); }
        admin_password::require_json(field("Content-Type")?)?;
        let body = read_body_limited(r, field("Content-Length")?, field("Transfer-Encoding")?, 512)?;
        let request = serde_json::from_slice(&body)?;
        let result = change_owned_display(host, &request);
        let (status, value) = match result {
            Ok(state) => (200, json!({"status":true,"available":state.available(),"enabled":state.enabled()})),
            Err(error) => {
                eprintln!("Owned virtual display: {error:#}");
                (409, json!({"status":false,"error":"managed_virtual_display_unavailable"}))
            }
        };
        return Ok(Response(status, Body::Json { value, deny_frames: true }));
    }
    if install_gamepad_driver {
        if let Some(rejection) = mutation_rejection()? {
            return Ok(rejection);
        }
        if field("X-CSRF-Token")?.is_none() {
            let value = json!({"status":false,"status_code":400,"error":"Missing CSRF token"});
            return Ok(Response(400, Body::Json { value, deny_frames: true }));
        }
        let value = crate::vigembus_install::install();
        return Ok(Response(200, Body::Json { value, deny_frames: true }));
    }
    if let Some(body) = password_body {
        if let Some(rejection) = mutation_rejection()? {
            return Ok(rejection);
        }
        if matches!(credentials, CredentialMode::Managed { installed: false, .. }) {
            let value = json!({"status":false,"status_code":409,"error":"Managed credentials require the installed Host"});
            return Ok(Response(409, Body::Json { value, deny_frames: true }));
        }
        let result = (|| -> Result<()> {
            admin_password::require_json(field("Content-Type")?)?;
            let change = admin_password::Change::parse(&body?)?;
            let salt = csrf::random_alphabet::<16>()?;
            host.identity.change_password(&state, &change, std::str::from_utf8(&*salt)?, credentials.vault())
        })();
        let (status, value) = match result {
            Ok(()) => (200, json!({"status":true})),
            Err(error) => (400, json!({"status":false,"status_code":400,"error":error.to_string()})),
        };
        return Ok(Response(status, Body::Json { value, deny_frames: true }));
    }
    if req.method == Some("GET") {
        if route_path == "/api/logs" {
            return Ok(Response(200, Body::Text(host.sessions.diagnostics().snapshot())));
        }
        if route_path == "/api/browse" {
            let (status, value) = crate::admin_browse::response(query);
            return Ok(Response(status, Body::Json { value, deny_frames: true }));
        }
        if let Some(index) = req_path.and_then(|path| path.strip_prefix("/api/covers/"))
            .filter(|index| !index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit()))
        {
            return Ok(match host.catalog.cover(index) {
                Ok(Some(bytes)) => Response(200, Body::Png(bytes)),
                Ok(None) => (404, json!({"status":false,"status_code":404,"error":"Cover image not found"})).into(),
                Err(error) => (400, json!({"status":false,"status_code":400,"error":error.to_string()})).into(),
            });
        }
        return Ok(match req_path {
            Some("/api/csrf-token") => {
                if !origins_allowed()? {
                    eprintln!("Host admin /api/csrf-token rejected with 403: disallowed Origin/Referer");
                    return Ok((403, json!({"status":false})).into());
                }
                let token = tokens.issue(csrf::scope(&state))?;
                let value = json!({"csrf_token":token});
                return Ok(Response(200, Body::Json { value, deny_frames: true }));
            }
            Some("/api/piulink/state") => {
                let (current_app, playing, fingerprints) = host.sessions.status_snapshot(true);
                let (launch_pending, display_prepared) = host
                    .gate
                    .as_ref()
                    .map(|g| g.pending_state())
                    .unwrap_or((false, false));
                let busy = playing > 0 || launch_pending || display_prepared;
                (
                    200,
                    json!({
                        "activeStreams": playing,
                        "activeStreamFingerprints": fingerprints,
                        "currentApplicationId": current_app.unwrap_or(0),
                        "launchPending": launch_pending,
                        "displayPrepared": display_prepared,
                        "busy": busy,
                        "liveVideoResize": true,
                        "liveVideoFrameRate": true,
                        "perSessionCaptureOutput": true,
                        "liveDisplayInventory": true,
                        "displays": crate::display::management_displays()
                    }),
                )
            }
            Some("/api/config") if host.sessions.is_stopping() => {
                eprintln!("Host admin /api/config returned 503: sessions stopping/restarting");
                (503, json!({"status":false,"error":"restarting"}))
            }
            Some("/api/config") => (200, host.catalog.configuration()?),
            Some("/api/configLocale") => (200, json!({"status":true,"locale":host.catalog.locale})),
            Some("/api/vigembus/status") => (200, crate::vigembus_status::status()),
            Some("/api/apps") => match host.catalog.management() {
                Ok(value) => (200, value),
                Err(error) => (400, json!({"status":false,"status_code":400,"error":error.to_string()})),
            },
            Some("/api/clients/list") => (200, crate::paired_clients::list(&state)?),
            _ => (404, json!({"status":false})),
        }.into());
    }
    if upload_cover {
        if let Some(rejection) = mutation_rejection()? {
            let _ = discard_cover_body(r);
            return Ok(rejection);
        }
        let result = (|| -> Result<Value> {
            let body = read_body_limited(
                r,
                field("Content-Length")?,
                field("Transfer-Encoding")?,
                cover_limit,
            )?;
            ensure!(
                field("Content-Type")?
                    .and_then(|value| value.split(';').next())
                    .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json")),
                "expected application/json"
            );
            let data = serde_json::from_slice(&body).context("Invalid cover request")?;
            let path = host.catalog.upload_cover(&data)?;
            Ok(json!({"status":true,"path":path}))
        })();
        let (status, value) = match result {
            Ok(value) => (200, value),
            Err(error) => (400, json!({"status":false,"status_code":400,"error":error.to_string()})),
        };
        return Ok(Response(status, Body::Json { value, deny_frames: true }));
    }
    if reset_display {
        let length = field("Content-Length")?;
        let encoding = field("Transfer-Encoding")?;
        if length.is_some() || encoding.is_some() {
            transfer_body(r, length, encoding, 4096, &mut io::sink())?;
        }
        if let Some(rejection) = mutation_rejection()? {
            return Ok(rejection);
        }
        let gate = host.gate.as_ref().context("device access is unavailable")?;
        // Serialize with launch and restart. A reservation or prepared display
        // may belong to the caller and is left intact.
        let _grants = gate.lock();
        let status = host.sessions.can_save_configuration()
            && crate::display_persistence::reset(host.identity.profile()).is_ok();
        return Ok((200, json!({"status":status})).into());
    }
    let close_app = req.method == Some("POST") && req_path == Some("/api/apps/close");
    let delete_app = req_path
        .filter(|_| req.method == Some("DELETE"))
        .and_then(|path| path.strip_prefix("/api/apps/"))
        .filter(|index| !index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit()));
    if close_app || save_app || save_config || restart_route || delete_app.is_some() || client_change.is_some() {
        if close_app {
            let length = field("Content-Length")?;
            let encoding = field("Transfer-Encoding")?;
            if length.is_some() || encoding.is_some() {
                read_body(r, length, encoding)?;
            }
        }
        if let Some(rejection) = mutation_rejection()? {
            return Ok(rejection);
        }
        if restart_route {
            body.context("missing restart request")??;
            let gate = host.gate.as_ref().context("device access is unavailable")?;
            let _grants = gate.lock();
            *restart = host.sessions.begin_restart();
            return Ok(if *restart {
                (200, json!({"status":true}))
            } else {
                (409, json!({"status":false}))
            }.into());
        }
        if close_app {
            return Ok(if host.sessions.close_retained() {
                (200, json!({"status":true}))
            } else { (409, json!({"status":false})) }.into());
        }
        let result = (|| -> Result<Value> {
            if clear_clients {
                body.context("missing pairing request")??;
                return change_clients(host, paired_clients::Change::Clear);
            }
            if let Some(index) = delete_app {
                let index = index.parse::<i32>().context("invalid application index")? as usize;
                host.catalog.change(Change::Delete(index))?;
                Ok(json!({"status":true,"result":format!("application {index} deleted")}))
            } else {
                ensure!(
                    field("Content-Type")?
                        .and_then(|value| value.split(';').next())
                        .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json")),
                    "expected application/json"
                );
                let data: Value = serde_json::from_slice(&body.context("missing JSON request")??)?;
                if let Some(path) = client_change {
                    ensure!(data.is_object(), "expected a pairing request");
                    let uuid = match data.get("uuid") {
                        Some(value) => value.as_str().context("invalid pairing UUID")?,
                        None => "",
                    };
                    let change = if path == "/api/clients/update" {
                        let enable = match data.get("enabled") {
                            Some(value) => value.as_bool().context("invalid enabled setting")?,
                            None => true,
                        };
                        paired_clients::Change::Enable(uuid, enable)
                    } else {
                        paired_clients::Change::Remove(uuid)
                    };
                    change_clients(host, change)
                } else if save_config {
                    let gate = host.gate.as_ref().context("device access is unavailable")?;
                    let _grants = gate.lock();
                    if !host.sessions.can_save_configuration() {
                        return Ok(json!({"status":false}));
                    }
                    host.catalog.save_configuration(&data)?;
                    Ok(json!({"status":true}))
                } else {
                    host.catalog.change(Change::Save(data))?;
                    Ok(json!({"status":true}))
                }
            }
        })();
        return Ok(match result {
            Ok(response) if save_config && response["status"] == false => (409, response),
            Ok(response) => (200, response),
            Err(error) => (400, json!({"status":false,"status_code":400,"error":error.to_string()})),
        }.into());
    }
    if req.method != Some("POST")
        || !matches!(
            req_path,
            Some("/api/piulink/device-access" | "/api/piulink/prepared")
        )
    {
        return Ok((404, json!({"status":false})).into());
    }
    let data = read_body(
        r,
        field("Content-Length")?,
        field("Transfer-Encoding")?,
    )?;
    if let Some(rejection) = mutation_rejection()? {
        return Ok(rejection);
    }
    let obj: Value = serde_json::from_slice(&data)?;
    let get = |k: &str| obj[k].as_str().context("missing device-access field");
    let gate = host.gate.as_ref().context("device access is unavailable")?;
    if req_path == Some("/api/piulink/prepared") {
        let owner = digest(obj["owner"].as_str().context("missing owner")?)?;
        if obj["action"] == "check-live-session" {
            let id = get("requestId")?;
            let active = host.sessions.with_live_capture(id, &owner, |_| Ok(())).is_ok();
            return Ok((if active { 200 } else { 409 }, json!({"status":active})).into());
        }
        if matches!(obj["action"].as_str(), Some("video-size" | "resize-video")) {
            let id = get("requestId")?;
            let number = |key: &str| -> Result<u32> {
                Ok(match obj.get(key) {
                    None => 0,
                    Some(value) => value.as_u64().context("invalid video mode field")?.try_into()?,
                })
            };
            let (width, height, fps) = host.sessions.with_live_capture(id, &owner, |live| {
                if obj["action"] == "resize-video" {
                    live.resize(number("width")?, number("height")?, number("fps")?)
                } else {
                    live.video_size()
                }
            })?;
            return Ok((200, json!({"status":true,"width":width,"height":height,"fps":fps})).into());
        }
        if obj["action"] == "topology-hold" {
            let id = get("requestId")?;
            let hold_ms = obj
                .get("holdMs")
                .and_then(|v| v.as_u64())
                .unwrap_or(6000)
                .min(8000);
            host.sessions.with_live_capture(id, &owner, |live| {
                live.set_topology_hold((hold_ms > 0).then(|| std::time::Duration::from_millis(hold_ms)));
                Ok(())
            })?;
            return Ok((200, json!({"status": true})).into());
        }
        if obj["action"] == "capture" {
            let id = get("requestId")?;
            let output = get("output")?;
            let number = |key: &str| -> Result<u32> {
                Ok(match obj.get(key) {
                    None => 0,
                    Some(value) => value.as_u64().context("invalid video mode field")?.try_into()?,
                })
            };
            let width = number("width")?;
            let height = number("height")?;
            let fps = number("fps")?;
            ensure!(
                obj["ready"] == true && id.len() == 36 && !output.is_empty() && output.len() <= 64,
                "invalid capture request"
            );
            if let Err(err) = resolve_output_index_with_retry(output) {
                let detail = sanitize_admin_error_detail(&err);
                eprintln!(
                    "Host admin /api/piulink/prepared capture returned 503 (display_not_ready): {detail}"
                );
                return Ok((
                    503,
                    json!({
                        "status": false,
                        "error": "display_not_ready",
                        "detail": detail,
                    }),
                )
                    .into());
            }
            let (enc_width, enc_height, enc_fps) = host.sessions.with_live_capture(id, &owner, |live| {
                live.select_with_mode(output, width, height, fps)
            })?;
            host.sessions.update_active_output(id, output);
            return Ok((
                200,
                json!({
                    "status": true,
                    "output": output,
                    "width": enc_width,
                    "height": enc_height,
                    "fps": enc_fps
                }),
            )
                .into());
        } else {
            let share_block_reason = if obj["shared"] != true {
                Some("shared_not_requested")
            } else if obj["output"].as_str().filter(|s| !s.is_empty()).is_some() {
                Some("output_specified")
            } else {
                host.sessions.share_desktop_block_reason()
            };
            let joined_shared = share_block_reason.is_none();
            match gate.prepare(&obj, || {
                if joined_shared {
                    false
                } else {
                    host.sessions.display_busy(&owner)
                }
            })? {
                PrepareOutcome::Ready => {}
                PrepareOutcome::DisplayNotReady(detail) => {
                    eprintln!(
                        "Host admin /api/piulink/prepared returned 503 (display_not_ready): {detail}"
                    );
                    return Ok((
                        503,
                        json!({
                            "status": false,
                            "error": "display_not_ready",
                            "detail": detail,
                        }),
                    )
                        .into());
                }
                PrepareOutcome::Conflict(reason) => {
                    let conflict_kind = if reason == "another display session owns the desktop" {
                        "display_lease_busy"
                    } else {
                        "stream_active"
                    };
                    eprintln!(
                        "Host admin /api/piulink/prepared returned 409 ({conflict_kind}, share_block={}): {reason}",
                        share_block_reason.unwrap_or("none")
                    );
                    return Ok((
                        409,
                        json!({
                            "status": false,
                            "error": "stream_active",
                            "conflictKind": conflict_kind,
                            "shareBlockReason": share_block_reason,
                            "detail": reason,
                        }),
                    )
                        .into());
                }
            }
            let response_output = if joined_shared {
                host.sessions.active_output().unwrap_or_default()
            } else {
                obj["output"].as_str().unwrap_or("").to_owned()
            };
            return Ok((
                200,
                json!({
                    "status": true,
                    "output": response_output,
                    "joinedShared": joined_shared,
                }),
            )
                .into());
        }
    }
    match get("action")? {
        "arm" => gate.arm(
            get("requestId")?,
            digest(get("owner")?)?,
            get("address")?.parse()?,
        )?,
        "revoke" => gate.revoke(
            obj["owner"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(digest)
                .transpose()?,
        ),
        "enroll" => {
            let name = get("name")?;
            let pem = get("certificate")?;
            ensure!(
                !name.is_empty() && name.len() <= 320 && pem.len() <= 8192,
                "invalid device"
            );
            ensure!(
                <[u8; 32]>::from(Sha256::digest(certificate(pem.as_bytes())?))
                    == digest(get("owner")?)?,
                "certificate mismatch"
            );
            host.identity.authorize_named(pem, name)?;
        }
        _ => return Ok((400, json!({"status":false})).into()),
    }
    Ok((200, json!({"status":true})).into())
}

fn resolve_output_index_with_retry(id: &str) -> Result<u32> {
    let mut last_err = None;
    for attempt in 0..6 {
        match crate::display::output_index(id) {
            Ok(idx) => return Ok(idx),
            Err(err) => {
                last_err = Some(err);
                if attempt < 5 {
                    thread::sleep(Duration::from_millis(200));
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("selected display is not available for capture")))
}

fn sanitize_admin_error_detail(err: &anyhow::Error) -> String {
    let raw = format!("{err:#}");
    let single_line: String = raw
        .chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect();
    single_line.trim().chars().take(512).collect()
}

fn serve_connection(
    host: &Host,
    socket: std::net::TcpStream,
    tls: Arc<rustls::ServerConfig>,
    tokens: &csrf::Tokens,
    credentials: &CredentialMode,
    restart: &mut bool,
) -> Result<()> {
    socket.set_write_timeout(Some(Duration::from_secs(4)))?;
    let deadline_sock = crate::DeadlineStream::new(
        socket,
        Instant::now() + Duration::from_secs(30),
        Some(Duration::from_secs(4)),
    );
    let connection = ServerConnection::new(tls)?;
    let mut stream = StreamOwned::new(connection, deadline_sock);
    let Response(code, response) = if host.sessions.is_stopping() {
        eprintln!("Host admin connection returned 503: sessions stopping/restarting");
        (503, json!({"status": false, "error": "restarting"})).into()
    } else {
        match handle(host, tokens, &mut BufReader::new(&mut stream), restart, credentials) {
            Ok(resp) => resp,
            Err(err) => {
                let detail = sanitize_admin_error_detail(&err);
                eprintln!("Host admin request rejected (400): {detail}");
                (400, json!({"status": false, "error": detail, "detail": detail})).into()
            }
        }
    };
    let reason = match code {
        200 => "OK",
        401 => "Unauthorized",
        403 => "Forbidden",
        409 => "Conflict",
        404 => "Not Found",
        503 => "Service Unavailable",
        _ => "Bad Request",
    };
    let json;
    let no_frames = "X-Frame-Options: DENY\r\nContent-Security-Policy: frame-ancestors 'none';\r\n";
    let (content_type, framing, body): (&str, &str, &[u8]) = match &response {
        Body::Json { value, deny_frames } => {
            json = value.to_string();
            ("application/json", if *deny_frames { no_frames } else { "" }, json.as_bytes())
        }
        Body::Png(bytes) => ("image/png", no_frames, bytes),
        Body::Text(text) => ("text/plain", no_frames, text.as_bytes()),
    };
    write!(stream, "HTTP/1.1 {code} {reason}\r\nContent-Length: {}\r\nContent-Type: {content_type}\r\n{framing}Cache-Control: no-store\r\nConnection: close\r\n\r\n", body.len())?;
    stream.write_all(body)?;
    stream.conn.send_close_notify();
    stream.flush()?;
    Ok(())
}

pub fn start(host: Arc<Host>, listener: TcpListener, credentials: CredentialMode) -> Result<()> {
    ensure!(
        listener.local_addr()?.ip() == std::net::Ipv4Addr::LOCALHOST,
        "management requires IPv4 loopback"
    );
    let tls = host.identity.admin_tls()?;
    thread::Builder::new().name("piulink-local-admin".into()).spawn(move || {
        let workers = Arc::new(AtomicUsize::new(0));
        let tokens = Arc::new(csrf::Tokens::default());
        let credentials = Arc::new(credentials);
        for socket in listener.incoming().flatten() {
            if host.sessions.is_stopping() {
                break;
            }
            let Some(worker_guard) = crate::ConnectionGuard::try_acquire(&workers, 16) else {
                continue;
            };
            let host = host.clone();
            let tls = tls.clone();
            let tokens = tokens.clone();
            let credentials = credentials.clone();
            thread::spawn(move || {
                let _worker_guard = worker_guard;
                let mut restart = false;
                let result = serve_connection(&host, socket, tls, &tokens, &credentials, &mut restart);
                if result.is_err() {
                    eprintln!("Local management connection closed");
                }
                if restart {
                    host.shutdown(0);
                }
            });
        }
    })?;
    Ok(())
}
#[cfg(test)]
#[path = "tests/admin_managed_wire.rs"]
mod managed_wire;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prepare_returns_display_not_ready_when_dxgi_output_lookup_fails() {
        let gate = Gate::default();
        let id = uuid::Uuid::new_v4().to_string();
        let owner = hex::encode(Sha256::digest(b"client"));
        let output = uuid::Uuid::new_v4().to_string();
        let payload = json!({
            "requestId": id,
            "owner": owner,
            "output": output,
            "mode": "1920x1080x60",
            "ready": true
        });
        let outcome = gate
            .prepare_with_output_resolver(
                &payload,
                || false,
                |_| Err(anyhow::anyhow!("DXGI output not enumerated yet")),
            )
            .expect("transient DXGI miss must not become 400 Err");
        assert_eq!(
            outcome,
            PrepareOutcome::DisplayNotReady("DXGI output not enumerated yet".to_string())
        );

        let ready = gate
            .prepare_with_output_resolver(&payload, || false, |_| Ok(1))
            .expect("resolved DXGI output should succeed");
        assert_eq!(ready, PrepareOutcome::Ready);
    }

    #[test]
    fn launch_requires_exact_certificate_ready_display_and_single_use_id() {
        let gate = Gate::default();
        let id = uuid::Uuid::new_v4().to_string();
        let peer = "192.0.2.3".parse().unwrap();
        gate.arm(&id, Sha256::digest(b"paired").into(), peer)
            .unwrap();
        let mode = String::from("1280x720x30");
        let attempt = |cert: &[u8], source, requested: Option<&String>| {
            gate.launch(Some(&id), cert, source, requested, |_| ())
                .is_some()
        };
        assert!(!attempt(b"paired", peer, Some(&mode)));
        let mut display = json!({"requestId":id,"owner":hex::encode(Sha256::digest(b"paired")),"mode":mode,"ready":false});
        gate.prepare(&display, || false).unwrap();
        assert!(!attempt(b"paired", peer, Some(&mode)));
        display["ready"] = json!(true);
        gate.prepare(&display, || false).unwrap();
        assert!(!attempt(b"other", peer, Some(&mode)));
        assert!(attempt(b"paired", peer, Some(&mode)));
        assert!(!attempt(b"paired", peer, Some(&mode)));
    }
    #[test]
    fn launch_allows_multi_ip_same_owner() {
        let gate = Gate::default();
        let id = uuid::Uuid::new_v4().to_string();
        let owner = Sha256::digest(b"paired").into();
        let mode = String::from("1920x1080x60");
        let display = json!({"requestId": id, "owner": hex::encode(owner), "mode": mode, "ready": true});

        // Different IPv4 source addresses (e.g. LAN vs VPN/Tailscale)
        gate.arm(&id, owner, "192.168.1.50".parse().unwrap()).unwrap();
        gate.prepare(&display, || false).unwrap();
        assert!(gate
            .launch(Some(&id), b"other", "100.64.0.2".parse().unwrap(), Some(&mode), |_| ())
            .is_none());
        assert!(gate
            .launch(Some(&id), b"paired", "100.64.0.2".parse().unwrap(), Some(&mode), |_| ())
            .is_some());
        assert!(gate
            .launch(Some(&id), b"paired", "100.64.0.2".parse().unwrap(), Some(&mode), |_| ())
            .is_none());

        // Different IPv6 scope IDs
        gate.arm(&id, owner, "fe80::4%11".parse().unwrap()).unwrap();
        gate.prepare(&display, || false).unwrap();
        assert!(gate
            .launch(Some(&id), b"paired", "fe80::4%12".parse().unwrap(), Some(&mode), |_| ())
            .is_some());
    }
    #[test]
    fn launch_allows_mode_mismatch() {
        let gate = Gate::default();
        let id = uuid::Uuid::new_v4().to_string();
        let owner = Sha256::digest(b"android").into();
        let peer = "192.0.2.3".parse().unwrap();
        let display = json!({"requestId": id, "owner": hex::encode(owner), "mode": "1920x1080x60", "ready": true});

        // FPS negotiation mismatch (60 vs 120)
        gate.arm(&id, owner, peer).unwrap();
        gate.prepare(&display, || false).unwrap();
        assert!(gate
            .launch(Some(&id), b"android", peer, Some(&String::from("1920x1080x120")), |_| ())
            .is_some());

        // Resolution downgrade or omitted mode
        gate.arm(&id, owner, peer).unwrap();
        gate.prepare(&display, || false).unwrap();
        assert!(gate
            .launch(Some(&id), b"android", peer, None, |_| ())
            .is_some());
    }
    #[test]
    fn prepare_refreshes_ttl_when_ready_true_and_permit_ttl_is_60s() {
        let gate = Gate::default();
        let id = uuid::Uuid::new_v4().to_string();
        let owner = Sha256::digest(b"client").into();
        let peer = "192.0.2.3".parse().unwrap();
        gate.arm(&id, owner, peer).unwrap();
        let key = id.to_ascii_lowercase();
        {
            let grants = gate.0.lock().unwrap();
            let remaining = grants.permits.get(&key).unwrap().expires.saturating_duration_since(Instant::now());
            assert!(remaining > Duration::from_secs(50), "expected ~60s permit TTL, got {remaining:?}");
        }

        let mut display = json!({"requestId": id, "owner": hex::encode(owner), "mode": "1920x1080x60", "ready": false});
        gate.prepare(&display, || false).unwrap();
        // Simulate 40s spent preparing the virtual display so only 5s remain on the initial lease.
        {
            let mut grants = gate.0.lock().unwrap();
            grants.displays.get_mut(&key).unwrap().expires = Instant::now() + Duration::from_secs(5);
        }
        display["ready"] = json!(true);
        gate.prepare(&display, || false).unwrap();
        {
            let grants = gate.0.lock().unwrap();
            let lease = grants.displays.get(&key).unwrap();
            assert!(lease.ready);
            let remaining = lease.expires.saturating_duration_since(Instant::now());
            assert!(remaining > Duration::from_secs(15), "expected refreshed ~20s display TTL, got {remaining:?}");
        }
    }
    #[test]
    fn launch_matches_uppercase_uuid_from_ios_clients() {
        let gate = Gate::default();
        let lower = uuid::Uuid::new_v4().to_string();
        let upper = lower.to_ascii_uppercase();
        let peer = "192.0.2.3".parse().unwrap();
        let mode = String::from("1920x1080x60");
        gate.arm(&lower, Sha256::digest(b"ios").into(), peer)
            .unwrap();
        let display = json!({"requestId": lower, "owner": hex::encode(Sha256::digest(b"ios")), "mode": mode, "ready": true});
        gate.prepare(&display, || false).unwrap();
        assert!(gate
            .launch(Some(&upper), b"ios", peer, Some(&mode), |_| ())
            .is_some());
    }
    #[test]
    fn accepts_chunked_json_and_checks_body_limits() {
        assert_eq!(
            &*read_body(&mut &b"2\r\n{}\r\n0\r\n\r\n"[..], None, Some("chunked")).unwrap(),
            b"{}"
        );
        assert!(read_body(&mut &b""[..], Some("15000"), None).is_err());
        assert!(read_body(&mut &b""[..], Some("2"), Some("chunked")).is_err());
    }
    #[test]
    fn prelogin_admin_token_requires_profile_override_and_exact_secret() {
        let token = "a".repeat(64);
        let auth = format!(
            "Basic {}",
            Base64::encode_string(format!("piulink-prelogin:{token}").as_bytes())
        );
        std::env::set_var("PIULINK_PRELOGIN_ADMIN_TOKEN", &token);
        std::env::remove_var("PIULINK_PROFILE_LOCALAPPDATA");
        assert!(!prelogin_token_authenticated(&auth));
        std::env::set_var("PIULINK_PROFILE_LOCALAPPDATA", r"C:\Users\QA\AppData\Local");
        assert!(prelogin_token_authenticated(&auth));
        let wrong = format!(
            "Basic {}",
            Base64::encode_string(b"piulink-prelogin:wrong-secret-0000000000000000000000")
        );
        assert!(!prelogin_token_authenticated(&wrong));
        std::env::remove_var("PIULINK_PRELOGIN_ADMIN_TOKEN");
        std::env::remove_var("PIULINK_PROFILE_LOCALAPPDATA");
    }
    #[test]
    fn same_owner_prepare_supersedes_stale_lease_after_failed_launch() {
        let gate = Gate::default();
        let owner_a = hex::encode(Sha256::digest(b"device-a"));
        let owner_b = hex::encode(Sha256::digest(b"device-b"));
        let id1 = uuid::Uuid::new_v4().to_string();
        let id2 = uuid::Uuid::new_v4().to_string();
        let id3 = uuid::Uuid::new_v4().to_string();
        let peer = "192.0.2.3".parse().unwrap();
        let mode = String::from("1920x1080x60");
        gate.arm(&id1, Sha256::digest(b"device-a").into(), peer).unwrap();
        assert_eq!(
            gate.prepare(&json!({"requestId": id1, "owner": owner_a, "mode": mode, "ready": true}), || false).unwrap(),
            PrepareOutcome::Ready
        );
        // Simulate a failed /launch that restores the previous DisplayLease (0.2.297 launch_checked).
        let failed: Option<Result<Option<()>, &'static str>> =
            gate.launch_checked(Some(&id1), b"device-a", peer, Some(&mode), |_| Err("transient"));
        assert!(matches!(failed, Some(Err("transient"))));
        // Same owner retrying with a new requestId must supersede its own stale lease when idle.
        assert_eq!(
            gate.prepare(&json!({"requestId": id2, "owner": owner_a, "mode": mode, "ready": true}), || false).unwrap(),
            PrepareOutcome::Ready
        );
        // A different owner must receive Conflict (409) instead of generic 400.
        assert_eq!(
            gate.prepare(&json!({"requestId": id3, "owner": owner_b, "mode": mode, "ready": true}), || false).unwrap(),
            PrepareOutcome::Conflict("another display session owns the desktop")
        );
        // Busy engine must also return Conflict (409) instead of generic 400.
        assert_eq!(
            gate.prepare(&json!({"requestId": id2, "owner": owner_a, "mode": mode, "ready": true}), || true).unwrap(),
            PrepareOutcome::Conflict("stream active")
        );
    }

    #[test]
    fn launch_gate_rejection_distinguishes_missing_permit_and_unprepared_display_and_tracks_pending_state() {
        let gate = Gate::default();
        let id = uuid::Uuid::new_v4().to_string();
        let owner: [u8; 32] = Sha256::digest(b"diag-client").into();
        let peer = "192.0.2.9".parse().unwrap();
        let mode = String::from("1920x1080x60");

        assert_eq!(gate.pending_state(), (false, false));

        let both_missing: std::result::Result<std::result::Result<Option<()>, ()>, LaunchGateRejection> =
            gate.launch_checked_with_share_diagnosed(Some(&id), b"diag-client", peer, Some(&mode), |_, _| Ok(Some(())));
        assert_eq!(both_missing, Err(LaunchGateRejection::MissingPermitAndDisplay));

        gate.arm(&id, owner, peer).unwrap();
        assert_eq!(gate.pending_state(), (true, false));

        let display_missing: std::result::Result<std::result::Result<Option<()>, ()>, LaunchGateRejection> =
            gate.launch_checked_with_share_diagnosed(Some(&id), b"diag-client", peer, Some(&mode), |_, _| Ok(Some(())));
        assert_eq!(display_missing, Err(LaunchGateRejection::DisplayNotPrepared));

        let display = json!({"requestId": id, "owner": hex::encode(owner), "mode": mode, "ready": true});
        gate.prepare(&display, || false).unwrap();
        assert_eq!(gate.pending_state(), (true, true));

        gate.revoke(Some(owner));
        assert_eq!(gate.pending_state(), (false, true));

        let permit_missing: std::result::Result<std::result::Result<Option<()>, ()>, LaunchGateRejection> =
            gate.launch_checked_with_share_diagnosed(Some(&id), b"diag-client", peer, Some(&mode), |_, _| Ok(Some(())));
        assert_eq!(permit_missing, Err(LaunchGateRejection::MissingPermit));
    }

    #[test]
    fn admin_worker_guard_and_deadline_stream_bound_slowloris() {
        // 1) Verify ConnectionGuard enforces the 16-worker cap and releases on unwind.
        let workers = Arc::new(AtomicUsize::new(0));
        let mut guards = Vec::new();
        for _ in 0..16 {
            guards.push(crate::ConnectionGuard::try_acquire(&workers, 16).unwrap());
        }
        assert!(crate::ConnectionGuard::try_acquire(&workers, 16).is_none());
        guards.pop();
        let workers_panic = workers.clone();
        assert!(std::panic::catch_unwind(move || {
            let _g = crate::ConnectionGuard::try_acquire(&workers_panic, 16).unwrap();
            panic!("simulated admin handler panic");
        })
        .is_err());
        assert_eq!(workers.load(Ordering::Acquire), 15);
        drop(guards);
        assert_eq!(workers.load(Ordering::Acquire), 0);

        // 2) Verify DeadlineStream wrapping StreamOwned evicts a 1-byte TLS dripper.
        let dir = tempfile::tempdir().unwrap();
        let (cert_pem, key_pem) = crate::bootstrap::windows::new_identity().unwrap();
        std::fs::write(dir.path().join("host.pem"), &cert_pem).unwrap();
        std::fs::write(dir.path().join("host-key.pem"), key_pem.as_bytes()).unwrap();
        let id = crate::identity::Identity::open(dir.path()).unwrap();
        let tls = id.admin_tls().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let client = thread::spawn(move || {
            let mut s = std::net::TcpStream::connect(addr).unwrap();
            let _ = s.write_all(&[0x16, 0x03, 0x01, 0x40, 0x00]);
            for _ in 0..20 {
                thread::sleep(Duration::from_millis(80));
                if s.write_all(&[0x00]).is_err() {
                    break;
                }
            }
        });

        let (sock, _) = listener.accept().unwrap();
        let started = Instant::now();
        let deadline_sock = crate::DeadlineStream::new(
            sock,
            started + Duration::from_millis(350),
            Some(Duration::from_secs(4)),
        );
        let connection = ServerConnection::new(tls).unwrap();
        let mut stream = StreamOwned::new(connection, deadline_sock);
        let mut byte = [0u8; 1];
        let err = stream.read(&mut byte).unwrap_err();
        assert!(
            matches!(err.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock),
            "expected timeout, got {err:?}"
        );
        assert!(started.elapsed() < Duration::from_millis(1200));
        let _ = client.join();
    }

    #[test]
    fn prepare_rejects_non_uuid_output_fast_and_sanitizes_400_detail() {
        let gate = Gate::default();
        let id = uuid::Uuid::new_v4().to_string();
        let owner = hex::encode(Sha256::digest(b"client"));
        let err = gate
            .prepare(
                &json!({
                    "requestId": id,
                    "owner": owner,
                    "output": "headless-fallback",
                    "ready": true
                }),
                || false,
            )
            .unwrap_err();
        let detail = sanitize_admin_error_detail(&err);
        assert!(
            detail.contains("not a valid display UUID"),
            "expected clear non-UUID output error, got: {detail}"
        );
        assert!(!detail.contains('\n'));
    }

    #[test]
    fn prelogin_mutation_allowlist_is_strict() {
        assert!(prelogin_mutation_allowed(Some("POST"), Some("/api/piulink/device-access")));
        assert!(prelogin_mutation_allowed(Some("POST"), Some("/api/piulink/prepared")));
        assert!(!prelogin_mutation_allowed(Some("GET"), Some("/api/piulink/device-access")));
        for path in [
            "/api/clients/update",
            "/api/clients/unpair",
            "/api/clients/unpair-all",
            "/api/apps/close",
            "/api/apps",
            "/api/config",
            "/api/password",
            "/api/covers/upload",
            "/api/vigembus/install",
            "/api/restart",
            "/api/reset-display-device-persistence",
            "/api/piulink/virtual-display",
        ] {
            assert!(
                !prelogin_mutation_allowed(Some("POST"), Some(path)),
                "expected POST {path} to be denied in PreloginOnly mode"
            );
        }
        assert!(!prelogin_mutation_allowed(Some("DELETE"), Some("/api/apps/0")));
    }

    #[test]
    fn concurrent_arm_and_prepare_for_two_clients_do_not_clobber_each_other() {
        let gate = Gate::default();
        let owner_a: [u8; 32] = Sha256::digest(b"client-a").into();
        let owner_b: [u8; 32] = Sha256::digest(b"client-b").into();
        let id_a = uuid::Uuid::new_v4().to_string();
        let id_b = uuid::Uuid::new_v4().to_string();
        let peer_a: HostAddress = "192.0.2.10".parse().unwrap();
        let peer_b: HostAddress = "192.0.2.11".parse().unwrap();
        let mode = String::from("1920x1080x60");

        gate.arm(&id_a, owner_a, peer_a).unwrap();
        gate.arm(&id_b, owner_b, peer_b).unwrap();

        assert_eq!(
            gate.prepare(
                &json!({"requestId": id_a, "owner": hex::encode(owner_a), "mode": mode, "ready": true}),
                || false,
            )
            .unwrap(),
            PrepareOutcome::Ready
        );
        // Client B joins shared while Client A's lease is still pending — must NOT conflict or clobber A.
        assert_eq!(
            gate.prepare(
                &json!({"requestId": id_b, "owner": hex::encode(owner_b), "mode": mode, "ready": true, "shared": true}),
                || false,
            )
            .unwrap(),
            PrepareOutcome::Ready
        );

        let launched_b: std::result::Result<std::result::Result<Option<bool>, ()>, LaunchGateRejection> =
            gate.launch_checked_with_share_diagnosed(
                Some(&id_b),
                b"client-b",
                peer_b,
                Some(&mode),
                |_, shared| Ok(Some(shared)),
            );
        assert_eq!(launched_b, Ok(Ok(Some(true))));

        // Client A's permit and display lease must remain intact and launchable.
        let launched_a: std::result::Result<std::result::Result<Option<bool>, ()>, LaunchGateRejection> =
            gate.launch_checked_with_share_diagnosed(
                Some(&id_a),
                b"client-a",
                peer_a,
                Some(&mode),
                |_, shared| Ok(Some(shared)),
            );
        assert_eq!(launched_a, Ok(Ok(Some(false))));

        // Verify bounded capacity never exceeds MAX_GRANT_SLOTS.
        for i in 0..(MAX_GRANT_SLOTS + 4) {
            let req_id = uuid::Uuid::new_v4().to_string();
            let owner: [u8; 32] = Sha256::digest(format!("client-{i}")).into();
            gate.arm(&req_id, owner, peer_a).unwrap();
            assert_eq!(
                gate.prepare(
                    &json!({"requestId": req_id, "owner": hex::encode(owner), "mode": mode, "ready": true, "shared": true}),
                    || false,
                )
                .unwrap(),
                PrepareOutcome::Ready
            );
        }
        let grants = gate.0.lock().unwrap();
        assert!(grants.permits.len() <= MAX_GRANT_SLOTS);
        assert!(grants.displays.len() <= MAX_GRANT_SLOTS);
    }
}
