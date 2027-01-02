use super::*;
use serde::Serialize;

const TRANSFER_UPLOAD_PATH: &str = "/v1/transfer/upload";
const TRANSFER_ROOTS_PATH: &str = "/v1/transfer/roots";
const TRANSFER_LIST_PATH: &str = "/v1/transfer/list";
const TRANSFER_DOWNLOAD_PATH: &str = "/v1/transfer/download";
const DIAGNOSTICS_UPLOAD_PATH: &str = "/v1/diagnostics/upload";
const MAX_TRANSFER_LIST_ENTRIES: usize = 1000;
const MAX_TRANSFER_DOWNLOAD_BYTES: u64 = 4 * 1024 * 1024 * 1024; // 4 GiB
const DEFAULT_HOST_DIAGNOSTICS_ENDPOINTS: [&str; 2] = [
    "https://piulink.atipiu.org:8443/piulink/v1/diagnostics",
    "https://atipiu.org:8443/piulink/v1/diagnostics",
];

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoteRootEntry {
    label: String,
    path: String,
    kind: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoteFileEntry {
    name: String,
    path: String,
    is_dir: bool,
    size: u64,
    modified_ms: u64,
}

#[derive(Debug, Deserialize)]
struct TransferPathRequest {
    path: String,
}

fn percent_encode_header(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.as_bytes() {
        let is_unreserved = b.is_ascii_alphanumeric() || matches!(*b, b'-' | b'_' | b'.' | b'~');
        if is_unreserved {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn is_symlink_path(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
}

fn normalize_path_for_policy(path: &Path) -> String {
    let mut normalized = path.to_string_lossy().replace('\\', "/").to_lowercase();
    while normalized.len() > 1 && normalized.ends_with('/') {
        normalized.pop();
    }
    normalized
}

fn contains_path_segment_prefix(normalized: &str, needle: &str) -> bool {
    let mut start = 0;
    while let Some(rel_idx) = normalized[start..].find(needle) {
        let end = start + rel_idx + needle.len();
        if end == normalized.len() || normalized.as_bytes()[end] == b'/' {
            return true;
        }
        start = start + rel_idx + 1;
    }
    false
}

pub(super) fn is_sensitive_path(path: &Path) -> bool {
    let normalized = normalize_path_for_policy(path);

    const SENSITIVE_SEGMENTS: &[&str] = &[
        "/.ssh",
        "/.gnupg",
        "/.aws",
        "/.kube",
        "/.docker",
        "/.config/piulink",
        "/.config/op",
        "/.config/gcloud",
        "/.config/gh",
        "/.config/google-chrome",
        "/.config/chromium",
        "/.local/share/keyrings",
        "/.local/share/piulink",
        "/.mozilla/firefox",
        "/.password-store",
        "/etc/ssh",
        "/private/etc/ssh",
        "/appdata/roaming/mozilla/firefox",
        "/appdata/local/google/chrome",
        "/appdata/local/microsoft/edge",
        "/library/application support/piulink",
        "/library/application support/piulinkhost",
        "/library/application support/firefox",
        "/library/application support/google/chrome",
        "/library/application support/chromium",
        "/library/application support/bravesoftware",
        "/library/application support/microsoft edge",
        "/library/application support/arc",
        "/library/keychains",
        "/library/safari",
        "/library/cookies",
        "/programdata/piulink",
        "/windows/system32/config",
    ];
    if SENSITIVE_SEGMENTS
        .iter()
        .any(|needle| contains_path_segment_prefix(&normalized, needle))
    {
        return true;
    }

    let file_name = normalized.rsplit('/').next().unwrap_or("");
    if file_name == ".env" || file_name.starts_with(".env.") {
        return true;
    }
    if (file_name.starts_with("ssh_host_") && file_name.ends_with("_key"))
        || file_name.starts_with("id_rsa.")
        || file_name.starts_with("id_ed25519.")
        || file_name.starts_with("id_ecdsa.")
        || file_name.starts_with("id_dsa.")
        || file_name.ends_with(".pem")
        || file_name.ends_with(".key")
        || file_name.ends_with(".pfx")
        || file_name.ends_with(".p12")
        || file_name.ends_with(".kdbx")
        || file_name.ends_with(".ppk")
        || file_name.ends_with(".keychain")
        || file_name.ends_with(".keychain-db")
    {
        return true;
    }
    const SENSITIVE_FILE_NAMES: &[&str] = &[
        "login data",
        "login data-journal",
        "cookies",
        "cookies-journal",
        "local state",
        "logins.json",
        "key4.db",
        "key3.db",
        "cert9.db",
        "host-tls-key.pem",
        "host-key.pem",
        "transfer-key.pem",
        "device-access.json",
        "device-access.secret",
        "device-access.secret.next",
        "file-transfer.json",
        "file-transfer-peers.json",
        "auto-unlock.secret",
        "authorized_keys",
        "administrators_authorized_keys",
        "id_rsa",
        "id_ed25519",
        "id_ecdsa",
        "id_dsa",
        ".netrc",
        ".pgpass",
        ".npmrc",
        ".pypirc",
        ".git-credentials",
    ];
    if SENSITIVE_FILE_NAMES.contains(&file_name) {
        return true;
    }

    const SENSITIVE_ROOTS: &[&str] = &[
        "/etc/shadow",
        "/etc/gshadow",
        "/etc/sudoers",
        "/etc/master.passwd",
        "/private/etc/shadow",
        "/private/etc/sudoers",
        "/private/etc/master.passwd",
        "/var/db/dslocal",
        "/private/var/db/dslocal",
        "/proc",
        "/sys",
        "/dev",
    ];
    SENSITIVE_ROOTS.iter().any(|root| {
        normalized == *root
            || (normalized.starts_with(root)
                && normalized.as_bytes().get(root.len()) == Some(&b'/'))
    })
}

fn is_within_authorized_roots(roots: &[PathBuf], canonical: &Path) -> bool {
    roots
        .iter()
        .any(|root| canonical == root.as_path() || canonical.starts_with(root))
}

fn resolve_validated_transfer_path(raw: &str) -> std::result::Result<PathBuf, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 1024 || trimmed.contains('\0') {
        return Err("invalid_path");
    }
    let candidate = PathBuf::from(trimmed);
    if !candidate.is_absolute() {
        return Err("invalid_path");
    }
    if is_sensitive_path(&candidate) {
        return Err("access_denied");
    }
    let canonical = fs::canonicalize(&candidate).map_err(|_| "not_found")?;
    if is_sensitive_path(&canonical) {
        return Err("access_denied");
    }
    Ok(canonical)
}

fn resolve_transfer_path_within_roots(
    raw: &str,
    authorized_roots: &[PathBuf],
    forbidden_dir: Option<&Path>,
) -> std::result::Result<PathBuf, &'static str> {
    let canonical = resolve_validated_transfer_path(raw)?;
    if let Some(forbidden) = forbidden_dir {
        if canonical == forbidden || canonical.starts_with(forbidden) {
            return Err("access_denied");
        }
        if let Ok(canon_forbidden) = fs::canonicalize(forbidden) {
            if canonical == canon_forbidden || canonical.starts_with(&canon_forbidden) {
                return Err("access_denied");
            }
        }
    }
    if !is_within_authorized_roots(authorized_roots, &canonical) {
        return Err("access_denied");
    }
    Ok(canonical)
}

fn sanitize_diag_token(raw: &str, fallback: &str) -> String {
    let sanitized: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .take(64)
        .collect();
    if sanitized.is_empty() {
        fallback.to_owned()
    } else {
        sanitized
    }
}

fn normalize_diag_version(raw: &str) -> String {
    let mut v = raw.trim();
    v = v
        .strip_prefix('v')
        .or_else(|| v.strip_prefix('V'))
        .unwrap_or(v);
    if let Some(idx) = v.find(['-', '+']) {
        if idx > 0 {
            v = &v[..idx];
        }
    }
    let parts: Vec<&str> = v.split('.').collect();
    let valid = parts.len() == 3
        && (1..=4).contains(&parts[0].len())
        && (1..=4).contains(&parts[1].len())
        && (1..=5).contains(&parts[2].len())
        && parts.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit()));
    if valid {
        v.to_owned()
    } else {
        env!("CARGO_PKG_VERSION").to_owned()
    }
}

fn redact_host_diag_line(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(240));
    for token in raw.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        let lower = token.to_ascii_lowercase();
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("piulink://")
            || lower.starts_with("rtsp://")
            || lower.starts_with("rtspenc://")
        {
            out.push_str("[url]");
        } else if token.starts_with("/Users/") || token.starts_with("/private/var/") {
            out.push_str("[path]");
        } else if [
            "password=",
            "passwd=",
            "secret=",
            "token=",
            "permit=",
            "pin=",
            "invite=",
            "bearer=",
        ]
        .iter()
        .any(|k| lower.starts_with(k))
        {
            if let Some((k, _)) = token.split_once('=') {
                out.push_str(k);
                out.push_str("=[redacted]");
            } else {
                out.push_str("[redacted]");
            }
        } else {
            for ch in token.chars().filter(|c| !c.is_control()) {
                out.push(ch);
            }
        }
        if out.chars().count() >= 240 {
            break;
        }
    }
    out.chars().take(240).collect()
}

fn read_macos_host_log_tail(max_lines: usize) -> Vec<(String, &'static str)> {
    let Some(home) = env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let path = home.join("Library/Logs/PiuLink/host.log");
    let Ok(mut file) = fs::File::open(&path) else {
        return Vec::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if len == 0 {
        return Vec::new();
    }
    let start = len.saturating_sub(32 * 1024);
    if start > 0 {
        use std::io::{Seek, SeekFrom};
        if file.seek(SeekFrom::Start(start)).is_err() {
            return Vec::new();
        }
    }
    let mut buf = Vec::new();
    if file.read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.lines().collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    let skip_n = lines.len().saturating_sub(max_lines);
    lines
        .into_iter()
        .skip(skip_n)
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|line| {
            let lower = line.to_ascii_lowercase();
            let level = if lower.contains("error") || lower.contains("panic") || lower.contains("fatal") {
                "error"
            } else if lower.contains("warn") || lower.contains("fail") || lower.contains("timeout") {
                "warning"
            } else {
                "info"
            };
            (redact_host_diag_line(line), level)
        })
        .filter(|(line, _)| !line.is_empty())
        .collect()
}

pub(super) fn build_macos_host_joint_diagnostics_payload(
    now_sec: u64,
    host_version: &str,
    correlation_id: &str,
    client_platform: &str,
    client_report_id: &str,
    port: u16,
    active_stream: bool,
    hevc_mode: i32,
    av1_mode: i32,
    log_lines: &[(String, &'static str)],
) -> Value {
    let valid_time = now_sec.clamp(946_684_800, 4_102_444_800);
    let corr = sanitize_diag_token(correlation_id, "");
    let client = sanitize_diag_token(client_platform, "unknown");
    let report = sanitize_diag_token(client_report_id, &corr);
    let snap_detail = format!(
        "joint_upload correlation={corr} client={client} client_report={report}"
    );
    let desc = format!(
        "joint-upload correlation={corr} client={client} clientReport={report}"
    );
    let mut events = vec![
        json!({
            "time": valid_time,
            "code": "diag.snapshot",
            "level": "info",
            "detail": snap_detail,
        }),
        json!({
            "time": valid_time,
            "code": "host.health",
            "level": "info",
            "detail": format!(
                "arch={} port={} active_stream={} hevc={} av1={}",
                std::env::consts::ARCH,
                port,
                active_stream,
                hevc_mode,
                av1_mode
            ),
        }),
    ];
    for (detail, level) in log_lines.iter().take(48) {
        events.push(json!({
            "time": valid_time,
            "code": "host.log",
            "level": *level,
            "detail": detail,
        }));
    }
    json!({
        "schema": 1,
        "platform": "macos-host",
        "version": normalize_diag_version(host_version),
        "description": desc,
        "events": events,
    })
}

impl Host {
    pub(super) fn companion_request(
        &self,
        stream: &mut StreamOwned<ServerConnection, TcpStream>,
        channel: Channel,
        certificate: &[u8],
        deadline: Instant,
    ) -> Result<()> {
        let request =
            match read_incoming_request(&mut DeadlineReader { stream, deadline }, deadline) {
                Ok(Incoming::Upload(upload)) => {
                    return self.transfer_upload_request(stream, channel, certificate, upload);
                }
                Ok(Incoming::Regular(request)) => request,
                Err(error) => {
                    return companion_reply(
                        stream,
                        error.status,
                        json!({"error": error.code}),
                        None,
                    );
                }
            };
        if let Some(session) = request.microphone_session {
            return self.microphone_request(stream, channel, certificate, session);
        }
        if request.method == "POST" && request.path == TRANSFER_DOWNLOAD_PATH {
            return self.transfer_download_request(stream, &request, channel, certificate);
        }
        let (status, body) = self.companion_response(&request, channel, certificate)?;
        let allow = (status == 405).then_some(
            if matches!(
                request.path.as_str(),
                "/v1/displays" | "/v1/capabilities" | "/v1/ssh" | MICROPHONE_PATH | TRANSFER_ROOTS_PATH
            ) {
                "GET"
            } else {
                "POST"
            },
        );
        companion_reply(stream, status, body, allow)
    }

    pub(super) fn microphone_token(
        &self,
        certificate: &[u8],
        channel: Channel,
        session: Uuid,
    ) -> Option<Arc<AtomicBool>> {
        let _access = self.access.lock().unwrap_or_else(|e| e.into_inner());
        if self.stopped.load(Ordering::Acquire)
            || !self.admitted(certificate).unwrap_or(false)
            || (channel.route == ChannelRoute::Tunnel && !self.authority.route_enabled(channel))
        {
            return None;
        }
        self.sessions
            .prepared_session_token(certificate, channel, session)
            .or_else(|| self.sessions.active_session_token(certificate))
    }

    pub(super) fn microphone_request(
        &self,
        stream: &mut StreamOwned<ServerConnection, TcpStream>,
        channel: Channel,
        certificate: &[u8],
        session: Uuid,
    ) -> Result<()> {
        let reject = |stream: &mut StreamOwned<ServerConnection, TcpStream>, status, error| {
            companion_reply(stream, status, json!({"error": error}), None)
        };
        let Some(token) = self.microphone_token(certificate, channel, session) else {
            return reject(stream, 403, "microphone_session_inactive");
        };
        let Some(device) = self.ready_microphone() else {
            return reject(stream, 503, "virtual_microphone_unavailable");
        };
        let Some(_connection) = device.claim() else {
            return reject(stream, 409, "microphone_busy");
        };
        let mut output = match microphone::Output::open(
            &device.helper,
            &device.uid,
            &device.name,
            device.default_input_route.as_deref(),
        ) {
            Ok(output) => output,
            Err(error) => {
                eprintln!("Virtual microphone open failed: {error:#}");
                return reject(stream, 503, "virtual_microphone_unavailable");
            }
        };
        let current = || {
            !token.load(Ordering::Acquire)
                && self
                    .microphone_token(certificate, channel, session)
                    .is_some_and(|current| Arc::ptr_eq(&token, &current))
        };
        if !current() {
            return reject(stream, 403, "microphone_session_inactive");
        }
        stream.sock.set_nodelay(true)?;
        stream.sock.set_read_timeout(Some(MICROPHONE_POLL))?;
        stream.sock.set_write_timeout(Some(MICROPHONE_POLL))?;
        microphone_upgrade(stream, output.name())?;
        device.active.store(true, Ordering::Release);
        // Errors after the 101 must close the upgraded channel without
        // writing a JSON response into the PCM transport.
        if let Err(error) = microphone::stream(stream, &mut output, current) {
            eprintln!("Virtual microphone stream ended with error: {error:#}");
        }
        Ok(())
    }

    pub(super) fn inbox_upload_authorized(&self, channel: Channel, certificate: &[u8]) -> bool {
        let _access = self.access.lock().unwrap_or_else(|e| e.into_inner());
        !self.stopped.load(Ordering::Acquire)
            && self.authority.route_enabled(channel)
            && self.is_permanently_trusted_peer(certificate)
    }

    fn transfer_upload_request(
        &self,
        stream: &mut StreamOwned<ServerConnection, TcpStream>,
        channel: Channel,
        certificate: &[u8],
        upload: InboxUpload,
    ) -> Result<()> {
        let authorized = || self.inbox_upload_authorized(channel, certificate);
        if !authorized() {
            return companion_reply(stream, 403, json!({"error":"permanent_trust_required"}), None);
        }
        let Some(files) = self.ready_file_transfers() else {
            return companion_reply(stream, 503, json!({"error":"transfer_unavailable"}), None);
        };
        // Only the configured inbox can receive data. X-PiuLink-Path is never a destination.
        if self.is_within_host_profile(&files.inbox) {
            return companion_reply(stream, 403, json!({"error":"invalid_inbox"}), None);
        }
        if upload.expect_continue {
            stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
            stream.flush()?;
        }
        let deadline = Instant::now() + Duration::from_secs(300);
        let incoming = DeadlineReader { stream, deadline };
        let result = transfer::receive_inbox_upload(
            &mut upload.prefix.as_slice().chain(incoming),
            &files.inbox,
            &upload.name,
            upload.size,
            &self.stopped,
            deadline,
            authorized,
        );
        match result {
            Ok(()) => companion_reply(stream, 200, json!({"ok":true, "size":upload.size}), None),
            Err(_) if !authorized() => companion_reply(stream, 403, json!({"error":"authorization_revoked"}), None),
            Err(_) => companion_reply(stream, 400, json!({"error":"inbox_upload_failed"}), None),
        }
    }

    fn companion_capabilities(&self) -> Value {
        json!({
            "platform": "macos",
            "transferUpload": self.ready_file_transfers().is_some(),
            "transferUploadInboxOnly": true,
            "transferMkdir": false,
            "fileReceiverPort": self.ready_file_transfers().map(|files| files.port),
            "terminal": false,
            "sshProfile": true,
        })
    }

    pub(super) fn companion_response(
        &self,
        request: &CompanionRequest,
        channel: Channel,
        certificate: &[u8],
    ) -> Result<(u16, Value)> {
        let mut access = self.access.lock().unwrap_or_else(|e| e.into_inner());
        let protected = self.authority.enabled();
        if !self.admitted(certificate)? {
            return Ok((403, json!({"error": "device_not_paired"})));
        }
        if !self.authority.route_enabled(channel) {
            return Ok((403, json!({"error": "device_authorization_required"})));
        }
        let fallback = self.sessions.configured_display();
        let response = match (request.method.as_str(), request.path.as_str()) {
            ("POST", transfer_peers::PAIR_PATH) => {
                self.file_pair(request, channel, certificate, &access)
            }
            ("GET", "/v1/capabilities") => (200, self.companion_capabilities()),
            // Older clients use 404 to select their existing system SSH fallback.
            ("GET" | "POST", "/v1/terminal/sessions") => (404, json!({
                "error":"terminal_unavailable", "sshProfile":"/v1/ssh", "platform":"macos"
            })),
            ("GET", "/v1/ssh") => {
                if !self.is_permanently_trusted_peer(certificate) {
                    return Ok((403, json!({"error":"permanent_trust_required"})));
                }
                drop(access);
                // The OS owns Remote Login. Only suggest the account after launchd
                // reports a loaded SSH service, never enable it on a network request.
                let enabled = Command::new("/bin/launchctl")
                    .args(["print", "system/com.openssh.sshd"])
                    .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
                    .status().is_ok_and(|status| status.success());
                if !enabled {
                    return Ok((503, json!({"error":"remote_login_unavailable", "enabled":false, "platform":"macos"})));
                }
                let user = Command::new("/usr/bin/id").arg("-un").output()
                    .ok().filter(|out| out.status.success())
                    .and_then(|out| String::from_utf8(out.stdout).ok())
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty() && s != "root" && s.len() <= 128 && !s.chars().any(char::is_control));
                match user {
                    Some(user) => (200, json!({"platform":"macos", "enabled":true, "port":22, "username":user})),
                    None => (503, json!({"error":"remote_login_unavailable", "enabled":false, "platform":"macos"})),
                }
            }
            ("GET", TRANSFER_ROOTS_PATH) => {
                let permanently_trusted = self.is_permanently_trusted_peer(certificate);
                drop(access);
                (
                    200,
                    json!({ "roots": self.collect_transfer_roots(permanently_trusted), "capabilities": self.companion_capabilities() }),
                )
            }
            ("POST", TRANSFER_LIST_PATH) => {
                let permanently_trusted = self.is_permanently_trusted_peer(certificate);
                drop(access);
                if !permanently_trusted {
                    return Ok((403, json!({"error": "permanent_trust_required"})));
                }
                self.transfer_list_response(&request.body)
            }
            ("POST", DIAGNOSTICS_UPLOAD_PATH) => {
                drop(access);
                self.diagnostics_upload_response(&request.body)
            }
            ("POST", INPUT_STATUS_PATH) => {
                return Ok(self.input_status(&request.body, channel, certificate, access));
            }
            ("POST", displays::SESSION_PATH) => {
                return self.session_displays(&request.body, channel, certificate, access);
            }
            ("POST", clipboard::PATH) => {
                let Some(helper) = &self.clipboard else {
                    return Ok((404, json!({"error": "unsupported"})));
                };
                let Some(command) = clipboard::Request::parse(&request.body) else {
                    return Ok((400, json!({"error": "invalid_clipboard"})));
                };
                let Some(token) = self
                    .sessions
                    .prepared_session_token(certificate, channel, command.id)
                else {
                    return Ok((403, json!({"error": "session_required"})));
                };
                drop(access);
                let exchange = clipboard::exchange(helper, &command, &token);
                if !self
                    .microphone_token(certificate, channel, command.id)
                    .is_some_and(|current| Arc::ptr_eq(&token, &current))
                {
                    return Ok((403, json!({"error": "session_required"})));
                }
                match exchange {
                    Ok(Some(snapshot)) => (200, serde_json::to_value(snapshot)?),
                    Ok(None) => (409, json!({"error": "clipboard_busy"})),
                    Err(error) => {
                        eprintln!("Clipboard exchange failed: {error:#}");
                        (503, json!({"error": "clipboard_unavailable"}))
                    }
                }
            }
            ("GET", "/v1/displays") => {
                drop(access);
                match self.capture_inventory() {
                    Ok(inventory) => {
                        let selected = self.sessions.active_display().or(fallback);
                        let mut response = inventory.response(&self.identity.id, selected);
                        response["capabilities"] = self.companion_capabilities();
                        (200, response)
                    }
                    Err(error) => {
                        eprintln!("Display inventory unavailable: {error}");
                        (503, json!({"error": "display_inventory_unavailable"}))
                    }
                }
            }
            ("POST", "/v1/displays/select") => {
                drop(access);
                self.sessions.drain_stopping();
                if !self.sessions.can_prepare_for(certificate) {
                    return Ok((409, json!({"error": "stream_active", "retrySamePermit": protected})));
                }
                let inventory = match self.capture_inventory() {
                    Ok(inventory) => inventory,
                    Err(error) => {
                        eprintln!("Display inventory unavailable: {error}");
                        return Ok((503, json!({"error": "display_inventory_unavailable"})));
                    }
                };
                let prepared = match inventory.selection(&request.body, fallback) {
                    Ok(prepared) => prepared,
                    Err(error) => return Ok((error.status, json!({"error": error.code}))),
                };
                let mut access = self.access.lock().unwrap_or_else(|e| e.into_inner());
                if !self.admitted(certificate)? {
                    return Ok((403, json!({"error": "device_authorization_required"})));
                }
                if !self.sessions.can_prepare_for(certificate) {
                    return Ok((409, json!({"error": "stream_active", "retrySamePermit": protected})));
                }
                if !access.can_prepare(prepared.request, channel, prepared.display) {
                    return Ok((
                        409,
                        json!({"error": "display_preparing", "retrySamePermit": protected}),
                    ));
                }
                let already_prepared = access.pending_display.as_ref().is_some_and(|lease| {
                    lease.request == prepared.request
                        && lease.display == prepared.display
                        && lease.matches_channel(channel)
                });
                if !already_prepared {
                    let authorized = match prepared.permit.as_ref() {
                        Some(permit) if protected => {
                            self.authority.reserve(permit, channel, prepared.request)
                                && self.authority.consume(permit, channel, prepared.request)
                        }
                        None => !protected,
                        _ => false,
                    };
                    if !authorized {
                        return Ok((403, json!({"error": "device_authorization_required"})));
                    }
                    access.prepare(prepared.request, channel, prepared.display);
                }
                (
                    200,
                    json!({"status": "ready", "requestId": prepared.request.to_string()}),
                )
            }
            ("POST", "/v1/displays/lease") => match displays::abort_request(&request.body) {
                Ok(id) if access.abort(id, channel) => (200, json!({"status": "accepted"})),
                Ok(_) => (409, json!({"status": "conflict"})),
                Err(error) => (error.status, json!({"error": error.code})),
            },
            (
                _,
                "/v1/displays"
                | "/v1/displays/select"
                | "/v1/displays/lease"
                | clipboard::PATH
                | INPUT_STATUS_PATH
                | displays::SESSION_PATH
                | MICROPHONE_PATH
                | transfer_peers::PAIR_PATH
                | "/v1/ssh"
                | "/v1/capabilities"
                | TRANSFER_ROOTS_PATH
                | TRANSFER_LIST_PATH
                | TRANSFER_DOWNLOAD_PATH
                | TRANSFER_UPLOAD_PATH
                | DIAGNOSTICS_UPLOAD_PATH,
            ) => (405, json!({"error": "method_not_allowed"})),
            _ => (404, json!({"error": "unsupported"})),
        };
        Ok(response)
    }

    pub(super) fn input_status(
        &self,
        body: &[u8],
        channel: Channel,
        certificate: &[u8],
        access: MutexGuard<'_, AccessState>,
    ) -> (u16, Value) {
        let Some((id, action)) = InputStatusRequest::parse(body) else {
            return (400, json!({"error": "invalid_request"}));
        };
        if matches!(action, InputStatusAction::VirtualMicrophoneUse) {
            let Some(token) = self
                .sessions
                .prepared_session_token(certificate, channel, id)
            else {
                return (403, json!({"error": "session_required"}));
            };
            drop(access);
            let usage = self.microphone.get().and_then(RemoteMicrophone::supported_use);
            return if self
                .microphone_token(certificate, channel, id)
                .is_some_and(|current| Arc::ptr_eq(&token, &current))
            {
                (200, json!({"supported": usage.is_some(), "active": usage.unwrap_or(false)}))
            } else {
                (403, json!({"error": "session_required"}))
            };
        }
        let Some((display, token)) = self
            .sessions
            .prepared_session_display(certificate, channel, id)
        else {
            return (403, json!({"error": "session_required"}));
        };
        drop(access);
        let status = action.probe(display);
        if !self
            .microphone_token(certificate, channel, id)
            .is_some_and(|current| Arc::ptr_eq(&token, &current))
        {
            return (403, json!({"error": "session_required"}));
        }
        match status {
            Some(status) => (200, status),
            None => (503, json!({"error": "input_unavailable"})),
        }
    }

    pub(super) fn is_permanently_trusted_peer(&self, certificate: &[u8]) -> bool {
        if !self.admitted(certificate).unwrap_or(false) {
            return false;
        }
        let owner = certificate_owner(certificate);
        if let Some(trusted) = self.authority.device_trust_for_cert(&owner) {
            return trusted;
        }
        self.identity
            .authorized_for_mode(certificate, false)
            .unwrap_or(false)
    }

    fn is_within_host_profile(&self, path: &Path) -> bool {
        let profile = self.identity.profile();
        let in_explicit_inbox = self.files.as_ref().is_some_and(|files| {
            let inbox = &files.inbox;
            if inbox == profile {
                return false;
            }
            if path == inbox || path.starts_with(inbox) {
                return true;
            }
            fs::canonicalize(inbox)
                .ok()
                .is_some_and(|canon_inbox| {
                    let not_same_as_profile = fs::canonicalize(profile)
                        .ok()
                        .is_none_or(|cp| canon_inbox != cp);
                    not_same_as_profile && (path == canon_inbox || path.starts_with(&canon_inbox))
                })
        });
        if in_explicit_inbox {
            return false;
        }
        if path == profile || path.starts_with(profile) {
            return true;
        }
        if let Ok(canon_profile) = fs::canonicalize(profile) {
            if path == canon_profile || path.starts_with(&canon_profile) {
                return true;
            }
        }
        false
    }

    fn collect_transfer_roots(&self, permanently_trusted: bool) -> Vec<RemoteRootEntry> {
        let mut roots = Vec::new();
        let mut seen = std::collections::HashSet::new();

        let mut push_root = |label: &str, path: PathBuf, kind: &str| {
            if !path.is_dir()
                || is_symlink_path(&path)
                || is_sensitive_path(&path)
                || self.is_within_host_profile(&path)
            {
                return;
            }
            let Ok(canon) = fs::canonicalize(&path) else {
                return;
            };
            if is_sensitive_path(&canon) || self.is_within_host_profile(&canon) {
                return;
            }
            let display = path.to_string_lossy().to_string();
            let key = canon.to_string_lossy().to_lowercase();
            if seen.insert(key) {
                roots.push(RemoteRootEntry {
                    label: label.to_string(),
                    path: display,
                    kind: kind.to_string(),
                });
            }
        };

        if let Some(files) = &self.files {
            if files.inbox.is_dir() {
                push_root("PiuLink 接收目录", files.inbox.clone(), "inbox");
            }
        }

        if !permanently_trusted {
            return roots;
        }

        let mut has_explicit_shared = false;
        let ft_cfg_path = self.identity.profile().join("file-transfer.json");
        if let Ok(raw) = fs::read(&ft_cfg_path) {
            if let Ok(val) = serde_json::from_slice::<Value>(&raw) {
                if let Some(arr) = val
                    .get("sharedDirs")
                    .or_else(|| val.get("shared_dirs"))
                    .and_then(Value::as_array)
                {
                    for item in arr {
                        if let Some(raw_dir) = item.as_str().map(str::trim).filter(|s| !s.is_empty())
                        {
                            let p = PathBuf::from(raw_dir);
                            if p != Path::new("/") && p.is_dir() {
                                let label = p
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("共享目录")
                                    .to_string();
                                push_root(&label, p, "shared");
                                has_explicit_shared = true;
                            }
                        }
                    }
                }
            }
        }

        if !has_explicit_shared {
            if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
                push_root("桌面", home.join("Desktop"), "desktop");
                push_root("下载", home.join("Downloads"), "downloads");
                push_root("文档", home.join("Documents"), "documents");
                push_root("图片", home.join("Pictures"), "pictures");
                push_root("影片", home.join("Movies"), "videos");
                push_root("视频", home.join("Videos"), "videos");
            }
        }

        roots
    }

    fn authorized_transfer_root_paths(&self, permanently_trusted: bool) -> Vec<PathBuf> {
        self.collect_transfer_roots(permanently_trusted)
            .into_iter()
            .filter_map(|r| fs::canonicalize(&r.path).ok())
            .filter(|p| {
                !is_sensitive_path(p) && !is_symlink_path(p) && !self.is_within_host_profile(p)
            })
            .collect()
    }

    fn resolve_authorized_transfer_path(
        &self,
        raw: &str,
        permanently_trusted: bool,
    ) -> std::result::Result<(PathBuf, Vec<PathBuf>), &'static str> {
        let roots = self.authorized_transfer_root_paths(permanently_trusted);
        let canonical = resolve_transfer_path_within_roots(raw, &roots, None)?;
        if self.is_within_host_profile(&canonical) {
            return Err("access_denied");
        }
        Ok((canonical, roots))
    }

    fn transfer_list_response(&self, body: &[u8]) -> (u16, Value) {
        let Ok(req) = serde_json::from_slice::<TransferPathRequest>(body) else {
            return (400, json!({"error": "invalid_request"}));
        };
        let (canonical, authorized_roots) =
            match self.resolve_authorized_transfer_path(&req.path, true) {
                Ok(v) => v,
                Err(code) => {
                    let status = match code {
                        "not_found" => 404,
                        "access_denied" => 403,
                        _ => 400,
                    };
                    return (status, json!({"error": code}));
                }
            };
        if !canonical.is_dir() {
            return (400, json!({"error": "not_a_directory"}));
        }
        let Ok(read_dir) = fs::read_dir(&canonical) else {
            return (403, json!({"error": "access_denied"}));
        };

        let mut entries = Vec::new();
        let mut truncated = false;
        for entry_res in read_dir {
            let Ok(entry) = entry_res else { continue };
            let Ok(sym_meta) = entry.file_type() else { continue };
            if sym_meta.is_symlink() {
                continue;
            }
            let entry_fs_path = entry.path();
            if is_symlink_path(&entry_fs_path) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.is_empty() || name.starts_with('.') {
                continue;
            }
            if is_sensitive_path(&entry_fs_path) || self.is_within_host_profile(&entry_fs_path) {
                continue;
            }
            let Ok(canon_entry) = fs::canonicalize(&entry_fs_path) else {
                continue;
            };
            if is_sensitive_path(&canon_entry)
                || self.is_within_host_profile(&canon_entry)
                || !is_within_authorized_roots(&authorized_roots, &canon_entry)
            {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let is_dir = meta.is_dir();
            let size = if is_dir { 0 } else { meta.len() };
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let entry_path = entry_fs_path.to_string_lossy().to_string();
            entries.push(RemoteFileEntry {
                name,
                path: entry_path,
                is_dir,
                size,
                modified_ms,
            });
        }

        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
        });
        if entries.len() > MAX_TRANSFER_LIST_ENTRIES {
            entries.truncate(MAX_TRANSFER_LIST_ENTRIES);
            truncated = true;
        }

        let display_path = canonical.to_string_lossy().to_string();
        let parent = canonical
            .parent()
            .filter(|p| is_within_authorized_roots(&authorized_roots, p))
            .map(|p| p.to_string_lossy().to_string())
            .filter(|p| !p.is_empty() && p != &display_path);

        (
            200,
            json!({
                "path": display_path,
                "parent": parent,
                "entries": entries,
                "truncated": truncated,
            }),
        )
    }

    fn transfer_download_request(
        &self,
        stream: &mut StreamOwned<ServerConnection, TcpStream>,
        request: &CompanionRequest,
        channel: Channel,
        certificate: &[u8],
    ) -> Result<()> {
        {
            let _access = self.access.lock().unwrap_or_else(|e| e.into_inner());
            if !self.admitted(certificate)? {
                return companion_reply(stream, 403, json!({"error": "device_not_paired"}), None);
            }
            if !self.authority.route_enabled(channel) {
                return companion_reply(
                    stream,
                    403,
                    json!({"error": "device_authorization_required"}),
                    None,
                );
            }
            if !self.is_permanently_trusted_peer(certificate) {
                return companion_reply(
                    stream,
                    403,
                    json!({"error": "permanent_trust_required"}),
                    None,
                );
            }
        }
        let Ok(req) = serde_json::from_slice::<TransferPathRequest>(&request.body) else {
            return companion_reply(stream, 400, json!({"error": "invalid_request"}), None);
        };
        let (canonical, _) = match self.resolve_authorized_transfer_path(&req.path, true) {
            Ok(v) => v,
            Err(code) => {
                let status = match code {
                    "not_found" => 404,
                    "access_denied" => 403,
                    _ => 400,
                };
                return companion_reply(stream, status, json!({"error": code}), None);
            }
        };
        let meta = match fs::metadata(&canonical) {
            Ok(m) if m.is_file() => m,
            Ok(_) => {
                return companion_reply(stream, 400, json!({"error": "not_a_file"}), None);
            }
            Err(_) => {
                return companion_reply(stream, 404, json!({"error": "not_found"}), None);
            }
        };
        let size = meta.len();
        if size > MAX_TRANSFER_DOWNLOAD_BYTES {
            return companion_reply(stream, 400, json!({"error": "file_too_large"}), None);
        }
        let mut file = match fs::File::open(&canonical) {
            Ok(f) => f,
            Err(_) => {
                return companion_reply(stream, 403, json!({"error": "access_denied"}), None);
            }
        };

        let file_name = canonical
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("download.bin");
        let encoded_name = percent_encode_header(file_name);

        let _ = stream.sock.set_write_timeout(Some(Duration::from_secs(30)));
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {size}\r\nX-File-Name: {encoded_name}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(header.as_bytes())?;

        let mut chunk = [0u8; 65536];
        let mut remaining = size;
        while remaining > 0 {
            let to_read = (remaining as usize).min(chunk.len());
            let n = file.read(&mut chunk[..to_read])?;
            if n == 0 {
                break;
            }
            stream.write_all(&chunk[..n])?;
            remaining -= n as u64;
        }
        stream.flush()?;
        Ok(())
    }

    fn diagnostics_upload_response(&self, body: &[u8]) -> (u16, Value) {
        let parsed: Value = serde_json::from_slice(body).unwrap_or_default();
        let correlation_id = sanitize_diag_token(
            parsed
                .get("correlationId")
                .and_then(Value::as_str)
                .unwrap_or(""),
            "",
        );
        let client_platform = sanitize_diag_token(
            parsed
                .get("clientPlatform")
                .and_then(Value::as_str)
                .unwrap_or("unknown"),
            "unknown",
        );
        let client_report_id = sanitize_diag_token(
            parsed
                .get("clientReportId")
                .and_then(Value::as_str)
                .unwrap_or(&correlation_id),
            &correlation_id,
        );
        let port = self.port;
        let active_stream = self.sessions.current_application().is_some();
        let codecs = self.sessions.codecs();
        let corr_bg = correlation_id.clone();
        if env::var("PIULINK_DISABLE_JOINT_DIAG_NET").as_deref() != Ok("1") {
            let _ = thread::Builder::new()
                .name("piulink-macos-host-joint-diag".into())
                .spawn(move || {
                    let now_sec = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let logs = read_macos_host_log_tail(48);
                    let payload = build_macos_host_joint_diagnostics_payload(
                        now_sec,
                        env!("CARGO_PKG_VERSION"),
                        &corr_bg,
                        &client_platform,
                        &client_report_id,
                        port,
                        active_stream,
                        codecs.hevc,
                        codecs.av1,
                        &logs,
                    )
                    .to_string();
                    for endpoint in DEFAULT_HOST_DIAGNOSTICS_ENDPOINTS {
                        let Ok(mut child) = Command::new("/usr/bin/curl")
                            .args([
                                "-sS",
                                "--connect-timeout",
                                "6",
                                "--max-time",
                                "10",
                                "-X",
                                "POST",
                                "-H",
                                "Content-Type: application/json",
                                "-H",
                                "User-Agent: PiuLink-Host-JointDiag",
                                "--data-binary",
                                "@-",
                                "-w",
                                "\n__STATUS:%{http_code}",
                                endpoint,
                            ])
                            .stdin(Stdio::piped())
                            .stdout(Stdio::piped())
                            .stderr(Stdio::null())
                            .spawn()
                        else {
                            continue;
                        };
                        if let Some(mut stdin) = child.stdin.take() {
                            if stdin.write_all(payload.as_bytes()).is_err() {
                                let _ = child.kill();
                                let _ = child.wait();
                                continue;
                            }
                        }
                        let Ok(out) = child.wait_with_output() else {
                            continue;
                        };
                        let stdout = String::from_utf8_lossy(&out.stdout);
                        let status = stdout
                            .rsplit_once("\n__STATUS:")
                            .and_then(|(_, code)| code.trim().parse::<u16>().ok())
                            .unwrap_or(0);
                        if (200..300).contains(&status) || (400..500).contains(&status) {
                            break;
                        }
                    }
                });
        }
        (
            200,
            json!({
                "ok": true,
                "accepted": true,
                "correlationId": correlation_id,
                "hostPlatform": "macos-host",
            }),
        )
    }
}

pub(super) struct DeadlineReader<'a> {
    pub(super) stream: &'a mut StreamOwned<ServerConnection, TcpStream>,
    pub(super) deadline: Instant,
}

impl Read for DeadlineReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.stream
            .sock
            .set_read_timeout(Some(remaining.min(Duration::from_secs(2))))?;
        self.stream.read(buffer)
    }
}

pub(super) struct CompanionRequest {
    pub(super) method: String,
    pub(super) path: String,
    pub(super) body: Zeroizing<Vec<u8>>,
    pub(super) microphone_session: Option<Uuid>,
}

pub(super) struct RequestRejection {
    pub(super) status: u16,
    pub(super) code: &'static str,
}

struct InboxUpload {
    name: String,
    size: u64,
    expect_continue: bool,
    prefix: Zeroizing<Vec<u8>>,
}

enum Incoming {
    Regular(CompanionRequest),
    Upload(InboxUpload),
}

fn inbox_filename(header: &[u8]) -> Option<String> {
    let mut bytes = Vec::new();
    let mut it = header.iter().copied();
    while let Some(b) = it.next() {
        bytes.push(if b == b'%' {
            let hi = (it.next()? as char).to_digit(16)?;
            let lo = (it.next()? as char).to_digit(16)?;
            (hi * 16 + lo) as u8
        } else { b });
    }
    let name = String::from_utf8(bytes).ok()?;
    if name.chars().any(char::is_control) { return None; }
    let name = name.trim();
    if name.is_empty() || name.len() > 255 || name.starts_with('.')
        || name.contains(['/', '\\', ':'])
    {
        return None;
    }
    Some(name.to_owned())
}

#[cfg(test)]
pub(super) fn read_companion_request(
    stream: &mut impl Read,
    deadline: Instant,
) -> std::result::Result<CompanionRequest, RequestRejection> {
    match read_incoming_request(stream, deadline)? {
        Incoming::Regular(request) => Ok(request),
        Incoming::Upload(_) => Err(RequestRejection { status: 400, code: "unexpected_upload" }),
    }
}

fn read_incoming_request(
    stream: &mut impl Read,
    deadline: Instant,
) -> std::result::Result<Incoming, RequestRejection> {
    let bad_request = || RequestRejection {
        status: 400,
        code: "invalid_request",
    };
    let mut wire = Zeroizing::new(Vec::with_capacity(1024));
    let mut buffer = Zeroizing::new([0; 1024]);
    let mut search = 0;
    let head_end = loop {
        if let Some(end) = wire[search..]
            .windows(4)
            .position(|bytes| bytes == b"\r\n\r\n")
        {
            break search + end + 4;
        }
        search = wire.len().saturating_sub(3);
        let left = COMPANION_HEADER_LIMIT - wire.len();
        if left == 0 {
            return Err(RequestRejection {
                status: 431,
                code: "headers_too_large",
            });
        }
        let capacity = left.min(buffer.len());
        let count = read_companion_bytes(stream, &mut buffer[..capacity], deadline)?;
        wire.extend_from_slice(&buffer[..count]);
    };

    let mut fields = [httparse::EMPTY_HEADER; 48];
    let mut request = httparse::Request::new(&mut fields);
    match request.parse(&wire[..head_end]).map_err(|_| bad_request())? {
        httparse::Status::Complete(parsed) if parsed == head_end => {}
        _ => return Err(bad_request()),
    }
    let method = request.method.ok_or_else(bad_request)?.to_owned();
    let path = request.path.ok_or_else(bad_request)?.to_owned();
    if method == "GET" && path == MICROPHONE_PATH {
        let microphone_session =
            parse_microphone_upgrade(request.version, request.headers, wire.len() == head_end)
                .ok_or(RequestRejection {
                    status: 400,
                    code: "invalid_microphone_request",
                })?;
        return Ok(Incoming::Regular(CompanionRequest {
            method,
            path,
            body: Zeroizing::new(Vec::new()),
            microphone_session: Some(microphone_session),
        }));
    }
    let mut content_length = None;
    for header in request.headers.iter() {
        if header.name.eq_ignore_ascii_case("Transfer-Encoding") {
            return Err(bad_request());
        }
        if header.name.eq_ignore_ascii_case("Content-Length") {
            if content_length.is_some() {
                return Err(bad_request());
            }
            let value = std::str::from_utf8(header.value)
                .map_err(|_| bad_request())?
                .trim();
            if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(bad_request());
            }
            content_length = Some(value.parse::<usize>().map_err(|_| bad_request())?);
        }
    }
    let clipboard_post = method == "POST" && path == clipboard::PATH;
    if method == "POST" {
        let limit = match path.as_str() {
            INPUT_STATUS_PATH => Some(INPUT_STATUS_BODY_LIMIT),
            displays::SESSION_PATH => Some(displays::SESSION_BODY_LIMIT),
            _ => None,
        };
        if limit.is_some_and(|max| !content_length.is_some_and(|size| (2..=max).contains(&size))) {
            return Err(bad_request());
        }
    }
    if clipboard_post
        && !content_length.is_some_and(|size| (2..=clipboard::MAX_JSON).contains(&size))
    {
        return Err(RequestRejection {
            status: 400,
            code: "invalid_clipboard",
        });
    }
    if method == "POST" && content_length.is_none() {
        return Err(RequestRejection {
            status: 411,
            code: "content_length_required",
        });
    }
    let length = content_length.unwrap_or(0);
    if method == "POST" && path == TRANSFER_UPLOAD_PATH {
        if length as u64 > 2_147_483_648 {
            return Err(RequestRejection { status: 413, code: "body_too_large" });
        }
        let mut names = request.headers.iter()
            .filter(|h| h.name.eq_ignore_ascii_case("X-PiuLink-Filename"));
        let name = names.next().and_then(|h| inbox_filename(h.value)).ok_or_else(bad_request)?;
        if names.next().is_some() || wire.len() - head_end > length {
            return Err(bad_request());
        }
        let expect_continue = request.headers.iter().any(|h| {
            h.name.eq_ignore_ascii_case("Expect") && h.value.eq_ignore_ascii_case(b"100-continue")
        });
        return Ok(Incoming::Upload(InboxUpload {
            name,
            size: length as u64,
            expect_continue,
            prefix: Zeroizing::new(wire.split_off(head_end)),
        }));
    }
    if !clipboard_post && length > COMPANION_BODY_LIMIT {
        return Err(RequestRejection {
            status: 413,
            code: "body_too_large",
        });
    }
    let mut body = Zeroizing::new(wire.split_off(head_end));
    if body.len() > length || (method != "POST" && length != 0) {
        return Err(bad_request());
    }
    while body.len() < length {
        let capacity = (length - body.len()).min(buffer.len());
        let count = read_companion_bytes(stream, &mut buffer[..capacity], deadline)?;
        body.extend_from_slice(&buffer[..count]);
    }
    Ok(Incoming::Regular(CompanionRequest {
        method,
        path,
        body,
        microphone_session: None,
    }))
}

pub(super) fn parse_microphone_upgrade(
    version: Option<u8>,
    headers: &[httparse::Header<'_>],
    no_body: bool,
) -> Option<Uuid> {
    if version != Some(1) || !no_body {
        return None;
    }
    let matching = |name: &'static str| {
        headers
            .iter()
            .filter(move |header| header.name.eq_ignore_ascii_case(name))
            .map(|header| header.value)
    };
    let is_unique = |name| {
        let mut values = matching(name);
        let value = values.next()?;
        values.next().is_none().then_some(value)
    };
    let mut length = matching("Content-Length");
    if matching("Transfer-Encoding").next().is_some()
        || length.next().is_some_and(|size| size != b"0")
        || length.next().is_some()
        || is_unique("Upgrade")? != MICROPHONE_UPGRADE.as_bytes()
        || !std::str::from_utf8(is_unique("Connection")?)
            .ok()?
            .split(',')
            .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
    {
        return None;
    }
    let session = std::str::from_utf8(is_unique("X-PiuLink-Session")?).ok()?;
    (session.len() == 36)
        .then(|| Uuid::parse_str(session).ok())
        .flatten()
}

pub(super) fn microphone_upgrade(stream: &mut impl Write, name: &str) -> io::Result<()> {
    let input = BASE64.encode(name.as_bytes());
    write!(
        stream,
        "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: {MICROPHONE_UPGRADE}\r\nX-PiuLink-Input: {input}\r\n\r\n"
    )?;
    stream.flush()
}

pub(super) fn read_companion_bytes(
    stream: &mut impl Read,
    buffer: &mut [u8],
    deadline: Instant,
) -> std::result::Result<usize, RequestRejection> {
    let timed_out = || RequestRejection {
        status: 408,
        code: "request_timeout",
    };
    loop {
        if Instant::now() >= deadline {
            return Err(timed_out());
        }
        match stream.read(buffer) {
            Ok(count) if count != 0 => return Ok(count),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Err(timed_out());
            }
            _ => {
                return Err(RequestRejection {
                    status: 400,
                    code: "invalid_request",
                });
            }
        }
    }
}

pub(super) fn companion_reply(
    stream: &mut impl Write,
    status: u16,
    response: Value,
    allow: Option<&str>,
) -> Result<()> {
    let reason = match status {
        200 => "OK",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Content Too Large",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        _ => "Bad Request",
    };
    let body = Zeroizing::new(serde_json::to_vec(&response)?);
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n",
        body.len()
    )?;
    if let Some(method) = allow {
        write!(stream, "Allow: {method}\r\n")?;
    }
    stream.write_all(b"\r\n")?;
    stream.write_all(&body)?;
    stream.flush()?;
    Ok(())
}

#[cfg(test)]
mod transfer_tests {
    use super::*;

    #[test]
    fn percent_encode_preserves_ascii_and_encodes_utf8() {
        assert_eq!(percent_encode_header("report_1.pdf"), "report_1.pdf");
        assert_eq!(percent_encode_header("测试.txt"), "%E6%B5%8B%E8%AF%95.txt");
    }

    #[test]
    fn resolve_transfer_path_rejects_relative_nul_sensitive_and_out_of_root_paths() {
        let root_dir = tempfile::tempdir().unwrap();
        let allowed_dir = root_dir.path().join("Downloads");
        let outside_dir = root_dir.path().join("OutsideSecret");
        let profile_dir = allowed_dir.join("PiuLinkProfile");
        fs::create_dir_all(&allowed_dir).unwrap();
        fs::create_dir_all(&outside_dir).unwrap();
        fs::create_dir_all(&profile_dir).unwrap();

        let ok_file = allowed_dir.join("sample.txt");
        fs::write(&ok_file, b"hello macos transfer").unwrap();
        let outside_file = outside_dir.join("secret.txt");
        fs::write(&outside_file, b"top secret").unwrap();
        let profile_state = profile_dir.join("state.json");
        fs::write(&profile_state, b"{}").unwrap();
        let pem_in_allowed = allowed_dir.join("host-tls-key.pem");
        fs::write(&pem_in_allowed, b"PRIVATE KEY").unwrap();
        let env_in_allowed = allowed_dir.join(".env");
        fs::write(&env_in_allowed, b"API_KEY=123").unwrap();

        let symlink_escape = allowed_dir.join("escape_link.txt");
        std::os::unix::fs::symlink(&outside_file, &symlink_escape).unwrap();

        let canon_roots = vec![fs::canonicalize(&allowed_dir).unwrap()];

        assert_eq!(
            resolve_transfer_path_within_roots("", &canon_roots, None),
            Err("invalid_path")
        );
        assert_eq!(
            resolve_transfer_path_within_roots("relative/file.txt", &canon_roots, None),
            Err("invalid_path")
        );
        assert_eq!(
            resolve_transfer_path_within_roots("/tmp/bad\0path", &canon_roots, None),
            Err("invalid_path")
        );
        assert!(
            resolve_transfer_path_within_roots(
                ok_file.to_str().unwrap(),
                &canon_roots,
                Some(&profile_dir)
            )
            .unwrap()
            .is_file()
        );
        assert_eq!(
            resolve_transfer_path_within_roots(
                outside_file.to_str().unwrap(),
                &canon_roots,
                Some(&profile_dir)
            ),
            Err("access_denied")
        );
        assert_eq!(
            resolve_transfer_path_within_roots(
                symlink_escape.to_str().unwrap(),
                &canon_roots,
                Some(&profile_dir)
            ),
            Err("access_denied")
        );
        assert_eq!(
            resolve_transfer_path_within_roots(
                profile_state.to_str().unwrap(),
                &canon_roots,
                Some(&profile_dir)
            ),
            Err("access_denied")
        );
        assert_eq!(
            resolve_transfer_path_within_roots(
                pem_in_allowed.to_str().unwrap(),
                &canon_roots,
                Some(&profile_dir)
            ),
            Err("access_denied")
        );
        assert_eq!(
            resolve_transfer_path_within_roots(
                env_in_allowed.to_str().unwrap(),
                &canon_roots,
                Some(&profile_dir)
            ),
            Err("access_denied")
        );
    }

    #[test]
    fn sensitive_path_policy_blocks_all_macos_credentials_and_host_secrets() {
        for blocked in [
            "/Users/alice/.ssh/id_ed25519",
            "/Users/alice/.ssh/id_rsa",
            "/Users/alice/.gnupg/secring.gpg",
            "/Users/alice/.aws/credentials",
            "/Users/alice/.config/piulink/host-key.pem",
            "/Users/alice/Library/Keychains/login.keychain-db",
            "/Library/Keychains/System.keychain",
            "/Users/alice/Library/Application Support/Google/Chrome/Default/Cookies",
            "/Users/alice/Library/Application Support/Google/Chrome/Default/Login Data",
            "/Users/alice/Library/Application Support/PiuLinkHost/host-key.pem",
            "/Users/alice/Library/Application Support/PiuLinkHost/device-access.json",
            "/Users/alice/Library/Application Support/PiuLinkHost/file-transfer-peers.json",
            "/Users/alice/Downloads/host-tls-key.pem",
            "/Users/alice/Downloads/device-access.json",
            "/Users/alice/Downloads/Cookies",
            "/Users/alice/Downloads/Login Data",
            "/Users/alice/Downloads/.env",
            "/Users/alice/Downloads/.env.production",
            "/Users/alice/Downloads/server.pem",
            "/Users/alice/Downloads/private.key",
            "/Users/alice/Downloads/id_ed25519",
            "/Users/alice/Downloads/id_rsa",
            "/etc/shadow",
            "/private/etc/sudoers",
        ] {
            assert!(
                is_sensitive_path(Path::new(blocked)),
                "expected sensitive path to be blocked: {blocked}"
            );
        }
        assert!(!is_sensitive_path(Path::new(
            "/Users/alice/Downloads/PiuLink/demo.pdf"
        )));
    }

    #[test]
    fn joint_diagnostics_payload_matches_diagnostics_service_schema() {
        let payload = build_macos_host_joint_diagnostics_payload(
            1_770_000_000,
            "v0.8.7-dev",
            "0123456789abcdef0123",
            "macos-client",
            "0123456789abcdef0123",
            48989,
            false,
            3,
            2,
            &[("host ready".to_owned(), "info")],
        );
        assert_eq!(payload["schema"], 1);
        assert_eq!(payload["platform"], "macos-host");
        assert_eq!(payload["version"], "0.8.7");
        let events = payload["events"].as_array().unwrap();
        assert_eq!(events[0]["code"], "diag.snapshot");
        assert_eq!(events[1]["code"], "host.health");
        assert_eq!(events[2]["code"], "host.log");
    }
}
