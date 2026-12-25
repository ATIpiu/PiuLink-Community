//! RustAnything unified core for macOS and iOS clients.
//!
//! Consolidates macOS (`PiuLink.Mac` / `MatteWorkspace.html` / `MacStreamBar.mm` /
//! `receiver-client-engine.cpp`) and iOS (`PLKeyMappings.m` / `PLStreamEngine.m` /
//! `PLInviteScanner.m` / `PLMatteWebActions.inc` / `matte-host-tools.patch`)
//! business logic into a single memory-safe, C-ABI-exported Rust module compiled
//! into `piulink-stream-core` (`apple.py` universal staticlib).

use std::ffi::{c_char, CStr};
use std::net::IpAddr;

// ---------------------------------------------------------------------------
// 1. Key Mapping Engine (RustAnything replacement for KeyMapping.h / PLKeyMappings.m)
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlAppleMappedKey {
    pub key: u8,
    pub modifiers: u8,
    pub flags: u8,
    pub send: i32,
}

#[repr(C)]
pub struct PlAppleKeyMapping {
    pub destination: [u8; 256],
    pub held: [u8; 256],
    pub owners: [u8; 256],
    pub active: i32,
}

impl Default for PlAppleKeyMapping {
    fn default() -> Self {
        Self {
            destination: [0; 256],
            held: [0; 256],
            owners: [0; 256],
            active: 0,
        }
    }
}

fn key_modifier_bit(code: u8) -> u8 {
    match code {
        0x10 | 0xa0 | 0xa1 => 0x01, // Shift
        0x11 | 0xa2 | 0xa3 => 0x02, // Control
        0x12 | 0xa4 | 0xa5 => 0x04, // Alt / Option
        0x5b | 0x5c => 0x08,        // Win / Command
        _ => 0,
    }
}

impl PlAppleKeyMapping {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn set(&mut self, source: u8, target: u8) {
        if source == 0 || target == 0 || source == target {
            return;
        }
        self.destination[usize::from(source)] = target;
        self.active = 1;
    }

    pub fn clear_keys(&mut self) {
        self.held.fill(0);
        self.owners.fill(0);
    }

    pub fn on_event(&mut self, source: u8, down: bool, modifiers: u8, flags: u8) -> PlAppleMappedKey {
        let mut event = PlAppleMappedKey {
            key: source,
            modifiers,
            flags,
            send: 1,
        };
        if self.active == 0 || source == 0 {
            return event;
        }
        let src = usize::from(source);
        let target = if down {
            if self.held[src] != 0 {
                // Preserve OS key auto-repeat for the active physical key holder.
                event.send = 1;
                self.held[src]
            } else {
                let dst = if self.destination[src] != 0 {
                    self.destination[src]
                } else {
                    source
                };
                self.held[src] = dst;
                let owners = &mut self.owners[usize::from(dst)];
                event.send = i32::from(*owners == 0);
                *owners = owners.saturating_add(1);
                dst
            }
        } else {
            let held = self.held[src];
            if held == 0 {
                event.send = 0;
                return event;
            }
            self.held[src] = 0;
            let owners = &mut self.owners[usize::from(held)];
            *owners = owners.saturating_sub(1);
            event.send = i32::from(*owners == 0);
            held
        };

        let mut physical = key_modifier_bit(source);
        let mut remote = 0u8;
        for (i, &held_code) in self.held.iter().enumerate().skip(1) {
            if held_code != 0 {
                physical |= key_modifier_bit(i as u8);
                remote |= key_modifier_bit(held_code);
            }
        }
        event.key = target;
        event.modifiers = (modifiers & !physical) | remote;
        if target != source {
            event.modifiers = (event.modifiers & !0x10) | key_extended_bit(target);
            event.flags = 0;
        }
        event
    }
}

fn key_extended_bit(key: u8) -> u8 {
    if (0x21..=0x28).contains(&key)
        || matches!(key, 0x2c..=0x2e | 0x5b..=0x5d | 0x6f | 0x90 | 0xa3 | 0xa5)
    {
        0x10
    } else {
        0
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_key_mapping_reset(map: *mut PlAppleKeyMapping) {
    if let Some(m) = map.as_mut() {
        m.reset();
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_key_mapping_set(map: *mut PlAppleKeyMapping, source: u8, target: u8) {
    if let Some(m) = map.as_mut() {
        m.set(source, target);
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_key_mapping_clear_keys(map: *mut PlAppleKeyMapping) {
    if let Some(m) = map.as_mut() {
        m.clear_keys();
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_key_mapping_event(
    map: *mut PlAppleKeyMapping,
    source: u8,
    down: i32,
    modifiers: u8,
    flags: u8,
) -> PlAppleMappedKey {
    match map.as_mut() {
        Some(m) => m.on_event(source, down != 0, modifiers, flags),
        None => PlAppleMappedKey {
            key: source,
            modifiers,
            flags,
            send: 1,
        },
    }
}

// ---------------------------------------------------------------------------
// 2. Video Presentation Timeline (RustAnything replacement for PLStreamEngine.m)
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PlAppleVideoTimeline {
    pub timeline_frame_number: u32,
    pub last_presented_frame_number: u32,
    pub timeline_position_us: u64,
    pub last_presentation_us: u64,
    pub frame_rate: u32,
    pub has_first_frame: u8,
}

impl PlAppleVideoTimeline {
    pub fn reset(&mut self, fps: u32) {
        *self = Self {
            frame_rate: fps.max(1),
            ..Self::default()
        };
    }

    pub fn update_fps(&mut self, fps: u32) {
        let clamped = fps.max(1);
        if self.has_first_frame != 0 && self.frame_rate != clamped {
            self.timeline_frame_number = self.last_presented_frame_number;
            self.timeline_position_us = self.last_presentation_us;
        }
        self.frame_rate = clamped;
    }

    pub fn submit_frame(&mut self, frame_number: u32) -> u64 {
        let fps = u64::from(self.frame_rate.max(1));
        if self.has_first_frame == 0 {
            self.timeline_frame_number = frame_number;
            self.timeline_position_us = 0;
            self.has_first_frame = 1;
        }
        let signed_offset = frame_number.wrapping_sub(self.timeline_frame_number) as i32;
        let offset = if signed_offset < 0 {
            // Re-anchor monotonically on backward/out-of-order frame numbers (no u32 underflow).
            self.timeline_frame_number = frame_number;
            self.timeline_position_us = self.last_presentation_us;
            0u64
        } else {
            signed_offset as u64
        };
        let pts = self.timeline_position_us.saturating_add(offset * 1_000_000 / fps);
        self.last_presented_frame_number = frame_number;
        self.last_presentation_us = pts;
        pts
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_video_timeline_reset(state: *mut PlAppleVideoTimeline, fps: u32) {
    if let Some(s) = state.as_mut() {
        s.reset(fps);
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_video_timeline_update_fps(state: *mut PlAppleVideoTimeline, fps: u32) {
    if let Some(s) = state.as_mut() {
        s.update_fps(fps);
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_video_timeline_submit(
    state: *mut PlAppleVideoTimeline,
    frame_number: u32,
) -> u64 {
    match state.as_mut() {
        Some(s) => s.submit_frame(frame_number),
        None => 0,
    }
}

// ---------------------------------------------------------------------------
// 3. Port, Endpoint, SSH URL, Live Mode, Telemetry & Route Recovery Logic
// ---------------------------------------------------------------------------

pub const MIN_HOST_HTTP_PORT: u16 = 1029;
pub const MAX_HOST_HTTP_PORT: u16 = 65514;
const COMPANION_PORT: u16 = 48011;
const PRIVATE_COMPANION_PORT: u16 = 48013;

pub fn host_port_valid(port: u16) -> bool {
    if !(MIN_HOST_HTTP_PORT..=MAX_HOST_HTTP_PORT).contains(&port) {
        return false;
    }
    let https = port - 5;
    let rtsp = port + 21;
    let is_service = |p: u16| (COMPANION_PORT..=PRIVATE_COMPANION_PORT).contains(&p);
    !is_service(port) && !is_service(https) && !is_service(rtsp)
}

#[no_mangle]
pub extern "C" fn pl_apple_host_port_valid(port: u16) -> i32 {
    i32::from(host_port_valid(port))
}

/// Formats a manual address + optional custom port, properly bracketing IPv6 literals.
pub fn format_manual_address(address: &str, port: &str) -> String {
    let addr = address.trim();
    let port = port.trim();
    if addr.is_empty() || port.is_empty() || addr.contains("://") {
        return addr.to_owned();
    }
    if addr.starts_with('[') && addr.ends_with(']') {
        return format!("{addr}:{port}");
    }
    if addr.find(':') != addr.rfind(':') && !addr.contains('[') {
        return format!("[{addr}]:{port}");
    }
    if !addr.contains(':') {
        return format!("{addr}:{port}");
    }
    addr.to_owned()
}

/// Formats a valid RFC 3986 `ssh://` URL, properly bracketing IPv6 literals, stripping ports & zone IDs.
pub fn format_ssh_url(address: &str) -> Option<String> {
    let trimmed = address.trim();
    if trimmed.is_empty() || trimmed.contains("://") {
        return None;
    }
    let host_only = if trimmed.starts_with('[') {
        let close = trimmed.find(']')?;
        let after = &trimmed[close + 1..];
        if !after.is_empty() {
            let port_str = after.strip_prefix(':')?;
            if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
        }
        &trimmed[1..close]
    } else if let Some((h, p)) = trimmed.split_once(':') {
        if p.contains(':') {
            trimmed
        } else {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            h
        }
    } else {
        trimmed
    };
    let bare = host_only.split('%').next().unwrap_or(host_only).trim();
    if bare.is_empty()
        || bare.eq_ignore_ascii_case("localhost")
        || bare
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | '?' | '#' | '@'))
    {
        return None;
    }
    if let Ok(ip) = bare.parse::<IpAddr>() {
        if ip.is_loopback() {
            return None;
        }
        return Some(match ip {
            IpAddr::V6(_) => format!("ssh://[{bare}]"),
            IpAddr::V4(_) => format!("ssh://{bare}"),
        });
    }
    if bare.contains(':') {
        return None;
    }
    Some(format!("ssh://{bare}"))
}

/// Parses `"2560x1440@120"` or `"2560X1440@120"` case-insensitively with strict positivity validation.
pub fn parse_live_mode(spec: &str) -> Option<(u32, u32, Option<u32>)> {
    let mut parts = spec.trim().split(['x', 'X', '@']);
    let w: u32 = parts.next()?.trim().parse().ok()?;
    let h: u32 = parts.next()?.trim().parse().ok()?;
    if w == 0 || h == 0 || w > 8192 || h > 8192 {
        return None;
    }
    let fps = match parts.next() {
        Some(raw) => {
            let f: u32 = raw.trim().parse().ok()?;
            if f == 0 || f > 480 {
                return None;
            }
            Some(f)
        }
        None => None,
    };
    if parts.next().is_some() {
        return None;
    }
    Some((w, h, fps))
}

#[no_mangle]
pub extern "C" fn pl_apple_sanitize_telemetry_double(value: f64) -> f64 {
    if value.is_finite() {
        value
    } else {
        0.0
    }
}

/// Returns true if a Bonjour-discovered candidate should be probed during paired route recovery
/// (fixes DHCP IP-change bug where `endpoint.port != saved.port` falsely dropped same-port IPs).
pub fn route_recovery_candidate_allowed(
    saved_host: &str,
    saved_port: u16,
    cand_host: &str,
    cand_port: u16,
) -> bool {
    !(saved_host.eq_ignore_ascii_case(cand_host) && saved_port == cand_port)
}

/// Case-insensitive HTTPS scheme check for QR invite links.
pub fn valid_qr_invite_url_prefix(url_without_fragment: &str) -> bool {
    let Some((scheme, rest)) = url_without_fragment.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let Some((authority, path)) = rest.split_once('/') else {
        return false;
    };
    !authority.is_empty()
        && !authority.contains('@')
        && !rest.contains('?')
        && path == "piulink/join"
}

// ---------------------------------------------------------------------------
// 4. Unified macOS & iOS Button / Action Registry
// ---------------------------------------------------------------------------

pub const MAC_WEB_ACTIONS: &[&str] = &[
    "about",
    "answer-cancel",
    "answer-confirm",
    "answer-once",
    "answer-password",
    "appearance",
    "apps",
    "back-routes",
    "cancel-startup",
    "choose-update-base",
    "clear-logs",
    "close",
    "connect",
    "copy-logs",
    "delete-route",
    "diagnostics",
    "disconnect-p2p",
    "disconnect-stream",
    "discover",
    "displays",
    "edit-address",
    "export-diagnostics-report",
    "export-skill",
    "history",
    "host",
    "host-access",
    "host-approval-allow",
    "host-approval-ignore",
    "host-approval-trust",
    "host-console",
    "host-disconnect-session",
    "host-displays",
    "host-invite-copy",
    "host-invite-disable",
    "host-invite-enable",
    "host-invite-rotate",
    "host-invite-view",
    "host-paired-revoke",
    "host-paired-revoke-all",
    "host-paired-toggle",
    "host-send-files",
    "host-settings",
    "host-settings-action",
    "host-toggle",
    "host-toggle-service",
    "host-trusted-devices",
    "host-trusted-refresh",
    "host-trusted-revoke",
    "key-mappings",
    "link",
    "live-command",
    "live-drawer",
    "live-stream-mode",
    "logs",
    "maximize",
    "menu",
    "minimize",
    "native-settings",
    "new",
    "open-app",
    "open-log-dir",
    "open-updates",
    "open-website",
    "paste",
    "pick-engine",
    "qr",
    "quit",
    "read-wake-mac",
    "refresh-apps",
    "refresh-displays",
    "refresh-logs",
    "remark",
    "remove",
    "rename-route",
    "reset-engine",
    "route-add",
    "route-rename",
    "route-select",
    "routes",
    "save-address",
    "save-custom-port",
    "save-found",
    "save-new",
    "save-remark",
    "save-settings",
    "save-wake-mac",
    "select",
    "select-display",
    "settings",
    "settings-scope",
    "ssh",
    "toggle-favorite",
    "transfer",
    "transfer-folder",
    "updates",
    "use-history",
    "wake",
];

pub const MAC_LIVE_AND_HOST_CMDS: &[&str] = &[
    "capture-output",
    "create-vdd",
    "create-virtual",
    "disconnect-stream",
    "mic-settings",
    "open-console",
    "open-inbox",
    "open-logs",
    "open-screen-access",
    "recheck-permissions",
    "refresh",
    "remove-device",
    "remove-vdd",
    "remove-virtual",
    "request-input-access",
    "save-host-port",
    "send-files",
    "set-auto-bitrate",
    "set-bitrate",
    "set-language",
    "set-mode",
    "set-password",
    "toggle-autostart",
    "toggle-compact",
    "toggle-cursor",
    "toggle-device",
    "toggle-fullscreen",
    "toggle-hud",
    "toggle-mic",
    "toggle-mute",
    "toggle-openssh",
    "toggle-public-direct",
    "toggle-session-guardian",
    "toggle-silentstart",
    "toggle-super-screen",
    "view-current-password",
];

pub const IOS_WEB_COMMANDS: &[&str] = &[
    "addManual",
    "cancelConnect",
    "cancelPairing",
    "connectDesktop",
    "launchApp",
    "loadApps",
    "openAssistant",
    "openDeviceRoutes",
    "openExternalUrl",
    "openFullSettings",
    "openHistory",
    "openLogs",
    "openSetupWizard",
    "openSsh",
    "openTailscale",
    "openUpdates",
    "quitRunningApp",
    "refreshDiscovery",
    "removeComputer",
    "requestOwnerApproval",
    "scanQr",
    "selectHost",
    "sendFile",
    "setPref",
    "setRemark",
    "submitAccessPassword",
    "wakeComputer",
];

#[no_mangle]
pub unsafe extern "C" fn pl_apple_mac_action_supported(action: *const c_char) -> i32 {
    if action.is_null() {
        return 0;
    }
    let Ok(name) = CStr::from_ptr(action).to_str() else {
        return 0;
    };
    i32::from(MAC_WEB_ACTIONS.contains(&name))
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_ios_command_supported(command: *const c_char) -> i32 {
    if command.is_null() {
        return 0;
    }
    let Ok(name) = CStr::from_ptr(command).to_str() else {
        return 0;
    };
    i32::from(IOS_WEB_COMMANDS.contains(&name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn key_mapping_preserves_auto_repeat_and_clears_stuck_modifiers() {
        let mut map = PlAppleKeyMapping::default();
        map.set(20, 27); // CapsLock -> Esc
        let first = map.on_event(0x08, true, 0, 0);
        let repeat = map.on_event(0x08, true, 0, 0);
        assert_eq!(first.send, 1);
        assert_eq!(repeat.send, 1);

        let mut map2 = PlAppleKeyMapping::default();
        map2.set(0xa2, 0x5b); // LCtrl -> LWin/Cmd
        assert_eq!(map2.on_event(0xa2, true, 0, 0).send, 1);
        assert_eq!(map2.on_event(0x43, true, 0, 0).modifiers & 0x08, 0x08);
        map2.clear_keys();
        assert_eq!(map2.on_event(0x43, true, 0, 0).modifiers & 0x08, 0);
    }

    #[test]
    fn video_timeline_never_underflows_on_backward_frame_number() {
        let mut tl = PlAppleVideoTimeline::default();
        tl.reset(60);
        let p1 = tl.submit_frame(100);
        assert_eq!(p1, 0);
        let p2 = tl.submit_frame(101);
        assert_eq!(p2, 16_666);
        tl.update_fps(120);
        // Out-of-order frame 99 after rebase must NOT underflow to ~2.27 years!
        let p3 = tl.submit_frame(99);
        assert_eq!(p3, 16_666);
    }

    #[test]
    fn host_port_and_manual_address_and_ssh_url_handle_ipv6_and_privileged_ports() {
        for p in 1024..=1028 {
            assert!(!host_port_valid(p));
        }
        assert!(host_port_valid(1029));
        assert!(host_port_valid(48989));
        assert!(!host_port_valid(48011));
        assert!(!host_port_valid(65515));

        assert_eq!(format_manual_address("fd00::1", "49000"), "[fd00::1]:49000");
        assert_eq!(format_manual_address("[fd00::1]", "49000"), "[fd00::1]:49000");
        assert_eq!(format_manual_address("192.168.1.10", "49000"), "192.168.1.10:49000");

        assert_eq!(format_ssh_url("fd00::1").as_deref(), Some("ssh://[fd00::1]"));
        assert_eq!(format_ssh_url("[fd00::1]:48989").as_deref(), Some("ssh://[fd00::1]"));
        assert_eq!(format_ssh_url("fe80::1%5").as_deref(), Some("ssh://[fe80::1]"));
        assert_eq!(format_ssh_url("192.168.1.50").as_deref(), Some("ssh://192.168.1.50"));
        assert_eq!(format_ssh_url("192.168.1.50:48989").as_deref(), Some("ssh://192.168.1.50"));
        assert!(format_ssh_url("https://atipiu.org/piulink/join#abc").is_none());
        assert!(format_ssh_url("127.0.0.1").is_none());
        assert!(format_ssh_url("::1").is_none());
        assert!(format_ssh_url("0:0:0:0:0:0:0:1").is_none());
    }

    #[test]
    fn live_mode_telemetry_qr_and_route_recovery_edge_cases() {
        assert_eq!(parse_live_mode("2560X1440@120"), Some((2560, 1440, Some(120))));
        assert_eq!(parse_live_mode("2560x1440"), Some((2560, 1440, None)));
        assert_eq!(parse_live_mode("0x0@0"), None);
        assert_eq!(parse_live_mode("-1920x1080@60"), None);

        assert_eq!(pl_apple_sanitize_telemetry_double(f64::NAN), 0.0);
        assert_eq!(pl_apple_sanitize_telemetry_double(f64::INFINITY), 0.0);
        assert_eq!(pl_apple_sanitize_telemetry_double(59.94), 59.94);

        assert!(valid_qr_invite_url_prefix("HTTPS://atipiu.org:8443/piulink/join"));
        assert!(!valid_qr_invite_url_prefix("https://user@evil.example/piulink/join"));

        assert!(route_recovery_candidate_allowed("192.168.1.10", 48989, "192.168.1.42", 48989));
        assert!(!route_recovery_candidate_allowed("192.168.1.10", 48989, "192.168.1.10", 48989));
    }

    #[test]
    fn all_macos_and_ios_buttons_are_registered_and_non_empty() {
        assert_eq!(MAC_WEB_ACTIONS.len(), 96);
        assert_eq!(MAC_LIVE_AND_HOST_CMDS.len(), 36);
        assert_eq!(IOS_WEB_COMMANDS.len(), 27);
        for action in MAC_WEB_ACTIONS {
            let c = CString::new(*action).unwrap();
            assert_eq!(unsafe { pl_apple_mac_action_supported(c.as_ptr()) }, 1);
        }
        for cmd in IOS_WEB_COMMANDS {
            let c = CString::new(*cmd).unwrap();
            assert_eq!(unsafe { pl_apple_ios_command_supported(c.as_ptr()) }, 1);
        }
        let bogus = CString::new("nonexistent-button").unwrap();
        assert_eq!(unsafe { pl_apple_mac_action_supported(bogus.as_ptr()) }, 0);
        assert_eq!(unsafe { pl_apple_ios_command_supported(bogus.as_ptr()) }, 0);
    }
}
