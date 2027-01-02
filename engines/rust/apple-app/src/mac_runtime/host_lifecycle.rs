use super::awdl::{awdl_flag_path, spawn_awdl_toggle};
use super::host_ipc::{append_disk_log, handle_host_stdout_line, redact_log_line, CaptureDisplayJson};
use super::paths::{
    current_app_install_check, file_inbox_dir, home_dir, host_profile_dir, local_machine_name,
    local_rfc1918_ipv4s, resolved_app_bundle_path_for_launch_agent, run_bounded_cmd,
};
use super::persistence::{
    evaluate_host_onboarding_first_install, load_custom_port, load_hosts_json, load_notices_state,
    load_rendezvous_servers, read_host_audio_sink, read_host_port,
    read_host_super_screen_isolate,
};
use super::MacRuntime;
use crate::state::AppleAppState;
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::str::FromStr;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

const MIN_MACOS_HOST_MAJOR_VERSION: u32 = 13;
const SECURITY_PRIVACY_LOCTABLE_PATH: &str =
    "/System/Library/ExtensionKit/Extensions/SecurityPrivacyExtension.appex/Contents/Resources/Localizable.loctable";

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedPermissionsSnapshot {
    screen_access_allowed: bool,
    input_access_allowed: bool,
    screen_access_status: String,
    input_access_status: String,
}

pub(crate) fn is_launched_as_app_bundle() -> bool {
    std::env::var("XPC_SERVICE_NAME")
        .unwrap_or_default()
        .starts_with("application.")
        && std::env::var("__CFBundleIdentifier")
            .map(|id| id.starts_with("labs.atipiu.piulink"))
            .unwrap_or(false)
}

pub(crate) fn loctable_bytes_indicate_protection_override(bytes: &[u8]) -> bool {
    const NEEDLE: &[u8] = b"ACCESSIBILITY_ADD_BYPASS";
    bytes.windows(NEEDLE.len()).any(|w| w == NEEDLE)
}

pub(crate) fn detect_macos_protection_override_ui(major_version: Option<u32>) -> bool {
    static CACHED: OnceLock<bool> = OnceLock::new();
    *CACHED.get_or_init(|| {
        if let Ok(bytes) = fs::read(SECURITY_PRIVACY_LOCTABLE_PATH) {
            return loctable_bytes_indicate_protection_override(&bytes);
        }
        major_version.unwrap_or(0) >= 27
    })
}

fn permissions_snapshot_path() -> PathBuf {
    host_profile_dir().join("permissions_snapshot.json")
}

fn save_permissions_snapshot(state: &AppleAppState) {
    if !is_launched_as_app_bundle() {
        return;
    }
    let dir = host_profile_dir();
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let snap = PersistedPermissionsSnapshot {
        screen_access_allowed: state.host_settings.screen_access_allowed,
        input_access_allowed: state.host_settings.input_access_allowed,
        screen_access_status: state.host_settings.screen_access_status.clone(),
        input_access_status: state.host_settings.input_access_status.clone(),
    };
    if let Ok(bytes) = serde_json::to_vec(&snap) {
        let _ = fs::write(permissions_snapshot_path(), bytes);
    }
}

fn load_permissions_snapshot() -> Option<PersistedPermissionsSnapshot> {
    let bytes = fs::read(permissions_snapshot_path()).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub(crate) fn parse_macos_major_version(version_str: &str) -> Option<u32> {
    let first = version_str.trim().split('.').next()?.trim();
    first.parse::<u32>().ok()
}

fn detect_macos_product_version() -> Option<String> {
    let out = Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let ver = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!ver.is_empty()).then_some(ver)
}

pub(crate) fn macos_host_unsupported_reason(version_str: &str) -> Option<String> {
    let major = parse_macos_major_version(version_str)?;
    if major < MIN_MACOS_HOST_MAJOR_VERSION {
        Some(format!(
            "macOS 被控端需要 macOS 13.0 及以上版本（ScreenCaptureKit），当前系统为 macOS {version_str}，仅支持作为主控端连接其他设备。"
        ))
    } else {
        None
    }
}

pub(crate) fn evaluate_tcc_desync_warning(
    screen_allowed: bool,
    input_allowed: bool,
    display_count: Option<usize>,
) -> Option<String> {
    if screen_allowed && display_count == Some(0) {
        return Some(
            "录屏权限已勾选但采集组件（labs.atipiu.piulink.mac.capture）未获取到显示器，可能存在多组件 TCC 签名失步；请点击「重置权限」后退出应用并在系统设置重新勾选 PiuLink。"
                .into(),
        );
    }
    if !screen_allowed && input_allowed {
        return Some(
            "未授权（辅助功能已授权但录屏权限失步，可能导致仅能操控键鼠却看不到应用窗口；请重置 TCC 权限并在系统设置重新勾选 PiuLink 后重启应用）"
                .into(),
        );
    }
    None
}

fn write_export_with_fallback(
    primary_dir: &Path,
    fallback_dir: &Path,
    filename: &str,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    if fs::create_dir_all(primary_dir).is_ok() {
        let primary_path = primary_dir.join(filename);
        if fs::write(&primary_path, bytes).is_ok() {
            return Ok(primary_path);
        }
    }
    fs::create_dir_all(fallback_dir)
        .map_err(|e| format!("创建回退导出目录 {} 失败：{e}", fallback_dir.display()))?;
    let fallback_path = fallback_dir.join(filename);
    fs::write(&fallback_path, bytes)
        .map_err(|e| format!("写入导出文件 {} 失败：{e}", fallback_path.display()))?;
    Ok(fallback_path)
}

pub fn installed_app_version() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent()?.parent().map(|d| d.join("Info.plist")))
        .and_then(|plist| fs::read_to_string(plist).ok())
        .and_then(|text| {
            let key = "<key>CFBundleShortVersionString</key>";
            let after = text.split_once(key)?.1;
            let s = after.split_once("<string>")?.1;
            Some(s.split_once("</string>")?.0.trim().to_string())
        })
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

impl MacRuntime {
    pub fn init_state(&mut self, state: &mut AppleAppState) {
        let should_show_first_install_onboarding =
            !state.is_ios && !state.app_store && evaluate_host_onboarding_first_install();

        state.version = installed_app_version();
        if !state.app_store && !state.is_ios {
            if let Some(bin) = self.paths.direct_bin.clone() {
                let installed = state.version.clone();
                let shared = Arc::clone(&self.shared);
                thread::spawn(move || {
                    if let Ok(Some(release)) = MacRuntime::check_updates_with(&bin, &installed) {
                        if !release.sha256.is_empty() {
                            let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
                            g.startup_update = Some(release);
                            g.dirty = true;
                        }
                    }
                });
            }
        }
        let name = local_machine_name();
        state.machine_name = name.clone();
        state.host_summary.machine_name = name;
        let macos_ver_str = detect_macos_product_version();
        let macos_major = macos_ver_str.as_deref().and_then(parse_macos_major_version);
        state.host_settings.macos_major_version = macos_major.unwrap_or(0);
        state.host_settings.macos_protection_override_ui =
            detect_macos_protection_override_ui(macos_major);
        let macos_unsupported = macos_ver_str
            .as_deref()
            .and_then(macos_host_unsupported_reason);

        state.host_settings.installed = self.paths.host_bin.exists();
        state.host_summary.available = self.paths.host_bin.exists() && macos_unsupported.is_none();
        state.host_summary.can_start =
            self.paths.host_bin.exists() && self.paths.capture_bin.exists() && macos_unsupported.is_none();
        state.host_settings.inbox_path = file_inbox_dir().display().to_string();

        let port = read_host_port(&host_profile_dir());
        state.host_settings.port = port;
        state.host_settings.custom_port_enabled = port != 48989;
        state.host_settings.custom_port = (port != 48989).then_some(port);
        state.host_settings.audio_sink = read_host_audio_sink(&host_profile_dir());
        state.host_settings.super_screen_isolate =
            read_host_super_screen_isolate(&host_profile_dir());
        state.host_settings.session_guardian = std::fs::read(host_profile_dir().join("session-guardian.json"))
            .ok().and_then(|bytes| serde_json::from_slice::<bool>(&bytes).ok()).unwrap_or(true);
        let awdl_flag = awdl_flag_path().exists();
        state.host_settings.awdl_suppress_enabled = awdl_flag;
        if let Ok(mut g) = self.shared.lock() {
            g.awdl_suppress_enabled = awdl_flag;
        }

        let local_ips = local_rfc1918_ipv4s();
        state.host_settings.addresses = if local_ips.is_empty() {
            vec![format!("127.0.0.1:{port}")]
        } else {
            local_ips.iter().map(|ip| format!("{ip}:{port}")).collect()
        };
        state.host_settings.auto_start = self.has_auto_start();

        // Probe helpers (non-fatal if absent or denied)
        self.probe_helpers(state);

        // Load persisted hosts.json, rendezvous_servers.json, client custom_port.json, and notices.json
        load_hosts_json(state);
        state.rendezvous_servers = load_rendezvous_servers();
        state.custom_port = load_custom_port();
        let (dismissed_announcements, skipped_update_version) = load_notices_state();
        state.dismissed_announcements = dismissed_announcements;
        state.skipped_update_version = skipped_update_version;

        // Auto-start PiuLinkHost if available
        if let Some(reason) = macos_unsupported {
            state.host_settings.running = false;
            state.host_summary.error = Some(reason);
        } else if state.host_summary.can_start {
            if let Err(e) = self.start_host(port, &state.machine_name) {
                state.host_summary.error = Some(e);
                state.host_settings.running = false;
            } else {
                state.host_summary.error = None;
                state.host_settings.running = true;
                self.restore_host_access_and_p2p(state);
            }
        } else {
            state.host_settings.running = false;
            state.host_summary.error = Some("未找到 PiuLinkHost 或 PiuLinkCapture 组件。".into());
        }

        if should_show_first_install_onboarding {
            state.modal = Some("host-onboarding".into());
            state.host_onboarding_allow_skip = true;
        }
    }

    pub fn check_app_install_location(&self, state: &mut AppleAppState) {
        let (has_issue, warning, bundle_path) = current_app_install_check();
        state.host_settings.app_translocated = has_issue;
        state.host_settings.app_install_warning = warning;
        state.host_settings.app_bundle_path = bundle_path;
    }

    pub fn check_screen_access(&mut self, prompt: bool, state: &mut AppleAppState) -> bool {
        if let Some(ver) = detect_macos_product_version() {
            if let Some(reason) = macos_host_unsupported_reason(&ver) {
                state.host_settings.screen_access_allowed = false;
                state.host_settings.screen_access_status = format!(
                    "系统版本不支持（当前 macOS {ver}，被控端需 macOS 13+ ScreenCaptureKit）"
                );
                state.host_summary.can_start = false;
                state.host_summary.error = Some(reason);
                return false;
            }
        }
        let was_allowed = state.host_settings.screen_access_allowed;
        let arg = if prompt { "--screen-access-request" } else { "--screen-access" };
        let allowed = run_bounded_cmd(&self.paths.capture_bin, &[arg], Duration::from_secs(4))
            .map(|out| out.trim().eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        state.host_settings.screen_access_allowed = allowed;
        state.host_settings.screen_access_status = if allowed {
            "已授权".into()
        } else {
            "未授权".into()
        };
        save_permissions_snapshot(state);
        if allowed && !was_allowed {
            let running = self
                .shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .ready;
            let port = state.host_settings.port;
            let machine_name = state.machine_name.clone();
            if running {
                self.stop_host();
            }
            if (running || state.host_summary.can_start)
                && self.start_host(port, &machine_name).is_ok()
            {
                state.host_settings.running = true;
                state.host_summary.error = None;
                self.restore_host_access_and_p2p(state);
            }
            state.toast = Some(
                "屏幕录制权限已授权，被控服务与 P2P 已自动就绪；若仍黑屏，请点击系统提示的「退出并重新打开」刷新采集令牌。"
                    .into(),
            );
        }
        allowed
    }

    pub fn check_input_access(&mut self, prompt: bool, state: &mut AppleAppState) -> bool {
        let was_allowed = state.host_settings.input_access_allowed;
        // Always probe via a fresh PiuLinkHost subprocess so macOS SkyLight does not return
        // a stale in-process cached `false` from CGPreflightPostEventAccess() after the user
        // grants Accessibility permission while PiuLinkHost is already running.
        let allowed = self.probe_input_access_cli(prompt);
        state.host_settings.input_access_allowed = allowed;
        state.host_settings.input_access_status = if allowed {
            "已授权".into()
        } else {
            "未授权（仅可观看）".into()
        };
        save_permissions_snapshot(state);
        if allowed && !was_allowed {
            let running = self
                .shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .ready;
            let port = state.host_settings.port;
            let machine_name = state.machine_name.clone();
            if running {
                self.stop_host();
            }
            if (running || state.host_summary.can_start)
                && self.start_host(port, &machine_name).is_ok()
            {
                state.host_settings.running = true;
                state.host_summary.error = None;
                self.restore_host_access_and_p2p(state);
            }
        }
        allowed
    }

    /// Refresh device access, virtual displays, and ensure P2P invite is active whenever password is set.
    pub fn restore_host_access_and_p2p(&mut self, state: &mut AppleAppState) {
        let _ = self.refresh_device_access(state);
        let _ = self.refresh_invite_state(state);
        let _ = self.list_host_virtual_displays(state);
        if state.host_settings.has_password && !state.host_settings.invite_enabled {
            let _ = self.create_invite(state);
        }
        if state.host_settings.has_password {
            state.host_settings.allow_public_direct = true;
            state.host_settings.public_direct = true;
        }
    }

    fn probe_input_access_cli(&self, prompt: bool) -> bool {
        let arg = if prompt { "--input-access-request" } else { "--input-access" };
        run_bounded_cmd(&self.paths.host_bin, &[arg], Duration::from_secs(4))
            .map(|out| out.trim().eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    }

    pub fn reset_tcc_permissions(&mut self, state: &mut AppleAppState) -> Result<String, String> {
        let was_running = self
            .shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ready;
        self.stop_host();

        // Clear Gatekeeper quarantine attribute on the active PiuLink.app bundle if present
        // to avoid App Translocation mismatch when the user re-opens or re-authorizes.
        let mut notes: Vec<String> = Vec::new();
        let active_bundle = super::paths::resolved_app_bundle_path_for_launch_agent();
        let app_bundle = Path::new(&active_bundle);
        if app_bundle.exists() {
            match Command::new("/usr/bin/xattr")
                .args(["-dr", "com.apple.quarantine"])
                .arg(app_bundle)
                .output()
            {
                Ok(out) if !out.status.success() => {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                    eprintln!("[piulink-mac] xattr quarantine clear failed: {stderr}");
                    notes.push("清除隔离属性失败".into());
                }
                Err(err) => {
                    eprintln!("[piulink-mac] xattr invocation failed: {err}");
                    notes.push(format!("无法调用 xattr：{err}"));
                }
                _ => {}
            }
        }

        const RESET_TARGETS: &[(&str, &str)] = &[
            ("ScreenCapture", "labs.atipiu.piulink.mac"),
            ("Accessibility", "labs.atipiu.piulink.mac"),
            ("PostEvent", "labs.atipiu.piulink.mac"),
            ("ScreenCapture", "labs.atipiu.piulink.mac.host"),
            ("Accessibility", "labs.atipiu.piulink.mac.host"),
            ("PostEvent", "labs.atipiu.piulink.mac.host"),
            ("ScreenCapture", "labs.atipiu.piulink.mac.capture"),
        ];
        let mut cleared = 0usize;
        let mut failed_primary: Vec<String> = Vec::new();
        let mut failed_helper: Vec<String> = Vec::new();
        for (service, bundle_id) in RESET_TARGETS {
            let is_primary = *bundle_id == "labs.atipiu.piulink.mac";
            let ok = Command::new("/usr/bin/tccutil")
                .args(["reset", service, bundle_id])
                .output()
                .is_ok_and(|out| out.status.success());
            if ok {
                cleared += 1;
            } else if is_primary {
                failed_primary.push(format!("{service} ({bundle_id})"));
            } else {
                failed_helper.push(format!("{service} ({bundle_id})"));
            }
        }

        if was_running || state.host_summary.can_start {
            let port = state.host_settings.port;
            let machine_name = state.machine_name.clone();
            match self.start_host(port, &machine_name) {
                Ok(()) => {
                    state.host_settings.running = true;
                    state.host_summary.error = None;
                }
                Err(err) => {
                    state.host_settings.running = false;
                    let msg = format!("重置后重启主机失败：{err}");
                    eprintln!("[piulink-mac] {msg}");
                    state.host_summary.error = Some(msg.clone());
                    notes.push(msg);
                }
            }
        }

        self.probe_helpers(state);
        // Immediately re-register PiuLink (`labs.atipiu.piulink.mac`) with macOS TCC so that
        // `PiuLink` appears right away in `录屏与系统录音` (and `辅助功能` / `系统与 App 保护覆盖` -> `最近请求`)
        // instead of opening an empty list or leaving only stale path-based records visible.
        if !state.host_settings.app_translocated {
            let _ = self.check_screen_access(true, state);
            let _ = self.check_input_access(true, state);
            self.refresh_diagnostics_summary(state);
        }
        if cleared == 0 {
            return Err("执行 tccutil 重置失败，请打开「终端」手动运行 tccutil reset ScreenCapture labs.atipiu.piulink.mac。".into());
        }
        if !failed_primary.is_empty() {
            return Err(format!(
                "主应用权限记录未全部重置（失败：{}；已重置 {cleared}/{} 项）。请在系统设置中核对并重新授权。",
                failed_primary.join("、"),
                RESET_TARGETS.len()
            ));
        }
        let mut msg = if failed_helper.is_empty() {
            format!("已清空全部 {cleared}/{} 项权限记录（录屏 / 辅助功能 / PostEvent），请在系统设置中重新勾选 PiuLink 并重开应用。", RESET_TARGETS.len())
        } else {
            format!(
                "已重置主应用权限记录（共 {cleared}/{} 项成功，辅助组件未重置：{}），请在系统设置中重新勾选 PiuLink。",
                RESET_TARGETS.len(),
                failed_helper.join("、")
            )
        };
        if !notes.is_empty() {
            msg.push_str(&format!("（注意：{}）", notes.join("；")));
        }
        Ok(msg)
    }

    pub fn refresh_diagnostics_summary(&self, state: &mut AppleAppState) {
        let host_state = if state.host_settings.running {
            format!("运行中 (端口 {})", state.host_settings.port)
        } else if let Some(ref err) = state.host_summary.error {
            format!("未运行 ({err})")
        } else {
            "未运行".into()
        };
        let screen = if state.host_settings.screen_access_allowed { "已授权" } else { "未授权" };
        let input = if state.host_settings.input_access_allowed { "已授权" } else { "未授权" };
        let install_note = if state.host_settings.app_translocated {
            " · 安装路径：需移入 /Applications"
        } else {
            ""
        };
        let receipt_suffix = state
            .diagnostics_summary
            .find(" · 最近上传回执：")
            .map(|idx| state.diagnostics_summary[idx..].to_owned())
            .unwrap_or_default();
        state.diagnostics_summary = format!(
            "macOS 主机：{host_state} · 录屏权限：{screen} · 辅助功能：{input}{install_note}{receipt_suffix}"
        );
    }

    pub fn ensure_host_log_file(&self) -> PathBuf {
        let dir = home_dir().join("Library/Logs/PiuLink");
        let _ = fs::create_dir_all(&dir);
        let file = dir.join("host.log");
        if !file.exists() {
            let _ = fs::write(&file, "");
        }
        file
    }

    pub fn poll_missing_permissions(&mut self, state: &mut AppleAppState) -> bool {
        let prev_screen = state.host_settings.screen_access_allowed;
        let prev_input = state.host_settings.input_access_allowed;
        if !prev_screen {
            let _ = self.check_screen_access(false, state);
        }
        if !prev_input {
            let _ = self.check_input_access(false, state);
        }
        let changed = state.host_settings.screen_access_allowed != prev_screen
            || state.host_settings.input_access_allowed != prev_input;
        if changed {
            self.refresh_diagnostics_summary(state);
        }
        changed
    }

    pub fn probe_readonly_snapshot(&mut self, state: &mut AppleAppState) {
        let name = local_machine_name();
        state.machine_name = name.clone();
        state.host_summary.machine_name = name;
        let macos_ver_str = detect_macos_product_version();
        let macos_major = macos_ver_str.as_deref().and_then(parse_macos_major_version);
        state.host_settings.macos_major_version = macos_major.unwrap_or(0);
        state.host_settings.macos_protection_override_ui =
            detect_macos_protection_override_ui(macos_major);
        let macos_unsupported = macos_ver_str
            .as_deref()
            .and_then(macos_host_unsupported_reason);

        state.host_settings.installed = self.paths.host_bin.exists();
        state.host_summary.available = self.paths.host_bin.exists() && macos_unsupported.is_none();
        state.host_summary.can_start =
            self.paths.host_bin.exists() && self.paths.capture_bin.exists() && macos_unsupported.is_none();
        state.host_settings.inbox_path = file_inbox_dir().display().to_string();

        let port = read_host_port(&host_profile_dir());
        state.host_settings.port = port;
        state.host_settings.custom_port_enabled = port != 48989;
        state.host_settings.custom_port = (port != 48989).then_some(port);
        state.host_settings.audio_sink = read_host_audio_sink(&host_profile_dir());
        state.host_settings.super_screen_isolate =
            read_host_super_screen_isolate(&host_profile_dir());
        state.host_settings.session_guardian = std::fs::read(host_profile_dir().join("session-guardian.json"))
            .ok().and_then(|bytes| serde_json::from_slice::<bool>(&bytes).ok()).unwrap_or(true);
        state.host_settings.awdl_suppress_enabled = awdl_flag_path().exists();
        state.host_settings.auto_start = self.has_auto_start();

        if is_launched_as_app_bundle() {
            self.probe_helpers(state);
        } else {
            // Avoid invoking CGPreflightScreenCaptureAccess() / AXIsProcessTrusted() from an
            // unbundled CLI / SSH parent process, which both returns false negatives under
            // sshd-keygen-wrapper and pollutes macOS Screen Recording TCC with a path-based
            // `piulink-mac` Unix executable record.
            self.check_app_install_location(state);
            if let Some(snap) = load_permissions_snapshot() {
                state.host_settings.screen_access_allowed = snap.screen_access_allowed;
                state.host_settings.input_access_allowed = snap.input_access_allowed;
                state.host_settings.screen_access_status = snap.screen_access_status;
                state.host_settings.input_access_status = snap.input_access_status;
            } else {
                state.host_settings.screen_access_allowed = false;
                state.host_settings.input_access_allowed = false;
                state.host_settings.screen_access_status =
                    "待在桌面会话确认（请通过 PiuLink.app 图形界面核验）".into();
                state.host_settings.input_access_status =
                    "待在桌面会话确认（请通过 PiuLink.app 图形界面核验）".into();
            }
            self.refresh_diagnostics_summary(state);
        }
        load_hosts_json(state);
        state.rendezvous_servers = load_rendezvous_servers();
        state.custom_port = load_custom_port();
    }

    pub fn export_skill_zip(&self) -> Result<PathBuf, String> {
        let primary = home_dir().join("Downloads");
        let fallback = home_dir().join("Library/Logs/PiuLink");
        write_export_with_fallback(
            &primary,
            &fallback,
            "piulink-diagnose-skill.zip",
            &crate::cli::build_portable_skill_zip(),
        )
    }

    pub fn export_diagnostics_report(&self, state: &AppleAppState) -> Result<PathBuf, String> {
        let primary = home_dir().join("Downloads");
        let fallback = home_dir().join("Library/Logs/PiuLink");
        let logs = self.read_recent_logs();
        let report = format!(
            "# PiuLink macOS 脱敏诊断摘要\n\n             - 机器名称：{}\n             - 安装路径：{}\n             - 路径异常 / App Translocation：{}\n             - 主机状态：{}\n             - 监听端口：{}\n             - 录屏权限：{}\n             - 辅助功能：{}\n             - 最近错误：{}\n\n             ## 最近日志\n\n```text\n{}\n```\n",
            state.machine_name,
            if state.host_settings.app_bundle_path.is_empty() {
                "未知"
            } else {
                &state.host_settings.app_bundle_path
            },
            if state.host_settings.app_translocated { "是（建议移入 /Applications 并清除隔离属性）" } else { "否" },
            if state.host_settings.running { "运行中" } else { "未运行" },
            state.host_settings.port,
            state.host_settings.screen_access_status,
            state.host_settings.input_access_status,
            state.host_summary.error.as_deref().unwrap_or("无"),
            if logs.trim().is_empty() { "（暂无日志）" } else { logs.trim() },
        );
        let redacted = redact_diagnostics_text(&report);
        write_export_with_fallback(
            &primary,
            &fallback,
            "PiuLink-Diagnostics-Report.md",
            redacted.as_bytes(),
        )
    }

    pub fn build_diagnostics_upload_payload_for_state(
        &self,
        state: &AppleAppState,
        user_description: Option<&str>,
    ) -> String {
        let now_sec = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let raw_logs = self.read_recent_logs();
        let redacted_lines: Vec<String> = raw_logs
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(redact_diagnostics_text)
            .collect();
        let summary_raw = format!(
            "macos host={} port={} screen={} input={} translocated={} err={}",
            if state.host_settings.running { "running" } else { "stopped" },
            state.host_settings.port,
            if state.host_settings.screen_access_allowed { "ok" } else { "denied" },
            if state.host_settings.input_access_allowed { "ok" } else { "denied" },
            state.host_settings.app_translocated,
            state.host_summary.error.as_deref().unwrap_or("none"),
        );
        let redacted_summary = redact_diagnostics_text(&summary_raw);
        let redacted_desc = user_description
            .map(redact_diagnostics_text)
            .unwrap_or_default();
        crate::actions::helpers::build_mac_diagnostics_upload_payload(
            now_sec,
            &state.version,
            &redacted_desc,
            &redacted_summary,
            &redacted_lines,
        )
    }

    pub fn upload_diagnostics_payload_json(payload_json: &str) -> Result<String, String> {
        let mut last_err = "无法连接诊断服务器".to_owned();
        for endpoint in crate::actions::helpers::DEFAULT_MAC_DIAGNOSTICS_ENDPOINTS {
            let mut child = match Command::new("/usr/bin/curl")
                .args([
                    "-sS",
                    "--connect-timeout",
                    "6",
                    "--max-time",
                    "15",
                    "-X",
                    "POST",
                    "-H",
                    "Content-Type: application/json",
                    "-H",
                    "User-Agent: PiuLink-macOS-Diag",
                    "--data-binary",
                    "@-",
                    "-w",
                    "\n__STATUS:%{http_code}",
                    endpoint,
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
            {
                Ok(c) => c,
                Err(e) => {
                    last_err = format!("启动 curl 失败：{e}");
                    continue;
                }
            };
            if let Some(mut stdin) = child.stdin.take() {
                if let Err(e) = stdin.write_all(payload_json.as_bytes()) {
                    let _ = child.kill();
                    let _ = child.wait();
                    last_err = format!("写入诊断载荷失败：{e}");
                    continue;
                }
            }
            let out = match child.wait_with_output() {
                Ok(o) => o,
                Err(e) => {
                    last_err = format!("等待诊断上传返回失败：{e}");
                    continue;
                }
            };
            let stdout = String::from_utf8_lossy(&out.stdout);
            let (body_part, status_code) = match stdout.rsplit_once("\n__STATUS:") {
                Some((b, code)) => (b.trim(), code.trim().parse::<u16>().unwrap_or(0)),
                None => (stdout.trim(), 0),
            };
            if out.status.success() && (200..300).contains(&status_code) {
                match crate::actions::helpers::parse_diagnostics_receipt(body_part) {
                    Ok(receipt) => return Ok(receipt),
                    Err(e) => last_err = e,
                }
            } else if status_code == 429 {
                return Err("提交过于频繁，请稍后重试。".to_owned());
            } else if crate::actions::helpers::is_non_retryable_diagnostics_http_status(status_code)
            {
                let detail: String = body_part.chars().take(160).collect();
                return Err(if detail.is_empty() {
                    format!("诊断服务器返回 HTTP {status_code}")
                } else {
                    format!("诊断服务器返回 HTTP {status_code}：{detail}")
                });
            } else if status_code > 0 {
                let detail: String = body_part.chars().take(160).collect();
                last_err = if detail.is_empty() {
                    format!("诊断服务器返回 HTTP {status_code}")
                } else {
                    format!("诊断服务器返回 HTTP {status_code}：{detail}")
                };
            } else {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                last_err = if stderr.is_empty() {
                    "网络异常，诊断摘要上传失败".to_owned()
                } else {
                    format!("网络异常：{stderr}")
                };
            }
        }
        Err(last_err)
    }

    pub fn upload_diagnostics_report(
        &self,
        state: &AppleAppState,
        user_description: Option<&str>,
    ) -> Result<String, String> {
        let payload_json = self.build_diagnostics_upload_payload_for_state(state, user_description);
        Self::upload_diagnostics_payload_json(&payload_json)
    }

    pub fn start_background_diagnostics_upload(
        &self,
        state: &AppleAppState,
        user_description: Option<&str>,
        paired_target_raw: Option<String>,
    ) -> bool {
        {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            if g.diagnostics_upload_in_flight {
                return false;
            }
            g.diagnostics_upload_in_flight = true;
            g.diagnostics_upload_result = None;
        }
        let payload_json = self.build_diagnostics_upload_payload_for_state(state, user_description);
        let shared = Arc::clone(&self.shared);
        let active = self.active_companion.clone();
        thread::Builder::new()
            .name("piulink-mac-diag-upload".into())
            .spawn(move || {
                let res = Self::upload_diagnostics_payload_json(&payload_json);
                if let Ok(ref receipt) = res {
                    let peer = active.or_else(|| {
                        let target = paired_target_raw.as_deref()?.trim();
                        if target.is_empty() || target.contains("://")
                            || super::discovery::is_self_host_address(target)
                        {
                            return None;
                        }
                        let pin = super::stream::lookup_stream_pinned_host(None, Some(target))?;
                        Some(crate::client_companion::CompanionTarget {
                            host: super::discovery::extract_host_from_target(target).to_owned(),
                            port: super::stream::resolve_companion_port_for_target(target),
                            pin,
                        })
                    });
                    if let Some(peer) = peer {
                        let _ = crate::client_companion::companion_diagnostics_upload(&peer, receipt);
                    }
                }
                let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
                g.diagnostics_upload_in_flight = false;
                g.diagnostics_upload_result = Some(res);
                g.dirty = true;
            })
            .ok();
        true
    }

    pub fn take_diagnostics_upload_result(&self) -> Option<Result<String, String>> {
        let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        g.diagnostics_upload_result.take()
    }

    pub fn probe_helpers(&mut self, state: &mut AppleAppState) {
        let ssh_loaded = run_bounded_cmd(
            Path::new("/bin/launchctl"), &["print", "system/com.openssh.sshd"], Duration::from_secs(2),
        ).is_ok();
        state.host_settings.open_ssh_running = ssh_loaded;
        state.host_settings.open_ssh_enabled = ssh_loaded;
        state.host_settings.open_ssh_status = if ssh_loaded {
            "系统已加载远程登录服务，SSH 登录仍需系统账户授权。".into()
        } else {
            "未检测到远程登录服务。可在系统设置的共享页面确认。".into()
        };
        let macos_major = detect_macos_product_version()
            .as_deref()
            .and_then(parse_macos_major_version);
        state.host_settings.macos_major_version = macos_major.unwrap_or(0);
        state.host_settings.macos_protection_override_ui =
            detect_macos_protection_override_ui(macos_major);
        self.check_app_install_location(state);
        let screen_allowed = self.check_screen_access(false, state);
        let mut display_count: Option<usize> = None;
        if screen_allowed {
            if let Ok(out) = run_bounded_cmd(&self.paths.capture_bin, &["--list-displays"], Duration::from_secs(4)) {
                if let Ok(displays) = serde_json::from_str::<Vec<CaptureDisplayJson>>(out.trim()) {
                    display_count = Some(displays.len());
                    if !displays.is_empty() {
                        state.host_settings.screen_access_status = format!("已授权（{} 个显示器）", displays.len());
                    }
                }
            }
        }
        let input_allowed = self.check_input_access(false, state);
        if state.host_summary.can_start {
            if let Some(desync_warning) =
                evaluate_tcc_desync_warning(screen_allowed, input_allowed, display_count)
            {
                state.host_settings.screen_access_status = desync_warning;
            }
        }
        if let Ok(out) = run_bounded_cmd(&self.paths.virtual_display_bin, &["--check"], Duration::from_secs(3)) {
            let available = !out.contains("\"available\":false");
            state.host_settings.can_create_virtual_display = available;
            state.host_settings.virtual_display_status = if available {
                "支持虚拟显示器（最高 240Hz）".into()
            } else {
                "当前系统不支持虚拟显示器".into()
            };
        }
        if !state.live_stream.active {
            state.live_stream.mic_available = self.paths.mic_capture_bin.exists();
        }
        if let Ok(out) = run_bounded_cmd(&self.paths.microphone_bin, &["--list"], Duration::from_secs(3)) {
            if let Ok(list) = serde_json::from_str::<Vec<serde_json::Value>>(out.trim()) {
                let names: Vec<String> = list
                    .iter()
                    .filter_map(|item| {
                        item.get("name")
                            .and_then(serde_json::Value::as_str)
                            .or_else(|| item.get("uid").and_then(serde_json::Value::as_str))
                            .map(|s| s.trim().to_owned())
                            .filter(|s| !s.is_empty())
                    })
                    .collect();
                if !names.is_empty() {
                    let joined = names.join("、");
                    state.host_settings.virtual_mic_installed = true;
                    state.host_settings.virtual_speaker_installed = true;
                    state.host_settings.microphone_status = format!("已就绪（{joined}）");
                    state.host_settings.virtual_speaker_status = format!("已就绪（{joined}）");
                } else {
                    state.host_settings.virtual_mic_installed = false;
                    state.host_settings.virtual_speaker_installed = false;
                    state.host_settings.microphone_status =
                        "未安装虚拟音频驱动（推荐安装 BlackHole 2ch 或 VB-Cable）".into();
                    state.host_settings.virtual_speaker_status =
                        "未安装虚拟音频输出驱动（推荐安装 BlackHole 2ch 或 VB-Cable）".into();
                }
            } else {
                state.host_settings.virtual_mic_installed = false;
                state.host_settings.virtual_speaker_installed = false;
                state.host_settings.microphone_status = out.trim().to_owned();
                state.host_settings.virtual_speaker_status =
                    "未检测到虚拟音频输出驱动（推荐安装 BlackHole 2ch 或 VB-Cable）".into();
            }
        }
        if let Ok(out) = run_bounded_cmd(&self.paths.host_bin, &["--gamepad-status"], Duration::from_secs(3)) {
            let authorized = serde_json::from_str::<serde_json::Value>(out.trim())
                .ok()
                .and_then(|v| v.get("authorized").and_then(serde_json::Value::as_bool))
                .unwrap_or(false);
            state.host_settings.gamepad_authorized = authorized;
            state.host_settings.gamepad_status = if authorized {
                "已获 Apple 虚拟 HID 授权（支持虚拟手柄）".into()
            } else {
                "未获 Apple 虚拟 HID 授权（本地签名版本不支持虚拟手柄，键鼠控制不受影响）".into()
            };
        } else {
            state.host_settings.gamepad_authorized = false;
            state.host_settings.gamepad_status =
                "未获 Apple 虚拟 HID 授权（本地签名版本不支持虚拟手柄，键鼠控制不受影响）".into();
        }
        save_permissions_snapshot(state);
        self.refresh_diagnostics_summary(state);
    }

    fn detect_virtual_mic_uid(&self) -> Option<String> {
        if !self.paths.microphone_bin.exists() {
            return None;
        }
        let out = run_bounded_cmd(&self.paths.microphone_bin, &["--list"], Duration::from_secs(3))
            .ok()?;
        let list = serde_json::from_str::<Vec<serde_json::Value>>(out.trim()).ok()?;
        let mut first: Option<String> = None;
        for item in &list {
            let Some(uid) = item
                .get("id")
                .or_else(|| item.get("uid"))
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
            else {
                continue;
            };
            if uid == "BlackHole2ch_UID" {
                return Some(uid.to_owned());
            }
            if first.is_none() {
                first = Some(uid.to_owned());
            }
        }
        first
    }

    pub fn start_host(&mut self, port: u16, machine_name: &str) -> Result<(), String> {
        if let Some(ver) = detect_macos_product_version() {
            if let Some(reason) = macos_host_unsupported_reason(&ver) {
                return Err(reason);
            }
        }
        {
            let g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            if g.child.is_some() && g.ready {
                return Ok(());
            }
        }
        self.stop_host();

        if !self.paths.host_bin.exists() {
            return Err("未找到 PiuLinkHost 可执行文件。".into());
        }
        let profile = host_profile_dir();
        let inbox = file_inbox_dir();
        let _ = fs::create_dir_all(&profile);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&profile, fs::Permissions::from_mode(0o700));
        }
        let inbox_bg = inbox.clone();
        thread::spawn(move || {
            let _ = fs::create_dir_all(&inbox_bg);
        });
        append_disk_log("host.log", &format!("starting PiuLinkHost on port {port}"));

        let cleaned: String = machine_name
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        let mut host_name = String::new();
        for ch in cleaned.chars() {
            if host_name.len() + ch.len_utf8() > 63 {
                break;
            }
            host_name.push(ch);
        }
        let host_name = if host_name.is_empty() { "Mac".to_owned() } else { host_name };

        let audio_sink = read_host_audio_sink(&profile);
        let super_screen_isolate = read_host_super_screen_isolate(&profile);
        let detected_mic_uid = self.detect_virtual_mic_uid();
        let mut cmd = Command::new(&self.paths.host_bin);
        cmd.current_dir(&self.paths.host_dir)
            .args([
                "--profile",
                &profile.display().to_string(),
                "--capture",
                &self.paths.capture_bin.display().to_string(),
                "--bind",
                "::",
                "--port",
                &port.to_string(),
                "--managed-ports",
                "--name",
                &host_name,
                "--file-inbox",
                &inbox.display().to_string(),
                "--clipboard",
                "true",
                "--session-guardian-default",
                "true",
                "--virtual-displays",
                "true",
                "--super-screen-isolate",
                if super_screen_isolate { "true" } else { "false" },
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if self.paths.microphone_bin.exists() {
            cmd.args(["--microphone-device", detected_mic_uid.as_deref().unwrap_or("auto"),
                "--microphone-default-input", "true"]);
        }
        if !audio_sink.is_empty() && !audio_sink.eq_ignore_ascii_case("default") {
            cmd.env("PIULINK_AUDIO_SINK", &audio_sink);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动 PiuLinkHost 失败：{e}"))?;

        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            g.child = Some(child);
            g.stdin = stdin;
            g.ready = false;
            g.last_error = None;
            g.pending_approval = None;
            g.dirty = true;
        }

        if let Some(out) = stdout {
            let shared = Arc::clone(&self.shared);
            thread::spawn(move || {
                let reader = BufReader::new(out);
                for line in reader.lines().map_while(Result::ok) {
                    append_disk_log("host.log", &line);
                    handle_host_stdout_line(&shared, &line);
                }
                let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
                g.ready = false;
                g.active_session_peer = None;
                if g.last_error.is_none() {
                    if let Some(err_line) = g.logs.iter().rev().find(|l| l.starts_with("Error:")).cloned() {
                        g.last_error = Some(err_line);
                    }
                }
                g.dirty = true;
            });
        }
        if let Some(err) = stderr {
            let shared = Arc::clone(&self.shared);
            thread::spawn(move || {
                let reader = BufReader::new(err);
                for line in reader.lines().map_while(Result::ok) {
                    append_disk_log("host.log", &format!("[stderr] {line}"));
                    let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
                    if line.starts_with("Error:") {
                        g.last_error = Some(line.clone());
                    }
                    if g.logs.len() >= 400 {
                        g.logs.remove(0);
                    }
                    g.logs.push(redact_log_line(&line));
                    g.dirty = true;
                }
            });
        }

        // Wait up to 4 seconds for `Host ready:`
        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline {
            {
                let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                if g.ready {
                    return Ok(());
                }
                if let Some(ref err) = g.last_error {
                    return Err(err.clone());
                }
                if let Some(ref mut child) = g.child {
                    if let Ok(Some(status)) = child.try_wait() {
                        let msg = g
                            .last_error
                            .clone()
                            .unwrap_or_else(|| format!("PiuLinkHost 启动后立即退出（{status}）。"));
                        g.last_error = Some(msg.clone());
                        g.ready = false;
                        g.dirty = true;
                        return Err(msg);
                    }
                }
            }
            thread::sleep(Duration::from_millis(40));
        }
        let (is_ready, err_msg) = {
            let g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            (
                g.ready,
                g.last_error
                    .clone()
                    .unwrap_or_else(|| "PiuLinkHost 启动超时，未收到就绪信号。".into()),
            )
        };
        if is_ready {
            Ok(())
        } else {
            self.stop_host();
            Err(err_msg)
        }
    }

    pub fn stop_host(&mut self) {
        if let Some(mut p2p) = self.p2p_runner.take() {
            p2p.stop();
        }
        self.active_p2p_servers.clear();
        let (stdin_opt, child_opt, restore_awdl) = {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            let s = g.stdin.take();
            let c = g.child.take();
            let was_paused = g.awdl_paused;
            g.awdl_paused = false;
            g.awdl_keep_down.store(false, Ordering::Release);
            g.ready = false;
            g.pending_reqs.clear();
            g.pending_approval = None;
            g.dirty = true;
            (s, c, was_paused)
        };
        if restore_awdl {
            spawn_awdl_toggle(true);
        }
        if let Some(mut stdin) = stdin_opt {
            let _ = stdin.write_all(b"quit\n");
            let _ = stdin.flush();
            drop(stdin);
        }
        if let Some(mut child) = child_opt {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(30)),
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                }
            }
        }
    }

    pub fn read_recent_logs(&self) -> String {
        const MAX_LOG_BYTES: u64 = 128 * 1024;
        const MAX_LOG_LINES: usize = 200;

        let log_dir = home_dir().join("Library/Logs/PiuLink");
        let host_log = log_dir.join("host.log");
        if let Some(tail) = read_tail_lines(&host_log, MAX_LOG_BYTES, MAX_LOG_LINES) {
            return tail;
        }
        if let Ok(entries) = fs::read_dir(&log_dir) {
            let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
                .flatten()
                .filter_map(|e| {
                    let path = e.path();
                    if !path.is_file() {
                        return None;
                    }
                    let modified = e.metadata().ok()?.modified().ok()?;
                    Some((modified, path))
                })
                .collect();
            files.sort_by(|a, b| b.0.cmp(&a.0));
            if let Some((_, newest)) = files.first() {
                if let Some(tail) = read_tail_lines(newest, MAX_LOG_BYTES, MAX_LOG_LINES) {
                    return tail;
                }
            }
        }
        let g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        let start = g.logs.len().saturating_sub(MAX_LOG_LINES);
        g.logs[start..].join("\n")
    }

    pub fn has_auto_start(&self) -> bool {
        let plist_path = home_dir().join("Library/LaunchAgents/labs.atipiu.piulink.mac.plist");
        let Ok(content) = fs::read_to_string(&plist_path) else {
            return false;
        };
        launch_agent_plist_target_valid(&content)
    }

    pub fn set_auto_start(&self, enabled: bool) -> Result<(), String> {
        let plist_dir = home_dir().join("Library/LaunchAgents");
        let _ = fs::create_dir_all(&plist_dir);
        let plist_path = plist_dir.join("labs.atipiu.piulink.mac.plist");
        let legacy_plist_path = plist_dir.join("labs.atipiu.piulink.app.plist");
        let uid = Command::new("/usr/bin/id")
            .arg("-u")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty());
        let domain = uid.as_deref().map(|u| format!("gui/{u}"));
        if legacy_plist_path.exists() {
            if let Some(ref dom) = domain {
                let _ = Command::new("/bin/launchctl")
                    .args(["bootout", dom, &legacy_plist_path.to_string_lossy()])
                    .output();
            }
            let _ = fs::remove_file(&legacy_plist_path);
        }
        if enabled {
            let (has_install_issue, _, _) = current_app_install_check();
            let canonical_bundle = Path::new("/Applications/PiuLink.app");
            let bundle_path = if has_install_issue {
                if canonical_bundle.join("Contents/MacOS/piulink-mac").exists() {
                    "/Applications/PiuLink.app".to_owned()
                } else {
                    return Err(
                        "当前 PiuLink 未安装在「应用程序（/Applications）」目录或正处于临时沙盒路径，无法开启登录自动就绪。请先将 PiuLink.app 移入 /Applications 后重新打开再开启。"
                            .into(),
                    );
                }
            } else {
                resolved_app_bundle_path_for_launch_agent()
            };
            if bundle_path.contains("/AppTranslocation/") || !Path::new(&bundle_path).exists() {
                return Err(
                    "未找到有效的 /Applications/PiuLink.app 安装路径，请先将应用移入「应用程序（/Applications）」后再开启登录自动就绪。"
                        .into(),
                );
            }
            let plist = build_launch_agent_plist(&bundle_path);
            fs::write(&plist_path, plist).map_err(|e| format!("写入开机自启配置失败：{e}"))?;
            if let Some(ref dom) = domain {
                let _ = Command::new("/bin/launchctl")
                    .args(["bootout", dom, &plist_path.to_string_lossy()])
                    .output();
                let out = Command::new("/bin/launchctl")
                    .args(["bootstrap", dom, &plist_path.to_string_lossy()])
                    .output()
                    .map_err(|e| format!("调用 launchctl 注册自启服务失败：{e}"))?;
                if !out.status.success() {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                    let code = out.status.code().unwrap_or(-1);
                    if code == 5 || stderr.contains("Input/output error") || stderr.contains("disabled") {
                        return Err(format!(
                            "系统拒绝启用开机自启（launchctl 退出码 {code}）。请在「系统设置 → 通用 → 登录项与扩展」中允许 PiuLink 后台运行后重试。"
                        ));
                    }
                    return Err(if stderr.is_empty() {
                        format!("启用开机自启失败（launchctl 退出码 {code}）。")
                    } else {
                        format!("启用开机自启失败：{stderr}")
                    });
                }
            }
        } else {
            if let Some(ref dom) = domain {
                let out = Command::new("/bin/launchctl")
                    .args(["bootout", dom, &plist_path.to_string_lossy()])
                    .output();
                if let Ok(ref o) = out {
                    if !o.status.success() {
                        let stderr = String::from_utf8_lossy(&o.stderr).trim().to_owned();
                        if !stderr.is_empty() && !stderr.contains("No such process") && !stderr.contains("Could not find service") {
                            eprintln!("[piulink-mac] launchctl bootout warning: {stderr}");
                        }
                    }
                }
            }
            if plist_path.exists() {
                fs::remove_file(&plist_path)
                    .map_err(|e| format!("移除开机自启配置失败：{e}"))?;
            }
        }
        Ok(())
    }
}

fn read_tail_lines(path: &Path, max_bytes: u64, max_lines: usize) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 {
        return None;
    }
    let offset = len.saturating_sub(max_bytes);
    if offset > 0 {
        file.seek(SeekFrom::Start(offset)).ok()?;
    }
    let mut buf = Vec::with_capacity((len - offset).min(max_bytes) as usize);
    file.take(max_bytes).read_to_end(&mut buf).ok()?;
    let raw = String::from_utf8_lossy(&buf);
    let slice = if offset > 0 {
        match raw.find('\n') {
            Some(pos) => &raw[pos + 1..],
            None => &raw,
        }
    } else {
        &raw
    };
    if slice.trim().is_empty() {
        return None;
    }
    let lines: Vec<&str> = slice.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    Some(lines[start..].join("\n"))
}

fn redact_diagnostics_text(input: &str) -> String {
    let s = redact_user_paths(input);
    let s = redact_join_keys(&s);
    let s = redact_bearer_tokens(&s);
    let s = redact_kv_secrets(&s);
    let s = redact_ipv6_addresses(&s);
    redact_ipv4_addresses(&s)
}

fn redact_user_paths(input: &str) -> String {
    const PREFIX: &str = "/Users/";
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(PREFIX) {
        out.push_str(&rest[..idx + PREFIX.len()]);
        let after = &rest[idx + PREFIX.len()..];
        let end = after
            .find(|c: char| {
                c.is_whitespace()
                    || matches!(c, '/' | '\\' | '"' | '\'' | ')' | ']' | '>' | ',' | ';' | ':')
            })
            .unwrap_or(after.len());
        if end > 0 {
            out.push_str("<redacted>");
            rest = &after[end..];
        } else {
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn redact_join_keys(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if i + 5 <= bytes.len() && bytes[i..i + 5].eq_ignore_ascii_case(b"join#") {
            out.push_str(&input[i..i + 5]);
            i += 5;
            let start = i;
            while i < bytes.len() {
                let ch = input[i..].chars().next().unwrap();
                if ch.is_whitespace()
                    || matches!(ch, '"' | '\'' | ')' | ']' | '>' | ',' | ';')
                {
                    break;
                }
                i += ch.len_utf8();
            }
            if i > start {
                out.push_str("<redacted>");
            }
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_bearer_tokens(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if prev_ok
            && i + 7 <= bytes.len()
            && bytes[i..i + 6].eq_ignore_ascii_case(b"bearer")
            && matches!(bytes[i + 6], b' ' | b'\t')
        {
            out.push_str(&input[i..i + 6]);
            i += 6;
            while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                out.push(bytes[i] as char);
                i += 1;
            }
            let start = i;
            while i < bytes.len() {
                let ch = input[i..].chars().next().unwrap();
                if ch.is_whitespace()
                    || matches!(ch, '"' | '\'' | ',' | ';' | ')' | ']' | '}')
                {
                    break;
                }
                i += ch.len_utf8();
            }
            if i > start {
                out.push_str("<redacted>");
            }
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_kv_secrets(input: &str) -> String {
    const KEYS: &[&[u8]] = &[b"password", b"permit", b"secret", b"token"];
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        let mut matched_len = None;
        for key in KEYS {
            if i + key.len() <= bytes.len() && bytes[i..i + key.len()].eq_ignore_ascii_case(key) {
                let is_has_flag = (i >= 3 && bytes[i - 3..i].eq_ignore_ascii_case(b"has"))
                    || (i >= 4 && bytes[i - 4..i].eq_ignore_ascii_case(b"has_"));
                if !is_has_flag {
                    matched_len = Some(key.len());
                    break;
                }
            }
        }
        if let Some(klen) = matched_len {
            let mut j = i + klen;
            if j < bytes.len() && matches!(bytes[j], b'"' | b'\'') {
                j += 1;
            }
            while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                j += 1;
            }
            if j < bytes.len() && matches!(bytes[j], b'=' | b':') {
                j += 1;
                while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                    j += 1;
                }
                if j < bytes.len() && matches!(bytes[j], b'"' | b'\'') {
                    let quote = bytes[j];
                    j += 1;
                    out.push_str(&input[i..j]);
                    let val_start = j;
                    while j < bytes.len() && bytes[j] != b'\n' && bytes[j] != b'\r' {
                        if bytes[j] == b'\\' && j + 1 < bytes.len() {
                            j += 2;
                            continue;
                        }
                        if bytes[j] == quote {
                            break;
                        }
                        j += 1;
                    }
                    if j > val_start {
                        out.push_str("<redacted>");
                    }
                    if j < bytes.len() && bytes[j] == quote {
                        out.push(quote as char);
                        j += 1;
                    }
                    i = j;
                    continue;
                } else if j < bytes.len()
                    && !matches!(bytes[j], b'\n' | b'\r' | b'}' | b']' | b',' | b';' | b')')
                {
                    out.push_str(&input[i..j]);
                    let val_start = j;
                    while j < bytes.len() {
                        let ch = input[j..].chars().next().unwrap();
                        if ch.is_whitespace()
                            || matches!(ch, '}' | ']' | ',' | ';' | ')' | '"' | '\'' | '&')
                        {
                            break;
                        }
                        j += ch.len_utf8();
                    }
                    if j > val_start {
                        out.push_str("<redacted>");
                    }
                    i = j;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_ipv6_addresses(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        let prev_ok = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if prev_ok && (bytes[i].is_ascii_hexdigit() || bytes[i] == b':') {
            let mut j = i;
            let mut colon_count = 0usize;
            while j < bytes.len()
                && (bytes[j].is_ascii_hexdigit() || bytes[j] == b':' || bytes[j] == b'.')
            {
                if bytes[j] == b':' {
                    colon_count += 1;
                }
                j += 1;
            }
            if colon_count >= 2 {
                let addr_end = j;
                let mut total_end = addr_end;
                if total_end < bytes.len() && bytes[total_end] == b'%' {
                    let mut z = total_end + 1;
                    while z < bytes.len()
                        && (bytes[z].is_ascii_alphanumeric()
                            || matches!(bytes[z], b'_' | b'-' | b'.'))
                    {
                        z += 1;
                    }
                    if z > total_end + 1 {
                        total_end = z;
                    }
                }
                let next_ok = total_end == bytes.len()
                    || !(bytes[total_end].is_ascii_alphanumeric() || bytes[total_end] == b'_');
                if next_ok && Ipv6Addr::from_str(&input[i..addr_end]).is_ok() {
                    out.push_str("<redacted-ipv6>");
                    i = total_end;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_ipv4_addresses(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        let prev_ok = i == 0
            || !(bytes[i - 1].is_ascii_alphanumeric()
                || bytes[i - 1] == b'.'
                || bytes[i - 1] == b'_');
        if prev_ok && bytes[i].is_ascii_digit() {
            let mut j = i;
            let mut dot_count = 0usize;
            while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b'.') {
                if bytes[j] == b'.' {
                    dot_count += 1;
                }
                j += 1;
            }
            let next_ok = j == bytes.len()
                || !(bytes[j].is_ascii_alphanumeric() || bytes[j] == b'.' || bytes[j] == b'_');
            if dot_count == 3 && next_ok && Ipv4Addr::from_str(&input[i..j]).is_ok() {
                out.push_str("<redacted-ip>");
                i = j;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn parse_launch_agent_program_args(plist: &str) -> Vec<String> {
    let Some((_, after_key)) = plist.split_once("<key>ProgramArguments</key>") else {
        return Vec::new();
    };
    let Some((_, after_array)) = after_key.split_once("<array>") else {
        return Vec::new();
    };
    let Some((array_body, _)) = after_array.split_once("</array>") else {
        return Vec::new();
    };
    let mut args = Vec::new();
    let mut rest = array_body;
    while let Some((_, after_open)) = rest.split_once("<string>") {
        let Some((val, tail)) = after_open.split_once("</string>") else {
            break;
        };
        let unescaped = val
            .trim()
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'");
        args.push(unescaped);
        rest = tail;
    }
    args
}

fn launch_agent_plist_target_valid(plist: &str) -> bool {
    let args = parse_launch_agent_program_args(plist);
    if args.is_empty() || args.iter().any(|a| a.contains("/AppTranslocation/")) {
        return false;
    }
    if args.first().map(String::as_str) == Some("/usr/bin/open") {
        let Some(target) = args.iter().skip(1).find(|a| !a.starts_with('-')) else {
            return false;
        };
        let path = Path::new(target);
        path.exists() && path.join("Contents/MacOS/piulink-mac").exists()
    } else {
        Path::new(&args[0]).exists()
    }
}

fn build_launch_agent_plist(bundle_path: &str) -> String {
    let escaped_bundle = bundle_path
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\"><dict>\n\
         <key>Label</key><string>labs.atipiu.piulink.mac</string>\n\
         <key>AssociatedBundleIdentifiers</key><array><string>labs.atipiu.piulink.mac</string></array>\n\
         <key>ProgramArguments</key><array><string>/usr/bin/open</string><string>-a</string><string>{escaped_bundle}</string></array>\n\
         <key>RunAtLoad</key><true/>\n\
         </dict></plist>\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_agent_plist_uses_open_and_associated_bundle_id() {
        let plist = build_launch_agent_plist("/Applications/PiuLink.app");
        assert!(plist.contains("<key>AssociatedBundleIdentifiers</key>"));
        assert!(plist.contains("<string>labs.atipiu.piulink.mac</string>"));
        assert!(plist.contains("<string>/usr/bin/open</string><string>-a</string><string>/Applications/PiuLink.app</string>"));
        assert!(!plist.contains("Contents/MacOS/piulink-mac"));
    }

    #[test]
    fn macos_host_version_gate_blocks_monterey_and_allows_ventura_plus() {
        assert_eq!(parse_macos_major_version("12.7.6"), Some(12));
        assert_eq!(parse_macos_major_version("13.0"), Some(13));
        assert_eq!(parse_macos_major_version("15.3.1"), Some(15));
        let msg = macos_host_unsupported_reason("12.7.6").expect("macOS 12 must be gated");
        assert!(msg.contains("13.0"));
        assert!(msg.contains("ScreenCaptureKit"));
        assert!(macos_host_unsupported_reason("13.0").is_none());
        assert!(macos_host_unsupported_reason("14.6.1").is_none());
    }

    #[test]
    fn tcc_desync_warning_flags_half_authorized_and_zero_display_states() {
        assert!(evaluate_tcc_desync_warning(true, true, Some(1)).is_none());
        let zero_disp = evaluate_tcc_desync_warning(true, true, Some(0))
            .expect("screen allowed with 0 displays should warn of capture bundle TCC desync");
        assert!(zero_disp.contains("labs.atipiu.piulink.mac.capture"));
        let input_only = evaluate_tcc_desync_warning(false, true, None)
            .expect("input allowed without screen access should warn of TCC desync");
        assert!(input_only.contains("TCC"));
        assert!(evaluate_tcc_desync_warning(false, false, None).is_none());
    }

    #[test]
    fn loctable_protection_override_detector_distinguishes_classic_and_modern() {
        assert!(loctable_bytes_indicate_protection_override(
            b"prefix\0ACCESSIBILITY_ADD_BYPASS\0suffix"
        ));
        assert!(!loctable_bytes_indicate_protection_override(
            b"prefix\0ACCESSIBILITY_PANE_HEADER\0suffix"
        ));
    }
}
