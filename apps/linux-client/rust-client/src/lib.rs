//! Pure-Rust PiuLink Linux Integrated Suite Client (GUI + CLI, zero Qt / zero pkg-config).
//!
//! Combines `piulink-client-app`, `piulink-client-core`, `piulink-matte-ui`,
//! a pure-Rust `dlopen` GTK3+WebKit2GTK 4.1 desktop window host, and unified
//! Local Host (`piulink-linux-host`) + multi-window Player (`piulink-linux-player`) control.

pub mod cli;
pub mod clipboard;
pub mod companion;
pub mod device_access;
pub mod discovery;
pub mod files;
pub mod gamestream;
pub mod gtk_webview;
pub mod invite;
pub mod ipc_server;
pub mod remembered_passwords;
pub mod local_host;
pub mod mcp;
pub mod p2p_tunnel;
pub mod player;
pub mod ssh;
pub mod ui_assets;

pub use companion::{
    fetch_companion_displays, probe_companion_fingerprint, CompanionProbeResult,
    DEFAULT_COMPANION_PORT, MARKER_DISPLAY_INVENTORY, MARKER_FINGERPRINT,
};
pub use invite::{
    best_local_hint, build_candidate_servers, default_rendezvous_servers, is_clash_fake_ip,
    normalize_rendezvous_servers_list, normalize_rendezvous_servers_text, parse_invite_link,
    ParsedHostInvite, DEFAULT_RENDEZVOUS_SERVERS, OFFICIAL_RENDEZVOUS_BASE,
};
pub use ui_assets::{app_stylesheet, export_ui_bundle, render_app_html, UiBundleManifest};

use anyhow::{bail, Result};
use piulink_client_app::key_mapping::{
    format_spec, parse_spec, resolve_effective_rules, KeyMapPreset, KeyMappingRule,
};
use piulink_client_app::{ComputerRecord, ComputerRegistry, PairState, StreamPrefs};
use piulink_matte_ui::supported_languages;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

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

    pub fn ui_prefs_file(&self) -> PathBuf {
        self.data_dir.join("ui-prefs.json")
    }

    pub fn ssh_file(&self) -> PathBuf {
        self.data_dir.join("ssh-profiles.json")
    }

    pub fn files_file(&self) -> PathBuf {
        self.data_dir.join("file-transfers.json")
    }

    pub fn identity_dir(&self) -> PathBuf {
        self.data_dir.join("identity")
    }

    pub fn host_onboarding_file(&self) -> PathBuf {
        self.data_dir.join("host-onboarding.json")
    }

    pub fn shortcuts_file(&self) -> PathBuf {
        self.data_dir.join("custom-shortcuts.json")
    }

    pub fn ssh_known_hosts_file(&self) -> PathBuf {
        self.data_dir.join("ssh_known_hosts")
    }

    pub fn host_invites_file(&self) -> PathBuf {
        self.data_dir.join("host-invites.json")
    }
}

pub fn load_host_invites(paths: &ClientPaths) -> invite::HostInviteStore {
    invite::HostInviteStore::load(&paths.host_invites_file())
}

static HOST_INVITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn save_host_invite_url(paths: &ClientPaths, host_uuid: &str, invite_url: &str) -> Result<()> {
    fs::create_dir_all(&paths.data_dir)?;
    let _guard = HOST_INVITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load_host_invites(paths);
    store.put(host_uuid, invite_url);
    store.save(&paths.host_invites_file())
}

pub fn remove_host_invite_url(paths: &ClientPaths, host_uuid: &str) {
    let file = paths.host_invites_file();
    if !file.exists() {
        return;
    }
    let _guard = HOST_INVITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load_host_invites(paths);
    if store.remove(host_uuid) {
        let _ = store.save(&file);
    }
}

/// Resolves a saved host record by exact UUID, address (`host[:port]` or `[ipv6]:port`), or name.
/// When `prefer_paired` is `true` and multiple records share the same IP/address, prefers records
/// that are `PairState::Paired` with a valid pinned TLS certificate over unpaired duplicate entries.
pub fn find_host_record<'a>(
    reg: &'a ComputerRegistry,
    query: &str,
    prefer_paired: bool,
) -> Option<&'a ComputerRecord> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(exact) = reg.get_by_uuid(trimmed) {
        return Some(exact);
    }

    let (bare_host, opt_port) = companion::parse_host_and_optional_port(trimmed)
        .unwrap_or_else(|_| (trimmed.to_string(), None));

    let rank = |rec: &ComputerRecord, idx: usize| -> (u8, bool, u64, std::cmp::Reverse<usize>) {
        let pair_tier = if prefer_paired {
            let has_pin = require_pinned_host_fp(rec).is_ok();
            match (rec.pair_state, has_pin) {
                (PairState::Paired, true) => 3,
                (_, true) => 2,
                (PairState::Paired, false) => 1,
                _ => 0,
            }
        } else {
            0
        };
        let port_match = opt_port.is_some_and(|p| {
            rec.http_port == p || rec.https_port == p || rec.companion_port == Some(p)
        });
        (pair_tier, port_match, rec.last_seen_epoch_ms, std::cmp::Reverse(idx))
    };

    let by_addr = reg
        .list()
        .iter()
        .enumerate()
        .filter(|(_, rec)| rec.matches_address(trimmed) || rec.matches_address(&bare_host))
        .max_by_key(|(idx, rec)| rank(rec, *idx))
        .map(|(_, rec)| rec);
    if by_addr.is_some() {
        return by_addr;
    }

    reg.list()
        .iter()
        .enumerate()
        .filter(|(_, rec)| rec.name.trim().eq_ignore_ascii_case(trimmed))
        .max_by_key(|(idx, rec)| rank(rec, *idx))
        .map(|(_, rec)| rec)
}

/// Rewrites an RTSP session URL (e.g. `rtsp://10.88.77.66:49010/stream`) to route through a P2P
/// tunnel's local loopback forwarder address and mapped local TCP port.
pub fn rewrite_rtsp_url_for_tunnel(
    rtsp_url: &str,
    tunnel_host: &str,
    map_tcp_port: impl Fn(u16) -> u16,
) -> String {
    let trimmed = rtsp_url.trim();
    let Some(after_scheme) = trimmed.strip_prefix("rtsp://") else {
        let mapped = map_tcp_port(49010);
        return format!("rtsp://{}", companion::format_host_port(tunnel_host, mapped));
    };
    let (authority, path_suffix) = match after_scheme.find(['/', '?']) {
        Some(idx) => (&after_scheme[..idx], &after_scheme[idx..]),
        None => (after_scheme, ""),
    };
    let orig_port = companion::parse_host_and_optional_port(authority)
        .ok()
        .and_then(|(_, p)| p)
        .unwrap_or(48010);
    let mapped_port = map_tcp_port(orig_port);
    format!(
        "rtsp://{}{path_suffix}",
        companion::format_host_port(tunnel_host, mapped_port)
    )
}

/// Extracts the locally persisted SHA-256 certificate fingerprint pin for a paired host.
/// Fails closed if the host record has no pinned certificate PEM.
pub fn require_pinned_host_fp(record: &ComputerRecord) -> Result<[u8; 32]> {
    let Some(pem) = record.server_cert_pem.as_deref() else {
        bail!(
            "host '{}' ({}) has no pinned TLS certificate; run Authorize & Connect first",
            record.name,
            record.uuid
        );
    };
    gamestream::cert_pem_spki_fingerprint_bytes(pem)
        .or_else(|| gamestream::cert_pem_fingerprint_bytes(pem))
        .ok_or_else(|| {
        anyhow::anyhow!(
            "host '{}' ({}) has invalid pinned TLS certificate PEM; re-run Authorize & Connect",
            record.name,
            record.uuid
        )
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomShortcut {
    pub id: String,
    pub label: String,
    pub vk: u16,
    pub modifiers: u8,
    #[serde(default)]
    pub key_name: String,
}

pub fn load_custom_shortcuts(paths: &ClientPaths) -> Result<Vec<CustomShortcut>> {
    let file = paths.shortcuts_file();
    let raw = match fs::read_to_string(&file) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => bail!(
            "failed to read custom shortcuts file {}: {e}",
            file.display()
        ),
    };
    serde_json::from_str::<Vec<CustomShortcut>>(&raw).map_err(|e| {
        anyhow::anyhow!(
            "failed to parse custom shortcuts file {}: {e}",
            file.display()
        )
    })
}

pub fn save_custom_shortcuts(paths: &ClientPaths, shortcuts: &[CustomShortcut]) -> Result<()> {
    fs::create_dir_all(&paths.data_dir)?;
    let json = serde_json::to_string_pretty(shortcuts)?;
    piulink_client_app::write_file_atomic(&paths.shortcuts_file(), json.as_bytes())?;
    Ok(())
}

/// Evaluates whether this Linux Host launch is a genuine first-time installation.
/// Existing installations upgrading to this version are silently marked completed and skipped.
pub fn evaluate_host_onboarding_first_install(paths: &ClientPaths) -> bool {
    let file = paths.host_onboarding_file();
    if let Ok(raw) = fs::read_to_string(&file) {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(done) = val.get("completed").and_then(|v| v.as_bool()) {
                return !done;
            }
        }
    }

    let mut has_prior_state = paths.registry_file().exists()
        || paths.prefs_file().exists()
        || paths.ui_prefs_file().exists()
        || paths.ssh_file().exists()
        || paths.files_file().exists();

    if !has_prior_state {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            if home.join(".config/piulink-host/host.conf").exists()
                || home.join(".local/share/piulink/logs/host.log").exists()
            {
                has_prior_state = true;
            }
        }
    }

    if has_prior_state {
        let _ = write_host_onboarding_completed(paths, true);
        false
    } else {
        let _ = write_host_onboarding_completed(paths, false);
        true
    }
}

pub fn write_host_onboarding_completed(paths: &ClientPaths, completed: bool) -> Result<()> {
    fs::create_dir_all(&paths.data_dir)?;
    let payload = serde_json::json!({ "completed": completed });
    let body = serde_json::to_string_pretty(&payload)? + "\n";
    piulink_client_app::write_file_atomic(&paths.host_onboarding_file(), body.as_bytes())?;
    Ok(())
}

/// Resolves the persistent client log path (`~/.local/share/piulink/logs/client.log`).
pub fn resolve_client_log_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".local").join("share"))
        })?;
    Some(base.join("piulink").join("logs").join("client.log"))
}

const CLIENT_LOG_MAX_BYTES: u64 = 4 * 1024 * 1024;
static CLIENT_LOG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Appends a timestamped log line to `~/.local/share/piulink/logs/client.log` with rotation.
pub fn append_client_log(line: &str) {
    let Some(path) = resolve_client_log_path() else {
        return;
    };
    let _guard = CLIENT_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() >= CLIENT_LOG_MAX_BYTES {
            let backup = path.with_file_name("client.log.1");
            let _ = fs::remove_file(&backup);
            let _ = fs::rename(&path, &backup);
        }
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let dur = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let _ = writeln!(f, "[{}.{:06}] {line}", dur.as_secs(), dur.subsec_micros());
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostKeyMapPref {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_map_preset: Option<KeyMapPreset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_mappings: Option<Vec<KeyMappingRule>>,
}

fn default_cursor_scale_percent() -> u16 {
    100
}

pub fn clamp_cursor_scale_percent(value: u16) -> u16 {
    value.clamp(1, 200)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiPrefs {
    pub language: String,
    pub theme: String,
    #[serde(default = "crate::invite::default_rendezvous_servers")]
    pub rendezvous_servers: Vec<String>,
    #[serde(default = "default_true")]
    pub smart_super_screen: bool,
    #[serde(default)]
    pub privacy_screen: bool,
    #[serde(default)]
    pub lock_on_disconnect: bool,
    #[serde(default = "default_true")]
    pub capture_system_keys: bool,
    #[serde(default)]
    pub sync_clipboard: bool,
    #[serde(default = "default_cursor_scale_percent")]
    pub cursor_scale_percent: u16,
    #[serde(default)]
    pub key_map_preset: KeyMapPreset,
    #[serde(default)]
    pub key_mappings: Vec<KeyMappingRule>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub host_key_maps: BTreeMap<String, HostKeyMapPref>,
}

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            language: "zh-CN".to_string(),
            theme: "light".to_string(),
            rendezvous_servers: crate::invite::default_rendezvous_servers(),
            smart_super_screen: true,
            privacy_screen: false,
            lock_on_disconnect: false,
            capture_system_keys: true,
            sync_clipboard: false,
            cursor_scale_percent: default_cursor_scale_percent(),
            key_map_preset: KeyMapPreset::None,
            key_mappings: Vec::new(),
            host_key_maps: BTreeMap::new(),
        }
    }
}

/// Best-effort heuristic to detect whether a remote host is macOS for `KeyMapPreset::AutoCrossOs`.
pub fn infer_remote_is_macos(host_name: &str, app_version: Option<&str>) -> bool {
    let name_lc = host_name.to_ascii_lowercase();
    if name_lc.contains("macos")
        || name_lc.contains("darwin")
        || name_lc.contains("macbook")
        || name_lc.contains("imac")
        || name_lc.contains("mac mini")
        || name_lc.contains("mac-mini")
        || name_lc.contains("mac studio")
        || name_lc.contains("mac pro")
    {
        return true;
    }
    if let Some(ver) = app_version {
        let ver_lc = ver.to_ascii_lowercase();
        if ver_lc.contains("macos") || ver_lc.contains("darwin") {
            return true;
        }
    }
    false
}

/// Resolves the effective `--key-map <spec>` string from CLI overrides, per-host prefs, and global `UiPrefs`.
pub fn resolve_effective_key_map_spec(
    ui_prefs: &UiPrefs,
    host_uuid: Option<&str>,
    remote_is_macos: bool,
    cli_preset: Option<KeyMapPreset>,
    cli_key_map: Option<&str>,
) -> Option<String> {
    let host_pref = host_uuid
        .map(|u| u.trim().to_ascii_lowercase())
        .filter(|u| !u.is_empty())
        .and_then(|key| {
            ui_prefs.host_key_maps.get(&key).or_else(|| {
                ui_prefs
                    .host_key_maps
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(&key))
                    .map(|(_, v)| v)
            })
        });

    let preset = cli_preset
        .or_else(|| host_pref.and_then(|h| h.key_map_preset))
        .unwrap_or(ui_prefs.key_map_preset);

    let custom_rules: Vec<KeyMappingRule> = if let Some(raw_spec) = cli_key_map {
        parse_spec(raw_spec)
    } else if let Some(rules) = host_pref.and_then(|h| h.key_mappings.as_ref()) {
        rules.clone()
    } else {
        ui_prefs.key_mappings.clone()
    };

    let effective = resolve_effective_rules(preset, remote_is_macos, &custom_rules);
    let spec = format_spec(&effective);
    if spec.is_empty() {
        None
    } else {
        Some(spec)
    }
}

pub fn load_ui_prefs(paths: &ClientPaths) -> UiPrefs {
    let file = paths.ui_prefs_file();
    let mut prefs: UiPrefs = fs::read_to_string(&file)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    prefs.rendezvous_servers = crate::invite::normalize_rendezvous_servers_list(&prefs.rendezvous_servers);
    prefs.cursor_scale_percent = clamp_cursor_scale_percent(prefs.cursor_scale_percent);
    prefs
}

pub fn save_ui_prefs(paths: &ClientPaths, prefs: &UiPrefs) -> Result<()> {
    let mut normalized = prefs.clone();
    normalized.rendezvous_servers =
        crate::invite::normalize_rendezvous_servers_list(&normalized.rendezvous_servers);
    normalized.cursor_scale_percent = clamp_cursor_scale_percent(normalized.cursor_scale_percent);
    fs::create_dir_all(&paths.data_dir)?;
    let json = serde_json::to_string_pretty(&normalized)?;
    piulink_client_app::write_file_atomic(&paths.ui_prefs_file(), json.as_bytes())?;
    Ok(())
}

pub fn load_rendezvous_servers(paths: &ClientPaths) -> Vec<String> {
    load_ui_prefs(paths).rendezvous_servers
}

pub fn save_rendezvous_servers(paths: &ClientPaths, servers: Vec<String>) -> Result<Vec<String>> {
    let mut prefs = load_ui_prefs(paths);
    let normalized = crate::invite::normalize_rendezvous_servers_list(&servers);
    prefs.rendezvous_servers = normalized.clone();
    save_ui_prefs(paths, &prefs)?;
    Ok(normalized)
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
    pub webview_runtime: gtk_webview::WebViewRuntimeInfo,
    pub player_binary_found: bool,
    pub local_host_binary_found: bool,
    pub clipboard: clipboard::ClipboardStatus,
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
        matte_ui_css_bytes: ui_assets::base_theme_css_bytes(),
        webview_runtime: gtk_webview::probe_runtime(),
        player_binary_found: player::resolve_linux_player_binary().is_some(),
        local_host_binary_found: local_host::resolve_linux_host_binary().is_some(),
        clipboard: clipboard::detect_clipboard_backend(),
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
    let address = address.trim();
    let (host, inline_port) = if address.is_empty()
        || (address.starts_with("https://") && !address.contains(['#', '?', '@']))
    {
        // Legacy registry entries can contain a rendezvous service URL.
        (address.to_owned(), None)
    } else {
        companion::parse_host_and_optional_port(address)?
    };
    merge_host_record(paths, uuid, name, &host, port.or(inline_port), mac, true)
}

fn merge_host_record(
    paths: &ClientPaths,
    uuid: &str,
    name: &str,
    address: &str,
    port: Option<u16>,
    mac: Option<String>,
    manual: bool,
) -> Result<ComputerRecord> {
    let mut reg = load_registry(paths)?;
    let uuid_trimmed = uuid.trim();
    let addr_trimmed = address.trim();
    let existing = reg.get_by_uuid(uuid_trimmed).cloned().or_else(|| {
        if addr_trimmed.is_empty() {
            return None;
        }
        find_host_record(&reg, addr_trimmed, true).cloned().filter(|prev| {
            let prev_uuid = prev.uuid.trim();
            prev_uuid.is_empty()
                || uuid_trimmed.is_empty()
                || prev_uuid.eq_ignore_ascii_case(uuid_trimmed)
        })
    });

    let rec = if let Some(mut prev) = existing {
        let old_uuid = prev.uuid.clone();
        prev.uuid = uuid_trimmed.to_string();
        if !name.trim().is_empty()
            && (prev.name.trim().is_empty() || !name.starts_with("Host-"))
        {
            prev.name = name.to_string();
        }
        if !addr_trimmed.is_empty() {
            if prev
                .local_address
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            {
                prev.local_address = Some(addr_trimmed.to_string());
            } else if !prev.matches_address(addr_trimmed) {
                prev.remote_address = Some(addr_trimmed.to_string());
            }
            if manual && prev.preferred_address() != Some(addr_trimmed) {
                prev.manual_address = Some(addr_trimmed.to_string());
            }
        }
        if let Some(p) = port {
            prev.http_port = p;
            prev.https_port = p.saturating_sub(5);
        }
        if let Some(m) = mac {
            prev.mac_address = Some(m);
        }
        if !old_uuid.eq_ignore_ascii_case(uuid_trimmed) {
            reg.remove(&old_uuid);
        }
        prev
    } else {
        let mut created = ComputerRecord::new(uuid_trimmed, name, addr_trimmed);
        if addr_trimmed.is_empty() {
            created.local_address = None;
        }
        if let Some(p) = port {
            created.http_port = p;
            created.https_port = p.saturating_sub(5);
        }
        created.mac_address = mac;
        created
    };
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
        PairState::Paired if require_pinned_host_fp(record).is_ok() => {
            HostPrimaryAction::FetchAppsOrConnect
        }
        PairState::Paired | PairState::NotPaired => HostPrimaryAction::AuthorizeAndConnect,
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
    #[serde(default)]
    pub status: String,
    #[serde(skip)]
    pub launch_permit: Option<String>,
}

/// Explicit first-time "Authorize & Connect" entry for a saved host:
/// verifies host reachability and identity via Companion Marker `0x02` fingerprint probe,
/// then executes the Windows/Android-aligned Marker `0x01` (`piulink-device-access-v1`)
/// ECDSA-P256 authorization handshake.
pub fn authorize_and_connect_host(
    paths: &ClientPaths,
    uuid: &str,
    companion_port: u16,
    timeout: Duration,
) -> Result<AuthorizeConnectResult> {
    authorize_and_connect_host_with_options(
        paths,
        uuid,
        companion_port,
        None,
        None,
        true,
        timeout,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn authorize_and_connect_host_with_options(
    paths: &ClientPaths,
    uuid: &str,
    companion_port: u16,
    password: Option<&str>,
    invitation: Option<&str>,
    request_approval: bool,
    timeout: Duration,
) -> Result<AuthorizeConnectResult> {
    authorize_and_connect_host_at_endpoint(
        paths,
        uuid,
        None,
        companion_port,
        None,
        password,
        invitation,
        request_approval,
        timeout,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn authorize_and_connect_host_at_endpoint(
    paths: &ClientPaths,
    uuid: &str,
    connect_host_override: Option<&str>,
    companion_port: u16,
    expected_invite_host_key: Option<&str>,
    password: Option<&str>,
    invitation: Option<&str>,
    request_approval: bool,
    timeout: Duration,
) -> Result<AuthorizeConnectResult> {
    let mut reg = load_registry(paths)?;
    let mut record = find_host_record(&reg, uuid, true)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("saved host '{uuid}' not found"))?;
    let host = connect_host_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| record.preferred_address().map(str::to_owned))
        .ok_or_else(|| anyhow::anyhow!("saved host '{}' has no reachable address", record.uuid))?;
    if local_host::is_self_host_address(&host) {
        anyhow::bail!("不能连接本机作为远程主机。");
    }
    let probe_timeout = timeout.min(Duration::from_secs(8));
    let (pinned_fp_hex, is_existing_pin) = if let Some(pem) = record.server_cert_pem.as_deref() {
        if let Some(fp_bytes) = gamestream::cert_pem_spki_fingerprint_bytes(pem)
            .or_else(|| gamestream::cert_pem_fingerprint_bytes(pem))
        {
            let mut hex = String::with_capacity(64);
            for b in fp_bytes {
                use std::fmt::Write;
                let _ = write!(&mut hex, "{b:02X}");
            }
            (hex, true)
        } else {
            let probe = probe_companion_fingerprint(&host, companion_port, probe_timeout)?;
            (probe.fingerprint, false)
        }
    } else {
        let probe = probe_companion_fingerprint(&host, companion_port, probe_timeout)?;
        if let Some(expected_hk) = expected_invite_host_key
            .map(str::trim)
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            if !probe.fingerprint.eq_ignore_ascii_case(expected_hk) {
                anyhow::bail!(
                    "host Companion fingerprint mismatch against invite hostKey (expected {expected_hk}, got {})",
                    probe.fingerprint
                );
            }
        }
        (probe.fingerprint, false)
    };
    if is_existing_pin {
        append_client_log(&format!(
            "device-access using persisted TLS pin for host={host}:{companion_port}"
        ));
    }

    let configured_servers = load_rendezvous_servers(paths);
    let stored_invite = load_host_invites(paths).get_parsed(&record.uuid);
    let effective_invitation = invite::resolve_invitation_proof_b64(
        invitation,
        stored_invite.as_ref(),
        &configured_servers,
    );

    let identity = gamestream::ClientIdentity::load_or_create(&paths.identity_dir())?;
    let device_key = device_access::DeviceKey::load_or_create(&paths.identity_dir())?;

    let outcome = device_access::exchange_device_access(
        &host,
        companion_port,
        &pinned_fp_hex,
        &identity,
        &device_key,
        password,
        effective_invitation.as_deref(),
        request_approval,
        timeout,
    )?;
    let (authorized, status, launch_permit, peer_cert_pem) = (
        outcome.authorized,
        outcome.status,
        outcome.launch_permit,
        outcome.peer_cert_pem,
    );
    append_client_log(&format!(
        "device-access host={host}:{companion_port} status={status} authorized={authorized}"
    ));

    if authorized {
        record.pair_state = PairState::Paired;
        if let Some(pem) = peer_cert_pem {
            if gamestream::cert_pem_fingerprint_bytes(&pem).is_some() {
                record.server_cert_pem = Some(pem);
            }
        }
        reg.upsert(record.clone())?;
        save_registry(paths, &reg)?;
    }

    Ok(AuthorizeConnectResult {
        uuid: record.uuid.clone(),
        name: record.name.clone(),
        host,
        companion_port,
        fingerprint: pinned_fp_hex,
        pair_state: record.pair_state,
        ready_for_app_list: authorized,
        action: host_primary_action(&record),
        status,
        launch_permit,
    })
}

/// Launches the unified Matte Glass GTK3 + WebKit2GTK 4.1 desktop GUI.
/// In `smoke_mode`, verifies live DOM load + JS<->Rust IPC roundtrip and exits cleanly.
pub fn launch_gui(
    paths: ClientPaths,
    lang: Option<String>,
    theme: Option<String>,
    smoke_mode: bool,
) -> Result<Option<ipc_server::SmokeAck>> {
    launch_gui_with_options(paths, lang, theme, smoke_mode, false)
}

/// Launches the unified Matte Glass GTK3 + WebKit2GTK 4.1 desktop GUI with optional
/// exhaustive interactive button-click verification (`verify_all_buttons`).
pub fn launch_gui_with_options(
    paths: ClientPaths,
    lang: Option<String>,
    theme: Option<String>,
    smoke_mode: bool,
    verify_all_buttons: bool,
) -> Result<Option<ipc_server::SmokeAck>> {
    append_client_log(&format!(
        "launch_gui_with_options smoke={smoke_mode} verify_all_buttons={verify_all_buttons}"
    ));
    let auto_exit = smoke_mode || verify_all_buttons;
    let mut ipc = ipc_server::start_ipc_server_with_options(
        paths,
        lang,
        theme,
        smoke_mode,
        verify_all_buttons,
    )?;
    let smoke_done = Arc::new(AtomicBool::new(false));
    if auto_exit {
        let done_flag = smoke_done.clone();
        ipc.set_on_smoke_ack(move || {
            done_flag.store(true, Ordering::Release);
        });
    }

    let opts = gtk_webview::GuiWindowOptions {
        title: "PiuLink — Linux Integrated Suite".to_string(),
        url: ipc.url.clone(),
        width: 1120,
        height: 740,
        smoke_mode: auto_exit,
        smoke_timeout_ms: if verify_all_buttons { 45_000 } else { 15_000 },
    };

    let probe = gtk_webview::probe_runtime();
    if !probe.gtk_available || !probe.webkit_available {
        bail!(
            "Linux desktop GUI requires GTK3 and WebKit2GTK (gtk={}, webkit={}). Install them with: sudo apt install libgtk-3-0 libwebkit2gtk-4.1-0",
            probe.gtk_available,
            probe.webkit_available
        );
    }

    gtk_webview::run_native_window(&opts, if auto_exit { Some(smoke_done) } else { None })?;

    let ack = ipc.smoke_ack();
    ipc.shutdown();

    if auto_exit {
        let Some(ack) = ack else {
            bail!("GUI verification timed out waiting for WebKit2GTK Matte Glass IPC roundtrip");
        };
        if !ack.ready || !ack.has_auth_button || !ack.has_local_host_panel || ack.tabs < 6 {
            bail!("GUI verification failed: {ack:?}");
        }
        return Ok(Some(ack));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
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

        let err = authorize_and_connect_host(
            &paths,
            "brand-new-host",
            port,
            Duration::from_secs(2),
        )
        .unwrap_err();
        server.join().unwrap();
        assert!(
            !err.to_string().is_empty(),
            "missing Marker 0x01 server must fail instead of silently authorizing"
        );

        let reloaded = load_registry(&paths)
            .unwrap()
            .get_by_uuid("brand-new-host")
            .cloned()
            .unwrap();
        assert_eq!(reloaded.pair_state, PairState::NotPaired);
        assert_eq!(
            host_primary_action(&reloaded),
            HostPrimaryAction::AuthorizeAndConnect
        );
        assert!(guard_app_list_fetch(&reloaded).is_err());

        // Even if pair_state is Marked Paired, missing server_cert_pem must still require pairing.
        let mut missing_cert = reloaded.clone();
        missing_cert.pair_state = PairState::Paired;
        missing_cert.server_cert_pem = None;
        assert_eq!(
            host_primary_action(&missing_cert),
            HostPrimaryAction::AuthorizeAndConnect
        );
        assert!(guard_app_list_fetch(&missing_cert).is_err());

        let _ = fs::remove_dir_all(&paths.data_dir);
    }

    #[test]
    fn exported_ui_bundle_exposes_authorize_and_connect_and_local_host_panel() {
        let paths = test_paths("ui-auth-btn");
        export_ui_bundle(&paths.data_dir, "en-US", "light").unwrap();
        let html = fs::read_to_string(paths.data_dir.join("index.html")).unwrap();
        assert!(html.contains(r#"data-act="authorize-and-connect""#));
        assert!(html.contains("Authorize &amp; Connect"));
        assert!(html.contains("piulink:authorize-and-connect"));
        assert!(html.contains(r#"id="tab-local-host""#));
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

    #[test]
    fn rendezvous_servers_defaults_persistence_and_candidate_dedup() {
        let paths = test_paths("rendezvous-servers");
        let defaults = load_rendezvous_servers(&paths);
        assert_eq!(
            defaults,
            vec![
                "https://47.93.41.226:8443/piulink/".to_string(),
                "https://atipiu.org:8443/piulink/".to_string(),
            ]
        );

        let parsed = normalize_rendezvous_servers_text(
            "https://custom.example.com:8443\nhttps://atipiu.org:8443/piulink/",
        )
        .unwrap();
        let saved = save_rendezvous_servers(&paths, parsed).unwrap();
        assert_eq!(
            saved,
            vec![
                "https://custom.example.com:8443/piulink/".to_string(),
                "https://atipiu.org:8443/piulink/".to_string(),
            ]
        );
        assert_eq!(load_rendezvous_servers(&paths), saved);

        let candidates = build_candidate_servers("https://47.93.41.226:8443/piulink/", &saved);
        assert_eq!(
            candidates,
            vec![
                "https://47.93.41.226:8443/piulink/".to_string(),
                "https://custom.example.com:8443/piulink/".to_string(),
                "https://atipiu.org:8443/piulink/".to_string(),
            ]
        );

        let html = render_app_html("zh-CN", "light", None, false, false);
        assert!(html.contains("rendezvous-servers-input"));
        assert!(html.contains("btn-rendezvous-save"));
        assert!(html.contains("btn-rendezvous-reset"));
        assert!(html.contains("打洞服务器（支持多个，每行一个，并发优先取最快）"));

        let _ = fs::remove_dir_all(&paths.data_dir);
    }

    #[test]
    fn save_host_record_merges_without_clobbering_existing_routes_or_pair_state() {
        let paths = test_paths("merge-host");
        let host_id = "11111111-2222-3333-4444-555555555555";
        let mut rec = save_host_record(&paths, host_id, "MyLinux", "192.168.1.20", None, None).unwrap();
        rec.pair_state = PairState::Paired;
        let mut reg = load_registry(&paths).unwrap();
        reg.upsert(rec).unwrap();
        save_registry(&paths, &reg).unwrap();

        let merged = save_host_record(&paths, host_id, "Host-11111111", "100.64.0.10", None, None).unwrap();
        assert_eq!(merged.uuid, host_id);
        assert_eq!(merged.name, "MyLinux");
        assert_eq!(merged.pair_state, PairState::Paired);
        assert_eq!(merged.local_address.as_deref(), Some("192.168.1.20"));
        assert_eq!(merged.remote_address.as_deref(), Some("100.64.0.10"));
        assert_eq!(merged.preferred_address(), Some("100.64.0.10"));
        let discovered = merge_host_record(
            &paths, host_id, "Host-11111111", "192.168.1.21", None, None, false,
        ).unwrap();
        assert_eq!(discovered.preferred_address(), Some("100.64.0.10"));
        let updated = save_host_record(
            &paths, host_id, "MyLinux", "[::1]:49089", None, None,
        ).unwrap();
        assert_eq!(updated.preferred_address(), Some("::1"));
        assert_eq!((updated.http_port, updated.https_port), (49089, 49084));
        assert_eq!(updated.pair_state, PairState::Paired);
        assert_eq!(load_registry(&paths).unwrap().len(), 1);

        let _ = fs::remove_dir_all(&paths.data_dir);
    }

    #[test]
    fn save_host_record_keeps_distinct_uuids_separate_when_sharing_address() {
        let paths = test_paths("distinct-uuids-shared-addr");
        let uuid_a = "11111111-1111-1111-1111-111111111111";
        let uuid_b = "22222222-2222-2222-2222-222222222222";
        let shared = "https://47.93.41.226:8443/piulink/";

        save_host_record(&paths, uuid_a, "HostA", shared, None, None).unwrap();
        save_host_record(&paths, uuid_b, "HostB", shared, None, None).unwrap();

        let reg = load_registry(&paths).unwrap();
        assert_eq!(reg.len(), 2);
        assert_eq!(reg.get_by_uuid(uuid_a).unwrap().name, "HostA");
        assert_eq!(reg.get_by_uuid(uuid_b).unwrap().name, "HostB");

        let _ = fs::remove_dir_all(&paths.data_dir);
    }

    #[test]
    fn key_map_prefs_resolve_global_per_host_and_cli_overrides() {
        let mut ui = UiPrefs::default();
        assert_eq!(
            resolve_effective_key_map_spec(&ui, None, false, None, None),
            None
        );

        // AutoCrossOs swaps Ctrl<->Meta only when remote is macOS
        ui.key_map_preset = KeyMapPreset::AutoCrossOs;
        assert_eq!(
            resolve_effective_key_map_spec(&ui, None, false, None, None),
            None
        );
        let mac_spec = resolve_effective_key_map_spec(&ui, None, true, None, None)
            .expect("auto cross-OS macOS swap spec");
        assert!(mac_spec.contains("162=91"));
        assert!(mac_spec.contains("91=162"));

        // Per-host override applies custom arbitrary key swap (CapsLock -> Ctrl, A <-> B)
        ui.host_key_maps.insert(
            "host-abc".to_string(),
            HostKeyMapPref {
                key_map_preset: Some(KeyMapPreset::None),
                key_mappings: Some(parse_spec("20=162,65=66,66=65")),
            },
        );
        let host_spec = resolve_effective_key_map_spec(&ui, Some("HOST-ABC"), true, None, None)
            .expect("per-host override");
        assert_eq!(host_spec, "20=162,65=66,66=65");

        // CLI override wins over per-host and global prefs
        let cli_spec = resolve_effective_key_map_spec(
            &ui,
            Some("host-abc"),
            false,
            Some(KeyMapPreset::SwapCtrlMeta),
            Some("20=27"),
        )
        .expect("cli override");
        assert!(cli_spec.contains("20=27"));
        assert!(cli_spec.contains("162=91"));
    }

    #[test]
    fn load_custom_shortcuts_distinguishes_not_found_empty_and_errors() {
        let paths = test_paths("custom-shortcuts-load");
        // Missing file -> valid initial empty list
        assert_eq!(load_custom_shortcuts(&paths).unwrap(), Vec::new());

        // Valid empty JSON array -> Ok([])
        save_custom_shortcuts(&paths, &[]).unwrap();
        assert_eq!(load_custom_shortcuts(&paths).unwrap(), Vec::new());

        // Valid non-empty list -> round-trips cleanly
        let sample = vec![CustomShortcut {
            id: "sc-1".to_string(),
            label: "Copy".to_string(),
            vk: 67,
            modifiers: 2,
            key_name: "C".to_string(),
        }];
        save_custom_shortcuts(&paths, &sample).unwrap();
        assert_eq!(load_custom_shortcuts(&paths).unwrap(), sample);

        // Corrupted JSON -> Err
        fs::write(paths.shortcuts_file(), "{broken json").unwrap();
        assert!(load_custom_shortcuts(&paths).is_err());

        // Non-NotFound I/O error (directory at file path) -> Err
        let _ = fs::remove_file(paths.shortcuts_file());
        fs::create_dir_all(paths.shortcuts_file()).unwrap();
        assert!(load_custom_shortcuts(&paths).is_err());

        let _ = fs::remove_dir_all(&paths.data_dir);
    }

    #[test]
    fn find_host_record_prefers_paired_pinned_record_over_unpaired_duplicate_address() {
        let paths = test_paths("prefer-paired");
        let id = gamestream::ClientIdentity::load_or_create(&paths.identity_dir()).unwrap();
        let valid_pem = String::from_utf8(id.cert_pem).unwrap();

        let mut unpaired = ComputerRecord::new("test-live", "Test Desktop", "192.168.50.25");
        unpaired.http_port = 47989;
        unpaired.pair_state = PairState::NotPaired;

        let mut paired = ComputerRecord::new("test-48989", "Test Desktop", "192.168.50.25");
        paired.http_port = 48989;
        paired.pair_state = PairState::Paired;
        paired.server_cert_pem = Some(valid_pem);

        let mut reg = ComputerRegistry::new();
        // Insert unpaired record BEFORE paired record (exact LIVE-CROSS-005 order)
        reg.upsert(unpaired).unwrap();
        reg.upsert(paired).unwrap();

        let chosen = find_host_record(&reg, "192.168.50.25", true).unwrap();
        assert_eq!(chosen.uuid, "test-48989");
        assert!(require_pinned_host_fp(chosen).is_ok());

        // Explicit UUID lookup still returns the exact requested record
        assert_eq!(
            find_host_record(&reg, "test-live", true).unwrap().uuid,
            "test-live"
        );

        assert_eq!(
            rewrite_rtsp_url_for_tunnel("rtsp://10.88.77.66:49010/session0", "127.42.18.99", |p| {
                if p == 49010 { 54321 } else { p }
            }),
            "rtsp://127.42.18.99:54321/session0"
        );

        let _ = fs::remove_dir_all(&paths.data_dir);
    }
}
