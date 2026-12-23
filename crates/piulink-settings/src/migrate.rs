//! Legacy v1 -> v2 configuration migration helpers.
//!
//! Supports lossless, idempotent migration from legacy fragmented files:
//! - `hosts.json` (both Windows Client `Profile[]` format and `piulink-client-app` `ComputerRecord[]` format)
//! - `default-stream-settings.json` (Windows Client default stream template)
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
pub fn archive_migrated_file(path: &Path) -> Result<PathBuf> {
    let mut archive_os = path.as_os_str().to_os_string();
    archive_os.push(".migrated.v1");
    let archive_path = PathBuf::from(archive_os);

    if !path.exists() && archive_path.exists() {
        return Ok(archive_path);
    }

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
pub fn migrate_legacy_hosts_json(
    raw: &str,
    doc: &mut SettingsDocument,
    report: &mut MigrationReport,
) -> Result<()> {
    let value: Value = serde_json::from_str(raw)?;
    let items = value.as_array().ok_or_else(|| {
        SettingsError::Validation("legacy hosts.json must be a JSON array".into())
    })?;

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
            entry.vault_refs.pinned_server_cert_sha256 = Some(vault_key.clone());
            report.extracted_secrets.push(ExtractedSecret {
                host_uuid: Some(host_uuid.clone()),
                vault_key,
                kind: ExtractedSecretKind::ServerCertPem,
                value: cert_pem,
            });
        }

        // Per-host stream settings (Windows `streamSettings` object)
        if let Some(stream_obj) = obj.get("streamSettings").and_then(Value::as_object) {
            entry.settings = map_legacy_windows_stream_settings(stream_obj);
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

/// Migrate Windows `default-stream-settings.json` into `doc.client.defaults`.
pub fn migrate_legacy_default_stream_settings_json(
    raw: &str,
    doc: &mut SettingsDocument,
    _report: &mut MigrationReport,
) -> Result<()> {
    let value: Value = serde_json::from_str(raw)?;
    let obj = value.as_object().ok_or_else(|| {
        SettingsError::Validation(
            "legacy default-stream-settings.json must be a JSON object".into(),
        )
    })?;
    let client = doc.client_mut_or_insert();
    client.defaults = map_legacy_windows_stream_settings(obj);
    Ok(())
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
    _report: &mut MigrationReport,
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
        client.global.theme = match theme.to_ascii_lowercase().as_str() {
            "light" => Theme::Light,
            "system" => Theme::System,
            _ => Theme::Dark,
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

    if let Some(res) = non_empty_str(obj.get("resolution")) {
        if res == "match_client" {
            video.resolution_mode = Some(ResolutionMode::MatchClient);
        } else {
            video.resolution = Some(res);
            video.resolution_mode = Some(ResolutionMode::Fixed);
        }
        has_video = true;
    }
    if let Some(fps) = obj.get("framesPerSecond").and_then(Value::as_u64) {
        if (10..=480).contains(&fps) {
            video.fps = Some(fps as u32);
            has_video = true;
        }
    }
    if let Some(br) = obj.get("bitrateKbps").and_then(Value::as_u64) {
        if (500..=500_000).contains(&br) {
            video.bitrate_kbps = Some(br as u32);
            has_video = true;
        }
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
        video.codec = Some(match codec.to_ascii_lowercase().as_str() {
            "h264" => VideoCodec::H264,
            "hevc" | "h265" => VideoCodec::Hevc,
            "av1" => VideoCodec::Av1,
            _ => VideoCodec::Auto,
        });
        has_video = true;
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
        audio.channels = Some(match ch {
            "5.1" | "51" | "surround_51" => AudioChannels::Surround51,
            "7.1" | "71" | "surround_71" => AudioChannels::Surround71,
            _ => AudioChannels::Stereo,
        });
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

    profile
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
