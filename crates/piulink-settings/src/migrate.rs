//! Legacy v1 -> v2 configuration migration helpers.
//!
//! Supports lossless, idempotent migration from legacy fragmented files:
//! - `hosts.json` (both Windows Client `Profile[]` format and `piulink-client-app` `ComputerRecord[]` format)
//! - `default-stream-settings.json` (Windows Client default stream template)
//! - `stream-prefs.json` (Linux Client `StreamPrefs`)
//! - `host-prefs.json` (Windows Host `HostPreferences`)
//! - `ui-prefs.json` (Linux Client `UiPrefs` — properly splits `G-Client` vs `H-Profile` fields)
//!
//! Plaintext secrets encountered during migration (such as `inviteLink` or raw `serverCertPem`)
//! are NEVER written into `settings.json`; instead they are returned in [`MigrationReport::extracted_secrets`]
//! so the platform caller can store them in OS `S-Vault` (DPAPI / Keychain / Keystore / HUKS / Secret Service).

use crate::error::{Result, SettingsError};
use crate::schema::*;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

/// Classification of a plaintext secret extracted from legacy v1 configs for OS `S-Vault` storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtractedSecretKind {
    InviteLink,
    ServerCertPem,
}

/// A secret stripped from legacy config during migration so callers can persist it into OS `S-Vault`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedSecret {
    pub host_uuid: Option<String>,
    pub vault_key: String,
    pub kind: ExtractedSecretKind,
    pub value: String,
}

/// Summary of a legacy-to-v2 migration run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MigrationReport {
    pub migrated_sources: Vec<String>,
    pub extracted_secrets: Vec<ExtractedSecret>,
    pub warnings: Vec<String>,
}

/// Optional paths to legacy v1 configuration files to migrate in one pass.
#[derive(Debug, Clone, Default)]
pub struct LegacyConfigSources {
    pub hosts_json: Option<PathBuf>,
    pub default_stream_settings_json: Option<PathBuf>,
    pub linux_stream_prefs_json: Option<PathBuf>,
    pub host_prefs_json: Option<PathBuf>,
    pub ui_prefs_json: Option<PathBuf>,
}

/// Migrate all provided legacy v1 files into a fresh v2 [`SettingsDocument`].
pub fn migrate_legacy_files(
    sources: &LegacyConfigSources,
) -> Result<(SettingsDocument, MigrationReport)> {
    let mut doc = SettingsDocument::new_client_only();
    let mut report = MigrationReport::default();

    if let Some(path) = &sources.default_stream_settings_json {
        if path.exists() {
            let raw = read_text(path)?;
            migrate_legacy_default_stream_settings_json(&raw, &mut doc, &mut report)?;
            report
                .migrated_sources
                .push(path.to_string_lossy().into_owned());
        }
    }

    if let Some(path) = &sources.linux_stream_prefs_json {
        if path.exists() {
            let raw = read_text(path)?;
            migrate_legacy_linux_stream_prefs_json(&raw, &mut doc, &mut report)?;
            report
                .migrated_sources
                .push(path.to_string_lossy().into_owned());
        }
    }

    if let Some(path) = &sources.ui_prefs_json {
        if path.exists() {
            let raw = read_text(path)?;
            migrate_legacy_ui_prefs_json(&raw, &mut doc, &mut report)?;
            report
                .migrated_sources
                .push(path.to_string_lossy().into_owned());
        }
    }

    if let Some(path) = &sources.hosts_json {
        if path.exists() {
            let raw = read_text(path)?;
            migrate_legacy_hosts_json(&raw, &mut doc, &mut report)?;
            report
                .migrated_sources
                .push(path.to_string_lossy().into_owned());
        }
    }

    if let Some(path) = &sources.host_prefs_json {
        if path.exists() {
            let raw = read_text(path)?;
            migrate_legacy_host_prefs_json(&raw, &mut doc, &mut report)?;
            report
                .migrated_sources
                .push(path.to_string_lossy().into_owned());
        }
    }

    doc.validate()?;
    Ok((doc, report))
}

/// Archive a migrated legacy file by renaming `<file>` -> `<file>.migrated.v1`.
/// Idempotent: if `<file>` no longer exists and `<file>.migrated.v1` already exists, returns the archive path.
/// If both `<file>` and `<file>.migrated.v1` already exist, preserves prior archives by appending a timestamp suffix.
pub fn archive_migrated_file(path: &Path) -> Result<PathBuf> {
    let mut archive_os = path.as_os_str().to_os_string();
    archive_os.push(".migrated.v1");
    let base_archive_path = PathBuf::from(archive_os);

    if !path.exists() && base_archive_path.exists() {
        return Ok(base_archive_path);
    }

    let archive_path = if base_archive_path.exists() {
        let ts = chrono::Utc::now().timestamp_millis();
        let mut seq = 0u32;
        loop {
            let mut os = path.as_os_str().to_os_string();
            if seq == 0 {
                os.push(format!(".migrated.v1.{ts}"));
            } else {
                os.push(format!(".migrated.v1.{ts}.{seq}"));
            }
            let candidate = PathBuf::from(os);
            if !candidate.exists() {
                break candidate;
            }
            seq = seq.saturating_add(1);
        }
    } else {
        base_archive_path
    };

    fs::rename(path, &archive_path).map_err(|source| SettingsError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(archive_path)
}

/// Migrate legacy `hosts.json` content into `doc.client.hosts`.
///
/// Accepts both:
/// - Windows Client array (`[{ id, name, address, streamSettings, displayId, macAddress, inviteLink, ... }]`)
/// - Shared `piulink-client-app` `ComputerRecord[]` (`[{ uuid, name, remark, localAddress, ... }]`)
/// - Linux `ComputerRegistry` wrapper object (`{ "computers": [ ... ] }`)
pub fn migrate_legacy_hosts_json(
    raw: &str,
    doc: &mut SettingsDocument,
    report: &mut MigrationReport,
) -> Result<()> {
    let value: Value = serde_json::from_str(raw)?;
    let items = if let Some(arr) = value.as_array() {
        arr
    } else if let Some(arr) = value
        .as_object()
        .and_then(|obj| obj.get("computers"))
        .and_then(Value::as_array)
    {
        arr
    } else {
        return Err(SettingsError::Validation(
            "legacy hosts.json must be a JSON array or an object with a 'computers' array".into(),
        ));
    };

    let client = doc.client_mut_or_insert();

    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };

        let host_uuid = obj
            .get("hostUuid")
            .or_else(|| obj.get("uuid"))
            .or_else(|| obj.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let Some(host_uuid) = host_uuid else {
            report
                .warnings
                .push("skipped legacy host record missing id/uuid".into());
            continue;
        };

        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("Unnamed Host")
            .to_string();

        let mut entry = ControlledHostEntry::new(host_uuid.clone(), name);

        if let Some(remark) = obj.get("remark").and_then(Value::as_str) {
            entry.remark = remark.to_string();
        }
        if let Some(last_seen) = obj.get("lastSeenEpochMs").and_then(Value::as_u64) {
            entry.last_seen_epoch_ms = Some(last_seen);
        }
        if let Some(ps) = obj.get("pairState").and_then(Value::as_str) {
            entry.pair_state = match ps {
                "paired" => PairState::Paired,
                "pin_wrong" => PairState::PinWrong,
                "revoked" => PairState::Revoked,
                _ => PairState::NotPaired,
            };
        }

        // Routing fields (Windows `address` OR Shared `localAddress`/`remoteAddress`/`manualAddress`/`ipv6Address`)
        if let Some(addr) = non_empty_str(obj.get("localAddress")) {
            entry.routing.local_address = Some(addr);
        }
        if let Some(addr) = non_empty_str(obj.get("remoteAddress")) {
            entry.routing.remote_address = Some(addr);
        }
        if let Some(addr) = non_empty_str(obj.get("manualAddress")) {
            entry.routing.manual_address = Some(addr);
        }
        if let Some(addr) = non_empty_str(obj.get("ipv6Address")) {
            entry.routing.ipv6_address = Some(addr);
        }
        if entry.routing.manual_address.is_none() && entry.routing.local_address.is_none() {
            if let Some(addr) = non_empty_str(obj.get("address")) {
                entry.routing.manual_address = Some(addr);
            }
        }
        if let Some(mac) = non_empty_str(obj.get("macAddress")) {
            entry.routing.mac_address = Some(mac);
        }
        if let Some(p) = obj.get("httpPort").and_then(Value::as_u64) {
            if (1024..=65514).contains(&p) {
                entry.routing.http_port = p as u16;
            }
        }
        if let Some(p) = obj.get("httpsPort").and_then(Value::as_u64) {
            if (1024..=65514).contains(&p) {
                entry.routing.https_port = p as u16;
            }
        }

        // Security: Strip plaintext `inviteLink` and `serverCertPem` into S-Vault extraction list.
        if let Some(invite) = non_empty_str(obj.get("inviteLink")) {
            let vault_key = format!("piulink.host.{host_uuid}.invite.v1");
            entry.vault_refs.invite_ticket_vault_key = Some(vault_key.clone());
            report.extracted_secrets.push(ExtractedSecret {
                host_uuid: Some(host_uuid.clone()),
                vault_key,
                kind: ExtractedSecretKind::InviteLink,
                value: invite,
            });
        }
        if let Some(cert_pem) = non_empty_str(obj.get("serverCertPem")) {
            let vault_key = format!("piulink.host.{host_uuid}.cert.v1");
            match pem_cert_sha256_hex(&cert_pem) {
                Some(fp) => {
                    entry.vault_refs.pinned_server_cert_sha256 = Some(fp);
                }
                None => {
                    entry.vault_refs.pinned_server_cert_sha256 = None;
                    report.warnings.push(format!(
                        "legacy host '{host_uuid}' has invalid serverCertPem; pinnedServerCertSha256 left unset"
                    ));
                }
            }
            report.extracted_secrets.push(ExtractedSecret {
                host_uuid: Some(host_uuid.clone()),
                vault_key,
                kind: ExtractedSecretKind::ServerCertPem,
                value: cert_pem,
            });
        }

        // Per-host stream settings (Windows `streamSettings` object)
        if let Some(stream_obj) = obj.get("streamSettings").and_then(Value::as_object) {
            entry.settings =
                map_legacy_windows_stream_settings(stream_obj, None, report, Some(&host_uuid));
        }

        // Per-host Linux stream settings (`streamPrefs` full snapshot + `streamPrefsOverrides` sparse overrides)
        if let Some(sp_obj) = obj.get("streamPrefs").and_then(Value::as_object) {
            let ctx = format!("legacy hosts.json host '{host_uuid}' streamPrefs");
            map_legacy_linux_stream_prefs_into(sp_obj, &mut entry.settings, report, &ctx);
        }
        if let Some(ov_obj) = obj.get("streamPrefsOverrides").and_then(Value::as_object) {
            let ctx = format!("legacy hosts.json host '{host_uuid}' streamPrefsOverrides");
            map_legacy_linux_stream_prefs_into(ov_obj, &mut entry.settings, report, &ctx);
        }

        // Per-host `displayId`
        if let Some(display_id) = non_empty_str(obj.get("displayId")) {
            entry
                .settings
                .host_display_and_session
                .get_or_insert_with(Default::default)
                .target_display_id = Some(display_id);
        }

        // Recent applications
        if let Some(apps) = obj.get("recentApplications").and_then(Value::as_array) {
            for app in apps {
                if let Some(id) = app
                    .as_str()
                    .or_else(|| app.get("id").and_then(Value::as_str))
                {
                    if !id.is_empty() {
                        entry.app_catalog_prefs.recent_app_ids.push(id.to_string());
                    }
                }
            }
        }

        client.upsert_host(entry);
    }

    Ok(())
}

/// Migrate Windows `default-stream-settings.json` into `doc.client.defaults` (and `doc.client.global`
/// for client-global `StreamExtras` fields such as `hudMode` / `muteOnFocusLoss`).
pub fn migrate_legacy_default_stream_settings_json(
    raw: &str,
    doc: &mut SettingsDocument,
    report: &mut MigrationReport,
) -> Result<()> {
    let value: Value = serde_json::from_str(raw)?;
    let obj = value.as_object().ok_or_else(|| {
        SettingsError::Validation(
            "legacy default-stream-settings.json must be a JSON object".into(),
        )
    })?;
    let client = doc.client_mut_or_insert();
    client.defaults =
        map_legacy_windows_stream_settings(obj, Some(&mut client.global), report, None);
    Ok(())
}

/// Migrate Linux Client `stream-prefs.json` (`StreamPrefs`) into `doc.client.defaults`.
pub fn migrate_legacy_linux_stream_prefs_json(
    raw: &str,
    doc: &mut SettingsDocument,
    report: &mut MigrationReport,
) -> Result<()> {
    let value: Value = serde_json::from_str(raw)?;
    let obj = value.as_object().ok_or_else(|| {
        SettingsError::Validation("legacy stream-prefs.json must be a JSON object".into())
    })?;

    let client = doc.client_mut_or_insert();
    map_legacy_linux_stream_prefs_into(obj, &mut client.defaults, report, "legacy stream-prefs.json");
    Ok(())
}

fn map_legacy_linux_stream_prefs_into(
    obj: &serde_json::Map<String, Value>,
    target: &mut HostStreamProfile,
    report: &mut MigrationReport,
    source_label: &str,
) {
    if let Some(mode) = obj.get("resolutionMode").and_then(Value::as_str) {
        let parsed = match mode.trim().to_ascii_lowercase().as_str() {
            "match_host" => ResolutionMode::MatchHost,
            "match_client" => ResolutionMode::MatchClient,
            "smart_display" => ResolutionMode::SmartDisplay,
            _ => ResolutionMode::Fixed,
        };
        target
            .video
            .get_or_insert_with(Default::default)
            .resolution_mode = Some(parsed);
    }

    if let (Some(w), Some(h)) = (
        obj.get("width").and_then(Value::as_u64),
        obj.get("height").and_then(Value::as_u64),
    ) {
        if (320..=15_360).contains(&w) && (240..=15_360).contains(&h) {
            target
                .video
                .get_or_insert_with(Default::default)
                .resolution = Some(format!("{w}x{h}"));
        } else {
            report.warnings.push(format!(
                "{source_label} resolution {w}x{h} out of valid bounds; skipped"
            ));
        }
    }

    if let Some(fps) = obj.get("fps").and_then(Value::as_u64) {
        if (10..=480).contains(&fps) {
            target
                .video
                .get_or_insert_with(Default::default)
                .fps = Some(fps as u32);
        } else {
            report.warnings.push(format!(
                "{source_label} fps {fps} out of range 10..=480; skipped"
            ));
        }
    }

    if let Some(br) = obj.get("bitrateKbps").and_then(Value::as_u64) {
        if (500..=500_000).contains(&br) {
            target
                .video
                .get_or_insert_with(Default::default)
                .bitrate_kbps = Some(br as u32);
        } else {
            report.warnings.push(format!(
                "{source_label} bitrateKbps {br} out of range 500..=500000; skipped"
            ));
        }
    }

    if let Some(codec) = obj.get("codec").and_then(Value::as_str) {
        if let Some(parsed) = parse_legacy_video_codec(codec) {
            target
                .video
                .get_or_insert_with(Default::default)
                .codec = Some(parsed);
        } else {
            report.warnings.push(format!(
                "{source_label} codec '{codec}' unrecognized; skipped"
            ));
        }
    }

    if let Some(audio_cfg) = obj.get("audioConfig").and_then(Value::as_str) {
        target
            .audio
            .get_or_insert_with(Default::default)
            .channels = Some(parse_legacy_audio_channels(audio_cfg));
    }

    if let Some(fp) = obj.get("framePacing").and_then(Value::as_str) {
        target
            .video
            .get_or_insert_with(Default::default)
            .frame_pacing = Some(match fp.trim().to_ascii_lowercase().as_str() {
            "lowest_latency" => FramePacing::LowestLatency,
            "smoothest_video" | "smoothest" => FramePacing::Smoothest,
            "cap_fps" => FramePacing::CapFps,
            _ => FramePacing::Balanced,
        });
    }

    if let Some(v) = obj.get("hdrEnabled").and_then(Value::as_bool) {
        target
            .video
            .get_or_insert_with(Default::default)
            .enable_hdr = Some(v);
    }

    if let Some(v) = obj.get("playAudioOnHost").and_then(Value::as_bool) {
        target
            .audio
            .get_or_insert_with(Default::default)
            .play_audio_on_host = Some(v);
    }

    if let Some(v) = obj.get("optimizeGameSettings").and_then(Value::as_bool) {
        target
            .host_display_and_session
            .get_or_insert_with(Default::default)
            .optimize_game_settings_sops = Some(v);
    }

    if let Some(v) = obj.get("stretchVideo").and_then(Value::as_bool) {
        target
            .video
            .get_or_insert_with(Default::default)
            .stretch_video = Some(v);
    }

    if let Some(v) = obj.get("enablePip").and_then(Value::as_bool) {
        target
            .collaboration_and_lifecycle
            .get_or_insert_with(Default::default)
            .enable_pip = Some(v);
    }

    if let Some(display_id) = non_empty_str(obj.get("preferredDisplayId")) {
        target
            .host_display_and_session
            .get_or_insert_with(Default::default)
            .target_display_id = Some(display_id);
    }
}

/// Migrate Windows Host `host-prefs.json` into `doc.host.global`.
pub fn migrate_legacy_host_prefs_json(
    raw: &str,
    doc: &mut SettingsDocument,
    report: &mut MigrationReport,
) -> Result<()> {
    let value: Value = serde_json::from_str(raw)?;
    let obj = value.as_object().ok_or_else(|| {
        SettingsError::Validation("legacy host-prefs.json must be a JSON object".into())
    })?;

    let host = doc.host_mut_or_insert();

    if let Some(v) = obj.get("autoStart").and_then(Value::as_bool) {
        host.global.service.auto_start = v;
    }
    if let Some(v) = obj.get("silentStart").and_then(Value::as_bool) {
        host.global.service.silent_start = v;
    }
    if let Some(v) = obj.get("recoverWindows").and_then(Value::as_bool) {
        host.global.service.recover_windows = v;
    }
    if let Some(v) = obj.get("sessionGuardian").and_then(Value::as_bool) {
        host.global.service.session_guardian = v;
    }
    if let Some(v) = obj
        .get("autoUnlockEnabled")
        .or_else(|| obj.get("autoUnlockAgent"))
        .and_then(Value::as_bool)
    {
        host.global.service.auto_unlock_enabled = v;
    }
    if let Some(v) = non_empty_str(obj.get("language")) {
        host.global.service.language = v;
    }
    if let Some(v) = obj.get("smartDisplay").and_then(Value::as_bool) {
        host.global.capture_and_display.smart_display = v;
    }
    if let Some(v) = obj.get("staticLowHz").and_then(Value::as_bool) {
        host.global.capture_and_display.static_low_hz = v;
    }
    if let Some(v) = obj.get("publicEnabled").and_then(Value::as_bool) {
        host.global.public_direct_enabled = v;
    }
    if let Some(v) = non_empty_str(obj.get("fileInbox")) {
        host.global.file_transfer.inbox_dir = v;
    }
    if obj
        .get("exclusiveDisplay")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        report.warnings.push(
            "legacy host-prefs.json exclusiveDisplay=true is now scoped per-session (C-Lease) rather than host-global"
                .into(),
        );
    }

    Ok(())
}

/// Migrate Linux Client `ui-prefs.json`, splitting `G-Client` fields from `H-Profile` fields.
pub fn migrate_legacy_ui_prefs_json(
    raw: &str,
    doc: &mut SettingsDocument,
    report: &mut MigrationReport,
) -> Result<()> {
    let value: Value = serde_json::from_str(raw)?;
    let obj = value.as_object().ok_or_else(|| {
        SettingsError::Validation("legacy ui-prefs.json must be a JSON object".into())
    })?;

    let client = doc.client_mut_or_insert();

    // Tier G-Client fields
    if let Some(lang) = non_empty_str(obj.get("language")) {
        client.global.language = lang;
    }
    if let Some(theme) = obj.get("theme").and_then(Value::as_str) {
        client.global.theme = match theme.trim().to_ascii_lowercase().as_str() {
            "dark" => Theme::Dark,
            "light" => Theme::Light,
            "system" => Theme::System,
            other => {
                report.warnings.push(format!(
                    "legacy ui-prefs.json has unrecognized theme '{other}'; defaulted to dark"
                ));
                Theme::Dark
            }
        };
    }
    if let Some(servers) = obj.get("rendezvousServers").and_then(Value::as_array) {
        let list: Vec<String> = servers
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        if !list.is_empty() {
            client.global.rendezvous_servers = list;
        }
    }

    // Tier H-Profile fields (previously mis-grouped in ui-prefs.json; migrated to client.defaults)
    if let Some(v) = obj.get("smartSuperScreen").and_then(Value::as_bool) {
        client
            .defaults
            .host_display_and_session
            .get_or_insert_with(Default::default)
            .prefer_display_mode = Some(if v {
            PreferDisplayMode::SuperScreen
        } else {
            PreferDisplayMode::Physical
        });
    }
    if let Some(v) = obj.get("privacyScreen").and_then(Value::as_bool) {
        client
            .defaults
            .host_display_and_session
            .get_or_insert_with(Default::default)
            .privacy_screen_off = Some(v);
    }
    if let Some(v) = obj.get("lockOnDisconnect").and_then(Value::as_bool) {
        client
            .defaults
            .host_display_and_session
            .get_or_insert_with(Default::default)
            .lock_on_disconnect = Some(v);
    }
    if let Some(v) = obj.get("captureSystemKeys").and_then(Value::as_bool) {
        client
            .defaults
            .input
            .get_or_insert_with(Default::default)
            .capture_system_keys = Some(if v {
            CaptureSystemKeys::Fullscreen
        } else {
            CaptureSystemKeys::Never
        });
    }

    Ok(())
}

fn map_legacy_windows_stream_settings(
    obj: &serde_json::Map<String, Value>,
    mut client_global: Option<&mut ClientGlobalSettings>,
    report: &mut MigrationReport,
    host_uuid_ctx: Option<&str>,
) -> HostStreamProfile {
    let mut profile = HostStreamProfile::default();
    let mut video = VideoProfile::default();
    let mut has_video = false;
    let mut display = HostDisplayAndSessionProfile::default();
    let mut has_display = false;
    let mut audio = AudioProfile::default();
    let mut has_audio = false;
    let mut input = InputProfile::default();
    let mut has_input = false;
    let mut collab = CollaborationAndLifecycleProfile::default();
    let mut has_collab = false;
    let mut bound_presets = BoundPresetsProfile::default();
    let mut has_bound_presets = false;

    if let Some(res) = non_empty_str(obj.get("resolution")) {
        match res.to_ascii_lowercase().as_str() {
            "match_client" => {
                video.resolution_mode = Some(ResolutionMode::MatchClient);
            }
            "match_host" => {
                video.resolution_mode = Some(ResolutionMode::MatchHost);
            }
            _ => {
                video.resolution = Some(res);
                video.resolution_mode = Some(ResolutionMode::Fixed);
            }
        }
        has_video = true;
    }
    let scope_label = host_uuid_ctx
        .map(|id| format!("legacy host '{id}' streamSettings"))
        .unwrap_or_else(|| "legacy default-stream-settings.json".to_string());

    if let Some(fps) = obj.get("framesPerSecond").and_then(Value::as_u64) {
        let clamped = fps.clamp(10, 480) as u32;
        if u64::from(clamped) != fps {
            report.warnings.push(format!(
                "{scope_label} framesPerSecond {fps} clamped to valid range 10..=480 ({clamped})"
            ));
        }
        video.fps = Some(clamped);
        has_video = true;
    }
    if let Some(br) = obj.get("bitrateKbps").and_then(Value::as_u64) {
        let clamped = br.clamp(500, 500_000) as u32;
        if u64::from(clamped) != br {
            report.warnings.push(format!(
                "{scope_label} bitrateKbps {br} clamped to valid range 500..=500000 ({clamped})"
            ));
        }
        video.bitrate_kbps = Some(clamped);
        has_video = true;
    }
    if let Some(v) = obj.get("autoBitrate").and_then(Value::as_bool) {
        video.auto_bitrate = Some(v);
        has_video = true;
    }
    if let Some(mode) = obj.get("autoBitratePreference").and_then(Value::as_str) {
        video.auto_bitrate_mode = Some(match mode {
            "quality" => AutoBitrateMode::Quality,
            "stable" => AutoBitrateMode::Stable,
            _ => AutoBitrateMode::Balanced,
        });
        has_video = true;
    }
    if let Some(codec) = obj.get("videoCodec").and_then(Value::as_str) {
        if let Some(parsed) = parse_legacy_video_codec(codec) {
            video.codec = Some(parsed);
            has_video = true;
        }
    }
    if let Some(dm) = obj.get("displayMode").and_then(Value::as_str) {
        video.window_display_mode = Some(match dm {
            "windowed" => WindowDisplayMode::Windowed,
            "borderless" => WindowDisplayMode::Borderless,
            _ => WindowDisplayMode::Fullscreen,
        });
        has_video = true;
    }
    if let Some(v) = obj.get("enableHdr").and_then(Value::as_bool) {
        video.enable_hdr = Some(v);
        has_video = true;
    }
    if let Some(v) = obj.get("enableYuv444").and_then(Value::as_bool) {
        video.enable_yuv444 = Some(v);
        has_video = true;
    }
    if let Some(cr) = obj.get("colorRange").and_then(Value::as_str) {
        video.color_range = Some(match cr {
            "limited" => ColorRange::Limited,
            "full" => ColorRange::Full,
            _ => ColorRange::Auto,
        });
        has_video = true;
    }
    if let Some(v) = obj.get("enableVsync").and_then(Value::as_bool) {
        video.enable_vsync = Some(v);
        has_video = true;
    }
    if let Some(v) = obj.get("framePacing").and_then(Value::as_bool) {
        video.frame_pacing = Some(if v {
            FramePacing::Balanced
        } else {
            FramePacing::LowestLatency
        });
        has_video = true;
    }
    if let Some(v) = obj.get("holdQualityOnLoss").and_then(Value::as_bool) {
        video.hold_quality_on_loss = Some(v);
        has_video = true;
    }

    if let Some(v) = obj.get("gatherWindows").and_then(Value::as_bool) {
        display.gather_windows = Some(v);
        has_display = true;
    }
    if let Some(v) = obj.get("displayScalePercent").and_then(Value::as_u64) {
        display.display_scale_percent = Some(v as u32);
        has_display = true;
    }

    if let Some(ch) = obj.get("audioConfiguration").and_then(Value::as_str) {
        audio.channels = Some(parse_legacy_audio_channels(ch));
        has_audio = true;
    }
    if let Some(v) = obj.get("playAudioOnHost").and_then(Value::as_bool) {
        audio.play_audio_on_host = Some(v);
        has_audio = true;
    }
    if let Some(v) = obj.get("autoMicrophoneOnDemand").and_then(Value::as_bool) {
        audio.auto_microphone_on_demand = Some(v);
        has_audio = true;
    }
    if let Some(mb) = obj.get("microphoneBackend").and_then(Value::as_str) {
        audio.microphone_backend = Some(match mb {
            "wasapi" => MicrophoneBackend::Wasapi,
            "usbip" => MicrophoneBackend::Usbip,
            _ => MicrophoneBackend::Auto,
        });
        has_audio = true;
    }

    if let Some(v) = obj.get("desktopMouseMode").and_then(Value::as_bool) {
        input.desktop_mouse_mode = Some(v);
        has_input = true;
    }
    if let Some(csk) = obj.get("captureSystemKeys").and_then(Value::as_str) {
        input.capture_system_keys = Some(match csk {
            "never" => CaptureSystemKeys::Never,
            "always" => CaptureSystemKeys::Always,
            _ => CaptureSystemKeys::Fullscreen,
        });
        has_input = true;
    }
    if let Some(v) = obj.get("multiController").and_then(Value::as_bool) {
        input.multi_controller = Some(v);
        has_input = true;
    }
    if let Some(v) = obj.get("backgroundGamepad").and_then(Value::as_bool) {
        input.background_gamepad = Some(v);
        has_input = true;
    }
    if let Some(gp) = obj.get("hostGamepad").and_then(Value::as_str) {
        input.host_gamepad = Some(match gp {
            "x360" => HostGamepad::X360,
            "ds4" => HostGamepad::Ds4,
            "ds5" => HostGamepad::Ds5,
            _ => HostGamepad::Auto,
        });
        has_input = true;
    }
    if let Some(v) = obj.get("swapGamepadFaceButtons").and_then(Value::as_bool) {
        input.swap_gamepad_face_buttons = Some(v);
        has_input = true;
    }
    if let Some(v) = obj.get("gamepadDeadzonePercent").and_then(Value::as_u64) {
        if v <= 20 {
            input.gamepad_deadzone_percent = Some(v as u32);
            has_input = true;
        }
    }

    if let Some(v) = obj.get("shareClipboard").and_then(Value::as_bool) {
        collab.share_clipboard_text = Some(v);
        has_collab = true;
    }
    if let Some(v) = obj.get("virtualFileDrag").and_then(Value::as_bool) {
        collab.virtual_file_drag = Some(v);
        has_collab = true;
    }

    // StreamExtras: `showVirtualGamepad` -> `boundPresets.showOnscreenControls`
    if let Some(v) = obj.get("showVirtualGamepad").and_then(Value::as_bool) {
        bound_presets.show_onscreen_controls = Some(v);
        has_bound_presets = true;
    }

    // StreamExtras client-global fields (`hudMode`, `showPerformanceOverlay`, `muteOnFocusLoss`,
    // `clipboardPrivacyFilter`): migrate into `client.global` when migrating default stream settings,
    // or record an explicit warning when present on a per-host legacy `streamSettings` object.
    let parsed_hud_mode = non_empty_str(obj.get("hudMode")).and_then(|m| {
        match m.to_ascii_lowercase().as_str() {
            "off" => Some(HudMode::Off),
            "simple" => Some(HudMode::Simple),
            "detailed" => Some(HudMode::Detailed),
            _ => None,
        }
    });
    let perf_overlay_bool = obj.get("showPerformanceOverlay").and_then(Value::as_bool);
    if let Some(hud) = parsed_hud_mode.or_else(|| {
        perf_overlay_bool.map(|on| if on { HudMode::Simple } else { HudMode::Off })
    }) {
        if let Some(global) = client_global.as_deref_mut() {
            global.hud_mode = hud;
        } else {
            report.warnings.push(format!(
                "{scope_label} sets hudMode/showPerformanceOverlay, which is client-global (client.global.hudMode) in v2"
            ));
        }
    }

    if let Some(v) = obj.get("muteOnFocusLoss").and_then(Value::as_bool) {
        if let Some(global) = client_global.as_deref_mut() {
            global.mute_on_focus_loss = v;
        } else {
            report.warnings.push(format!(
                "{scope_label} sets muteOnFocusLoss, which is client-global (client.global.muteOnFocusLoss) in v2"
            ));
        }
    }

    if let Some(v) = obj.get("clipboardPrivacyFilter").and_then(Value::as_bool) {
        if let Some(global) = client_global.as_deref_mut() {
            global.clipboard_privacy_filter = v;
        } else {
            report.warnings.push(format!(
                "{scope_label} sets clipboardPrivacyFilter, which is client-global (client.global.clipboardPrivacyFilter) in v2"
            ));
        }
    }

    // StreamExtras fields with no v2 schema equivalent: emit explicit warnings instead of silently dropping.
    if non_empty_str(obj.get("lastActiveHudMode")).is_some() {
        report.warnings.push(format!(
            "{scope_label} field 'lastActiveHudMode' has no v2 schema equivalent and was not migrated"
        ));
    }
    if obj.get("contentAdaptive").and_then(Value::as_bool).is_some() {
        report.warnings.push(format!(
            "{scope_label} field 'contentAdaptive' has no v2 schema equivalent and was not migrated"
        ));
    }

    if has_video {
        profile.video = Some(video);
    }
    if has_display {
        profile.host_display_and_session = Some(display);
    }
    if has_audio {
        profile.audio = Some(audio);
    }
    if has_input {
        profile.input = Some(input);
    }
    if has_collab {
        profile.collaboration_and_lifecycle = Some(collab);
    }
    if has_bound_presets {
        profile.bound_presets = Some(bound_presets);
    }

    profile
}

fn parse_legacy_video_codec(raw: &str) -> Option<VideoCodec> {
    let normalized: String = raw
        .chars()
        .filter(|c| !matches!(c, '.' | '-' | '_' | ' ' | '\t'))
        .map(|c| c.to_ascii_lowercase())
        .collect();
    match normalized.as_str() {
        "h264" | "avc" => Some(VideoCodec::H264),
        "hevc" | "h265" => Some(VideoCodec::Hevc),
        "av1" => Some(VideoCodec::Av1),
        "auto" | "" => Some(VideoCodec::Auto),
        _ => None,
    }
}

fn parse_legacy_audio_channels(raw: &str) -> AudioChannels {
    match raw.trim().to_ascii_lowercase().as_str() {
        "5.1" | "51" | "surround_51" | "surround51" | "5.1-surround" => AudioChannels::Surround51,
        "7.1" | "71" | "surround_71" | "surround71" | "7.1-surround" => AudioChannels::Surround71,
        _ => AudioChannels::Stereo,
    }
}

/// Extract the first PEM `CERTIFICATE` block, Base64-decode its DER payload, and return the
/// lowercase 64-character SHA-256 hex digest. Returns `None` if the PEM or Base64 is invalid.
fn pem_cert_sha256_hex(pem: &str) -> Option<String> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let start = pem.find(BEGIN)? + BEGIN.len();
    let rest = &pem[start..];
    let end = rest.find(END)?;
    let b64_body = &rest[..end];
    let der = base64_decode_ignoring_whitespace(b64_body)?;
    if der.is_empty() {
        return None;
    }
    Some(sha256_hex(&der))
}

fn base64_decode_ignoring_whitespace(input: &str) -> Option<Vec<u8>> {
    let mut vals = Vec::with_capacity(input.len());
    let mut pad_count = 0usize;
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            pad_count += 1;
            if pad_count > 2 {
                return None;
            }
            vals.push(0u8);
            continue;
        }
        if pad_count > 0 {
            return None;
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        vals.push(v);
    }
    if vals.is_empty() || vals.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity((vals.len() / 4) * 3);
    for (idx, chunk) in vals.chunks_exact(4).enumerate() {
        let is_last = (idx + 1) * 4 == vals.len();
        let n = ((chunk[0] as u32) << 18)
            | ((chunk[1] as u32) << 12)
            | ((chunk[2] as u32) << 6)
            | (chunk[3] as u32);
        out.push(((n >> 16) & 0xff) as u8);
        if !is_last || pad_count < 2 {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if !is_last || pad_count == 0 {
            out.push((n & 0xff) as u8);
        }
    }
    Some(out)
}

/// Pure-Rust FIPS 180-4 / RFC 6234 SHA-256 returning a 64-character lowercase hex digest.
fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];

    let bit_len = (data.len() as u64) * 8;
    let mut padded = Vec::with_capacity(((data.len() + 9 + 63) / 64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut hex = String::with_capacity(64);
    for word in h {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{word:08x}");
    }
    hex
}

fn non_empty_str(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn read_text(path: &Path) -> Result<String> {
    fs::read_to_string(path).map_err(|source| SettingsError::Io {
        path: path.to_path_buf(),
        source,
    })
}
