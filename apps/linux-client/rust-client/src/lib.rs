//! Pure-Rust PiuLink Linux Client core library (zero Qt).
//!
//! Uses `piulink-client-app` (host registry, WoL, stream prefs, Companion contracts),
//! `piulink-matte-ui` (Matte Glass CSS tokens, SVG icons, i18n catalog),
//! `piulink-client-core`, and `piulink-tunnel`.

use anyhow::{bail, Context, Result};
use piulink_client_app::{
    CompanionInventory, ComputerRecord, ComputerRegistry, PairState, StreamPrefs,
};
use piulink_matte_ui::{
    catalog, icon_svg, piulink_mark_svg, resolve_language, supported_languages, IconKind,
    PIULINK_THEME_CSS, REQUIRED_CSS_TOKENS,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DEFAULT_COMPANION_PORT: u16 = 48011;
pub const MARKER_FINGERPRINT: u8 = 0x02;
pub const MARKER_DISPLAY_INVENTORY: u8 = 0x03;

#[derive(Debug, Clone)]
pub struct ClientPaths {
    pub data_dir: PathBuf,
}

impl ClientPaths {
    pub fn resolve(override_dir: Option<PathBuf>) -> Self {
        if let Some(dir) = override_dir {
            return Self { data_dir: dir };
        }
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        Self {
            data_dir: base.join("piulink-linux-client"),
        }
    }

    pub fn registry_file(&self) -> PathBuf {
        self.data_dir.join("hosts.json")
    }

    pub fn prefs_file(&self) -> PathBuf {
        self.data_dir.join("stream-prefs.json")
    }
}

pub fn load_registry(paths: &ClientPaths) -> Result<ComputerRegistry> {
    let file = paths.registry_file();
    if !file.exists() {
        return Ok(ComputerRegistry::new());
    }
    ComputerRegistry::load_from_file(&file)
}

pub fn save_registry(paths: &ClientPaths, reg: &ComputerRegistry) -> Result<()> {
    fs::create_dir_all(&paths.data_dir)?;
    reg.save_to_file(&paths.registry_file())
}

pub fn load_prefs(paths: &ClientPaths) -> Result<StreamPrefs> {
    let file = paths.prefs_file();
    if !file.exists() {
        return Ok(StreamPrefs::default());
    }
    StreamPrefs::load_from_file(&file)
}

pub fn save_prefs(paths: &ClientPaths, prefs: &StreamPrefs) -> Result<()> {
    prefs.validate()?;
    fs::create_dir_all(&paths.data_dir)?;
    prefs.save_to_file(&paths.prefs_file())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionProbeResult {
    pub host: String,
    pub port: u16,
    pub fingerprint: String,
}

fn connect_with_timeout(host: &str, port: u16, timeout: Duration) -> Result<TcpStream> {
    let trimmed = host.trim();
    let unbracketed = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    let addrs: Vec<_> = (unbracketed, port)
        .to_socket_addrs()
        .with_context(|| format!("resolve Companion address {host}:{port}"))?
        .collect();
    if addrs.is_empty() {
        bail!("no socket addresses resolved for Companion at {host}:{port}");
    }
    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => return Ok(stream),
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err
        .map(anyhow::Error::from)
        .unwrap_or_else(|| anyhow::anyhow!("failed to connect to Companion at {host}:{port}")))
        .with_context(|| format!("connect to Companion at {host}:{port}"))
}

/// Connects to a PiuLink Host Companion server via TCP Marker `0x02` and reads
/// its 64-byte uppercase ASCII SHA-256 fingerprint.
pub fn probe_companion_fingerprint(
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<CompanionProbeResult> {
    let mut stream = connect_with_timeout(host, port, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream.write_all(&[MARKER_FINGERPRINT])?;
    stream.flush()?;

    let mut buf = [0u8; 64];
    stream
        .read_exact(&mut buf)
        .context("read 64-byte Companion host fingerprint")?;
    let fp = String::from_utf8(buf.to_vec()).context("fingerprint is not valid UTF-8")?;
    if fp.len() != 64 || !fp.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("invalid Companion fingerprint returned: {fp}");
    }
    Ok(CompanionProbeResult {
        host: host.to_string(),
        port,
        fingerprint: fp,
    })
}

/// Connects to a PiuLink Host Companion server via TCP Marker `0x03` and decodes
/// the 4-byte big-endian length-prefixed `CompanionInventory` JSON.
pub fn fetch_companion_displays(
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<CompanionInventory> {
    let mut stream = connect_with_timeout(host, port, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream.write_all(&[MARKER_DISPLAY_INVENTORY])?;
    stream.flush()?;

    let mut len_buf = [0u8; 4];
    stream
        .read_exact(&mut len_buf)
        .context("read Companion inventory length prefix")?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > 1024 * 1024 {
        bail!("unexpected Companion inventory payload size: {len}");
    }
    let mut body = vec![0u8; len];
    stream
        .read_exact(&mut body)
        .context("read Companion inventory payload")?;
    let raw = String::from_utf8(body).context("Companion inventory is not valid UTF-8")?;
    CompanionInventory::from_json(&raw)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiBundleManifest {
    pub output_dir: PathBuf,
    pub language: String,
    pub theme: String,
    pub files: Vec<String>,
    pub css_token_count: usize,
    pub language_count: usize,
}

/// Writes the shared Matte Glass HTML/CSS/i18n/SVG UI bundle into `output_dir`.
pub fn export_ui_bundle(
    output_dir: &Path,
    language_tag: &str,
    theme: &str,
) -> Result<UiBundleManifest> {
    let resolved_lang = resolve_language(language_tag);
    let theme_mode = if theme.eq_ignore_ascii_case("dark") {
        "dark"
    } else {
        "light"
    };

    fs::create_dir_all(output_dir.join("icons"))
        .with_context(|| format!("create UI bundle dir {}", output_dir.display()))?;

    // 1. theme.css
    fs::write(output_dir.join("theme.css"), PIULINK_THEME_CSS)?;

    // 2. i18n.json
    let i18n_json = serde_json::to_string_pretty(&serde_json::json!({
        "selected": resolved_lang,
        "catalog": catalog(),
    }))?;
    fs::write(output_dir.join("i18n.json"), i18n_json)?;

    // 3. SVG mark & key icons
    let mark_svg = piulink_mark_svg(32, "piulink-mark");
    fs::write(output_dir.join("icons").join("piulink-mark.svg"), &mark_svg)?;
    fs::write(
        output_dir.join("icons").join("monitor.svg"),
        icon_svg(IconKind::Monitor, 20, "p-icon", false),
    )?;
    fs::write(
        output_dir.join("icons").join("settings.svg"),
        icon_svg(IconKind::Settings2, 20, "p-icon", false),
    )?;
    fs::write(
        output_dir.join("icons").join("power.svg"),
        icon_svg(IconKind::Power, 20, "p-icon", false),
    )?;

    // 4. index.html
    let auth_connect_label = if resolved_lang.code.starts_with("zh") {
        "授权并连接"
    } else {
        "Authorize &amp; Connect"
    };
    let html = format!(
        r#"<!doctype html>
<html lang="{lang}" data-theme="{theme_mode}">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>PiuLink Linux Client</title>
  <link rel="stylesheet" href="./theme.css" />
</head>
<body>
  <main id="piulink-demo" data-theme="{theme_mode}">
    <header style="display:flex;align-items:center;gap:12px;padding:18px 24px;">
      {mark_svg}
      <strong>PiuLink Linux Client (Pure Rust · Matte Glass)</strong>
      <span style="margin-left:auto;opacity:0.75;">{lang_name} ({lang})</span>
    </header>
    <section id="first-time-access" style="padding:0 24px 24px;">
      <button type="button" data-act="authorize-and-connect" class="p-btn p-primary">{auth_connect_label}</button>
      <p id="piulink-auth-status" role="status" aria-live="polite" style="margin-top:12px;opacity:0.8;"></p>
    </section>
  </main>
  <script>
    (function () {{
      var btn = document.querySelector('[data-act="authorize-and-connect"]');
      var status = document.getElementById('piulink-auth-status');
      if (!btn) return;
      btn.addEventListener('click', function () {{
        var payload = {{ type: 'authorize-and-connect' }};
        window.dispatchEvent(new CustomEvent('piulink:authorize-and-connect', {{ detail: payload }}));
        if (window.ipc && typeof window.ipc.postMessage === 'function') {{
          window.ipc.postMessage(JSON.stringify(payload));
        }}
        if (status) {{
          status.textContent = document.documentElement.lang.indexOf('zh') === 0
            ? '正在请求设备授权并连接…'
            : 'Requesting device authorization and connection…';
        }}
      }});
    }})();
  </script>
</body>
</html>
"#,
        lang = resolved_lang.code,
        lang_name = resolved_lang.name,
        theme_mode = theme_mode,
        mark_svg = mark_svg,
        auth_connect_label = auth_connect_label,
    );
    fs::write(output_dir.join("index.html"), html)?;

    Ok(UiBundleManifest {
        output_dir: output_dir.to_path_buf(),
        language: resolved_lang.code.clone(),
        theme: theme_mode.to_string(),
        files: vec![
            "index.html".to_string(),
            "theme.css".to_string(),
            "i18n.json".to_string(),
            "icons/piulink-mark.svg".to_string(),
            "icons/monitor.svg".to_string(),
            "icons/settings.svg".to_string(),
            "icons/power.svg".to_string(),
        ],
        css_token_count: REQUIRED_CSS_TOKENS.len(),
        language_count: supported_languages().len(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientDiagnostics {
    pub version: String,
    pub platform: String,
    pub display_session: String,
    pub data_dir: PathBuf,
    pub saved_hosts: usize,
    pub prefs_valid: bool,
    pub supported_languages: usize,
    pub matte_ui_css_bytes: usize,
}

pub fn run_diagnostics(paths: &ClientPaths) -> Result<ClientDiagnostics> {
    let reg = load_registry(paths)?;
    let prefs = load_prefs(paths)?;
    let display_session = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        "wayland".to_string()
    } else if std::env::var_os("DISPLAY").is_some() {
        "x11".to_string()
    } else {
        "headless".to_string()
    };

    Ok(ClientDiagnostics {
        version: env!("CARGO_PKG_VERSION").to_string(),
        platform: "linux".to_string(),
        display_session,
        data_dir: paths.data_dir.clone(),
        saved_hosts: reg.len(),
        prefs_valid: prefs.validate().is_ok(),
        supported_languages: supported_languages().len(),
        matte_ui_css_bytes: PIULINK_THEME_CSS.len(),
    })
}

pub fn save_host_record(
    paths: &ClientPaths,
    uuid: &str,
    name: &str,
    address: &str,
    port: Option<u16>,
    mac: Option<String>,
) -> Result<ComputerRecord> {
    let mut reg = load_registry(paths)?;
    let mut rec = ComputerRecord::new(uuid, name, address);
    if let Some(p) = port {
        rec.http_port = p;
        rec.https_port = p.saturating_sub(5);
    }
    rec.mac_address = mac;
    reg.upsert(rec.clone())?;
    save_registry(paths, &reg)?;
    Ok(rec)
}

/// Primary action available for a saved host based on its device access authorization state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostPrimaryAction {
    /// Host requires first-time device authorization before app-list fetch can succeed.
    AuthorizeAndConnect,
    /// Host is already authorized; app-list fetch and direct launch are unlocked.
    FetchAppsOrConnect,
}

/// Determines whether a saved host should present the explicit "Authorize & Connect" flow
/// before attempting to fetch its remote app list.
pub fn host_primary_action(record: &ComputerRecord) -> HostPrimaryAction {
    match record.pair_state {
        PairState::Paired => HostPrimaryAction::FetchAppsOrConnect,
        PairState::NotPaired => HostPrimaryAction::AuthorizeAndConnect,
    }
}

/// Guards app-list refresh so an unauthorized host directs the user to the explicit
/// "Authorize & Connect" entry rather than deadlocking on an unauthorized app-list fetch.
pub fn guard_app_list_fetch(record: &ComputerRecord) -> Result<()> {
    if host_primary_action(record) == HostPrimaryAction::AuthorizeAndConnect {
        bail!(
            "host '{}' ({}) requires device authorization first; run Authorize & Connect before fetching the app list",
            record.name,
            record.uuid
        );
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthorizeConnectResult {
    pub uuid: String,
    pub name: String,
    pub host: String,
    pub companion_port: u16,
    pub fingerprint: String,
    pub pair_state: PairState,
    pub ready_for_app_list: bool,
    pub action: HostPrimaryAction,
}

/// Explicit first-time "Authorize & Connect" entry for a saved host:
/// verifies host reachability and identity via Companion fingerprint probe without requiring
/// a prior app-list fetch, marks the host authorized (`PairState::Paired`), and persists it.
pub fn authorize_and_connect_host(
    paths: &ClientPaths,
    uuid: &str,
    companion_port: u16,
    timeout: Duration,
) -> Result<AuthorizeConnectResult> {
    let mut reg = load_registry(paths)?;
    let mut record = reg
        .get_by_uuid(uuid)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("saved host '{uuid}' not found"))?;
    let host = record
        .preferred_address()
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("saved host '{uuid}' has no reachable address"))?;
    let probe = probe_companion_fingerprint(&host, companion_port, timeout)?;
    record.pair_state = PairState::Paired;
    reg.upsert(record.clone())?;
    save_registry(paths, &reg)?;
    Ok(AuthorizeConnectResult {
        uuid: record.uuid.clone(),
        name: record.name.clone(),
        host,
        companion_port,
        fingerprint: probe.fingerprint,
        pair_state: record.pair_state,
        ready_for_app_list: true,
        action: host_primary_action(&record),
    })
}

pub const OFFICIAL_RENDEZVOUS_BASE: &str = "https://atipiu.org:8443/piulink/";

/// Returns `true` if `ip` is in the Clash / Mihomo / Surge TUN fake-IP range `198.18.0.0/15`.
pub fn is_clash_fake_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let b = v4.octets();
            b[0] == 198 && (b[1] == 18 || b[1] == 19)
        }
        std::net::IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .is_some_and(|v4| is_clash_fake_ip(std::net::IpAddr::V4(v4))),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedHostInvite {
    pub service_base: String,
    pub room: String,
    pub host_id: String,
    #[serde(default)]
    pub host_key: Option<String>,
    #[serde(default)]
    pub access_secret: Option<String>,
    #[serde(default)]
    pub local_hints: Vec<String>,
}

/// Parses a PiuLink Host invite link (`https://<authority>/piulink/join#<room>.<hostId>[.<hostKey>.<accessSecret>.<localHints>]`)
/// matching `packages/rendezvous/HostInvite.cs:Parse`, and filters out Clash/TUN `198.18.0.0/15` hints.
pub fn parse_invite_link(input: &str) -> Result<ParsedHostInvite> {
    let trimmed = input.trim();
    let Some(marker) = trimmed.find("/piulink/join#") else {
        bail!("invalid PiuLink invite link: missing /piulink/join#");
    };
    let authority_part = &trimmed[..marker];
    if !authority_part.starts_with("https://")
        || authority_part["https://".len()..].is_empty()
        || authority_part["https://".len()..].contains('/')
        || authority_part.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '?' | '#' | '\\' | '@'))
    {
        bail!("invalid invite service authority: {authority_part}");
    }
    let service_base = format!("{authority_part}/piulink/");
    let fragment = &trimmed[marker + "/piulink/join#".len()..];
    let parts: Vec<&str> = fragment.splitn(5, '.').collect();
    if parts.len() != 2 && parts.len() != 5 {
        bail!("invalid PiuLink invite fragment structure");
    }
    let room = parts[0];
    let host_id = parts[1];
    if room.len() != 64 || !room.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        bail!("invalid invite room hash");
    }
    if host_id.len() != 36
        || host_id.as_bytes().get(8) != Some(&b'-')
        || host_id.as_bytes().get(13) != Some(&b'-')
        || host_id.as_bytes().get(18) != Some(&b'-')
        || host_id.as_bytes().get(23) != Some(&b'-')
    {
        bail!("invalid invite hostId UUID");
    }

    if parts.len() == 2 {
        return Ok(ParsedHostInvite {
            service_base,
            room: room.to_string(),
            host_id: host_id.to_string(),
            host_key: None,
            access_secret: None,
            local_hints: Vec::new(),
        });
    }

    let host_key = parts[2];
    let access_secret = parts[3];
    if host_key.len() != 64
        || !host_key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F'))
        || access_secret.len() != 64
        || !access_secret.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F'))
    {
        bail!("invalid invite hostKey or accessSecret");
    }
    let raw_hints = parts[4];
    if raw_hints.len() > 192 {
        bail!("invite local hints exceed maximum length");
    }
    let mut local_hints = Vec::new();
    if !raw_hints.is_empty() {
        for hint in raw_hints.split('~').take(4) {
            let ip_text = if let Some(rest) = hint.strip_prefix('[') {
                rest.split(']').next().unwrap_or("")
            } else {
                hint.split(':').next().unwrap_or(hint)
            };
            if let Ok(ip) = ip_text.parse::<std::net::IpAddr>() {
                if !is_clash_fake_ip(ip) {
                    local_hints.push(hint.to_string());
                }
            }
        }
    }

    Ok(ParsedHostInvite {
        service_base,
        room: room.to_string(),
        host_id: host_id.to_string(),
        host_key: Some(host_key.to_string()),
        access_secret: Some(access_secret.to_string()),
        local_hints,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;
    use uuid::Uuid;

    fn test_paths(tag: &str) -> ClientPaths {
        let dir = std::env::temp_dir().join(format!(
            "piulink-linux-client-unit-{tag}-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        ClientPaths::resolve(Some(dir))
    }

    #[test]
    fn first_time_host_requires_authorize_and_connect_before_app_list_fetch() {
        let paths = test_paths("auth-connect");
        let saved = save_host_record(
            &paths,
            "brand-new-host",
            "Fresh-Workstation",
            "127.0.0.1",
            None,
            None,
        )
        .unwrap();

        assert_eq!(host_primary_action(&saved), HostPrimaryAction::AuthorizeAndConnect);
        let err = guard_app_list_fetch(&saved).unwrap_err();
        assert!(
            err.to_string().contains("Authorize & Connect"),
            "unexpected guard error: {err}"
        );

        let expected_fp = "CD".repeat(32);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let fp_clone = expected_fp.clone();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut marker = [0u8; 1];
            stream.read_exact(&mut marker).unwrap();
            assert_eq!(marker[0], MARKER_FINGERPRINT);
            stream.write_all(fp_clone.as_bytes()).unwrap();
            stream.flush().unwrap();
        });

        let result = authorize_and_connect_host(
            &paths,
            "brand-new-host",
            port,
            Duration::from_secs(3),
        )
        .unwrap();
        server.join().unwrap();

        assert_eq!(result.fingerprint, expected_fp);
        assert_eq!(result.pair_state, PairState::Paired);
        assert!(result.ready_for_app_list);
        assert_eq!(result.action, HostPrimaryAction::FetchAppsOrConnect);

        let reloaded = load_registry(&paths)
            .unwrap()
            .get_by_uuid("brand-new-host")
            .cloned()
            .unwrap();
        assert_eq!(host_primary_action(&reloaded), HostPrimaryAction::FetchAppsOrConnect);
        assert!(guard_app_list_fetch(&reloaded).is_ok());

        let _ = fs::remove_dir_all(&paths.data_dir);
    }

    #[test]
    fn exported_ui_bundle_exposes_authorize_and_connect_action() {
        let paths = test_paths("ui-auth-btn");
        export_ui_bundle(&paths.data_dir, "en-US", "light").unwrap();
        let html = fs::read_to_string(paths.data_dir.join("index.html")).unwrap();
        assert!(html.contains(r#"data-act="authorize-and-connect""#));
        assert!(html.contains("Authorize &amp; Connect"));
        assert!(html.contains("piulink:authorize-and-connect"));
        let _ = fs::remove_dir_all(&paths.data_dir);
    }

    #[test]
    fn parse_invite_link_decodes_official_and_filters_clash_fake_ip_hints() {
        let room = "a".repeat(64);
        let host_id = "11111111-2222-3333-4444-555555555555";
        let host_key = "B".repeat(64);
        let secret = "C".repeat(64);
        let link = format!(
            "{OFFICIAL_RENDEZVOUS_BASE}join#{room}.{host_id}.{host_key}.{secret}.198.18.0.1~192.168.1.50:49100"
        );
        let parsed = parse_invite_link(&link).unwrap();
        assert_eq!(parsed.service_base, OFFICIAL_RENDEZVOUS_BASE);
        assert_eq!(parsed.room, room);
        assert_eq!(parsed.host_id, host_id);
        assert_eq!(parsed.local_hints, vec!["192.168.1.50:49100".to_string()]);
        assert!(is_clash_fake_ip("198.18.0.1".parse().unwrap()));
        assert!(is_clash_fake_ip("198.19.10.2".parse().unwrap()));
        assert!(!is_clash_fake_ip("192.168.1.50".parse().unwrap()));
    }
}
