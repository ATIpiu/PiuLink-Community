//! Local Host ("本机被控端") controller for the unified Linux Integrated Suite.
//!
//! Invokes `piulink-linux-host` CLI (per #11 contract) and `systemctl --user`
//! so users can inspect local host status, switch desktop/headless mode,
//! start/stop the host service, manage invite links, and approve PINs/SSH keys
//! directly from the unified Matte Glass GUI and `piulink-linux` CLI.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use crate::companion::{probe_companion_fingerprint, DEFAULT_COMPANION_PORT};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalHostStatus {
    pub host_binary_found: bool,
    pub host_binary_path: Option<String>,
    pub service_active: bool,
    pub companion_reachable: bool,
    pub companion_fingerprint: Option<String>,
    pub raw_status: Option<serde_json::Value>,
    pub invite_status: Option<serde_json::Value>,
    pub remote_code: Option<String>,
    pub temp_password: Option<String>,
    pub temp_password_rotation_mode: Option<String>,
    pub temp_password_rotation_minutes: Option<u32>,
    pub access_password_configured: bool,
    pub pending_approvals: Vec<serde_json::Value>,
    pub peers: Vec<serde_json::Value>,
    pub ssh_pending: Vec<serde_json::Value>,
    pub virtual_display: Option<serde_json::Value>,
    pub displays: Vec<serde_json::Value>,
    pub error: Option<String>,
}

fn open_host_log_append() -> Option<std::fs::File> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".local").join("share"))
        })?;
    let path = base.join("piulink").join("logs").join("host.log");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok()
}

fn resolve_host_pidfile_path() -> Option<PathBuf> {
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(runtime_dir).join("piulink").join("host.pid"));
    }
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".local").join("state"))
        })?;
    Some(base.join("piulink").join("host.pid"))
}

fn write_host_pidfile(pid: u32) {
    if let Some(path) = resolve_host_pidfile_path() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = piulink_client_app::write_file_atomic(&path, format!("{pid}\n").as_bytes());
    }
}

#[cfg(unix)]
fn is_piulink_host_pid(pid: u32) -> bool {
    let cmdline_path = format!("/proc/{pid}/cmdline");
    if let Ok(bytes) = std::fs::read(&cmdline_path) {
        let text = String::from_utf8_lossy(&bytes);
        return text.contains("piulink-linux-host");
    }
    false
}

/// Locates the `piulink-linux-host` binary in sibling directory, `~/.local/bin`, `/usr/bin`, or `PATH`.
pub fn resolve_linux_host_binary() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("PIULINK_LINUX_HOST_BIN") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let sibling = exe.with_file_name("piulink-linux-host");
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let local_bin = home.join(".local/bin/piulink-linux-host");
        if local_bin.is_file() {
            return Some(local_bin);
        }
    }
    for sys in ["/usr/bin/piulink-linux-host", "/usr/local/bin/piulink-linux-host"] {
        let p = PathBuf::from(sys);
        if p.is_file() {
            return Some(p);
        }
    }
    // Check PATH
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("piulink-linux-host");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn format_host_cli_args_redacted(args: &[&str]) -> String {
    let mut redacted: Vec<&str> = args.to_vec();
    let is_secret_cmd = redacted.len() >= 3
        && ((redacted[0] == "access-password" && matches!(redacted[1], "set" | "set-temp"))
            || (redacted[0] == "password" && redacted[1] == "set-temp"));
    if is_secret_cmd && redacted[2] != "--stdin" {
        redacted[2] = "<redacted>";
    }
    format!("{redacted:?}")
}

fn run_host_cli(args: &[&str]) -> Result<serde_json::Value> {
    let Some(bin) = resolve_linux_host_binary() else {
        bail!("piulink-linux-host binary not found");
    };
    let safe_args = format_host_cli_args_redacted(args);
    let out = Command::new(&bin)
        .arg("--json")
        .args(args)
        .output()
        .with_context(|| format!("execute {} {}", bin.display(), safe_args))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        bail!(
            "piulink-linux-host {} failed ({}): {}",
            safe_args,
            out.status,
            if !stderr.is_empty() { stderr } else { stdout }
        );
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Ok(serde_json::json!({ "ok": true }));
    }
    serde_json::from_str(trimmed).or_else(|_| Ok(serde_json::json!({ "output": trimmed })))
}

fn check_systemd_service_active() -> bool {
    Command::new("systemctl")
        .args(["--user", "is-active", "--quiet", "piulink-host.service"])
        .status()
        .is_ok_and(|s| s.success())
}

pub fn inspect_local_host() -> LocalHostStatus {
    let bin = resolve_linux_host_binary();
    let host_binary_found = bin.is_some();
    let host_binary_path = bin.map(|p| p.to_string_lossy().to_string());
    let service_active = check_systemd_service_active();
    let companion_probe =
        probe_companion_fingerprint("127.0.0.1", DEFAULT_COMPANION_PORT, Duration::from_millis(600))
            .ok();
    let companion_reachable = companion_probe.is_some();
    let companion_fingerprint = companion_probe.map(|p| p.fingerprint);

    let mut error = None;
    let raw_status = if host_binary_found {
        match run_host_cli(&["status"]) {
            Ok(v) => Some(v),
            Err(e) => {
                error = Some(e.to_string());
                None
            }
        }
    } else {
        None
    };

    let invite_status = if host_binary_found {
        run_host_cli(&["invite", "status"]).ok()
    } else {
        None
    };

    let ssh_pending = if host_binary_found {
        run_host_cli(&["ssh-pending"])
            .ok()
            .map(|v| {
                if let Some(arr) = v.as_array() {
                    arr.clone()
                } else if v.is_object() {
                    vec![v]
                } else {
                    Vec::new()
                }
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let access_password_configured = if host_binary_found {
        run_host_cli(&["access-password", "status"])
            .ok()
            .and_then(|v| v.get("configured").and_then(|b| b.as_bool()))
            .unwrap_or(false)
    } else {
        false
    };

    let pending_approvals = if host_binary_found && companion_reachable {
        run_host_cli(&["approval", "pending"])
            .ok()
            .and_then(|v| v.get("pending").and_then(|p| p.as_array()).cloned())
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let peers = if host_binary_found {
        run_host_cli(&["peers"])
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let virtual_display = if host_binary_found {
        run_host_cli(&["virtual-display", "status"]).ok()
    } else {
        None
    };

    let displays = if host_binary_found {
        run_host_cli(&["displays"])
            .ok()
            .and_then(|v| {
                v.get("displays")
                    .and_then(|d| d.as_array())
                    .cloned()
                    .or_else(|| v.as_array().cloned())
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let remote_code = raw_status
        .as_ref()
        .and_then(|v| v.get("remoteCode").and_then(|s| s.as_str()))
        .map(str::to_string);
    let temp_password = raw_status
        .as_ref()
        .and_then(|v| v.get("tempPassword").and_then(|s| s.as_str()))
        .map(str::to_string);
    let temp_password_rotation_mode = raw_status
        .as_ref()
        .and_then(|v| v.get("tempPasswordRotationMode").and_then(|s| s.as_str()))
        .map(str::to_string);
    let temp_password_rotation_minutes = raw_status
        .as_ref()
        .and_then(|v| v.get("tempPasswordRotationMinutes").and_then(|n| n.as_u64()))
        .map(|n| n as u32);

    LocalHostStatus {
        host_binary_found,
        host_binary_path,
        service_active,
        companion_reachable,
        companion_fingerprint,
        raw_status,
        invite_status,
        remote_code,
        temp_password,
        temp_password_rotation_mode,
        temp_password_rotation_minutes,
        access_password_configured,
        pending_approvals,
        peers,
        ssh_pending,
        virtual_display,
        displays,
        error,
    }
}

pub fn start_local_host_service() -> Result<serde_json::Value> {
    let status = Command::new("systemctl")
        .args(["--user", "start", "piulink-host.service"])
        .output();
    if let Ok(out) = status {
        if out.status.success() {
            return Ok(serde_json::json!({ "started": true, "method": "systemd-user" }));
        }
    }
    // Fallback: spawn `piulink-linux-host run` detached if systemd unit is not installed,
    // persisting stdout/stderr to ~/.local/share/piulink/logs/host.log instead of Stdio::null().
    let Some(bin) = resolve_linux_host_binary() else {
        bail!("piulink-linux-host binary not found");
    };
    let (stdout_stdio, stderr_stdio) = match open_host_log_append() {
        Some(f) => {
            let err_file = f.try_clone().ok().or_else(open_host_log_append);
            (
                std::process::Stdio::from(f),
                err_file
                    .map(std::process::Stdio::from)
                    .unwrap_or_else(std::process::Stdio::inherit),
            )
        }
        None => (std::process::Stdio::inherit(), std::process::Stdio::inherit()),
    };
    let child = Command::new(&bin)
        .arg("run")
        .stdin(std::process::Stdio::null())
        .stdout(stdout_stdio)
        .stderr(stderr_stdio)
        .spawn()
        .with_context(|| format!("spawn {} run", bin.display()))?;
    let pid = child.id();
    write_host_pidfile(pid);
    Ok(serde_json::json!({
        "started": true,
        "method": "direct-spawn",
        "pid": pid,
    }))
}

pub fn stop_local_host_service() -> Result<serde_json::Value> {
    let out = Command::new("systemctl")
        .args(["--user", "stop", "piulink-host.service"])
        .output();
    if let Ok(o) = out {
        if o.status.success() {
            if let Some(pidfile) = resolve_host_pidfile_path() {
                let _ = std::fs::remove_file(pidfile);
            }
            return Ok(serde_json::json!({ "stopped": true, "method": "systemd-user" }));
        }
    }
    #[cfg(unix)]
    if let Some(pidfile) = resolve_host_pidfile_path() {
        if let Ok(raw) = std::fs::read_to_string(&pidfile) {
            if let Ok(pid) = raw.trim().parse::<u32>() {
                if pid > 0 && is_piulink_host_pid(pid) {
                    let rc = unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
                    let _ = std::fs::remove_file(&pidfile);
                    if rc == 0 {
                        return Ok(serde_json::json!({
                            "stopped": true,
                            "method": "pidfile-sigterm",
                            "pid": pid,
                        }));
                    }
                }
            }
        }
        let _ = std::fs::remove_file(&pidfile);
    }
    Ok(serde_json::json!({ "stopped": false, "method": "none" }))
}

pub fn set_local_host_mode(mode: &str) -> Result<serde_json::Value> {
    if !matches!(mode, "desktop" | "niri" | "headless") {
        bail!("unsupported local host mode '{mode}' (expected desktop, niri, or headless)");
    }
    run_host_cli(&["setup", mode])
}

pub fn local_host_invite_action(action: &str, arg: Option<&str>) -> Result<serde_json::Value> {
    match (action, arg) {
        ("status", _) => run_host_cli(&["invite", "status"]),
        ("enable", _) => run_host_cli(&["invite", "enable"]),
        ("rotate", _) => run_host_cli(&["invite", "rotate"]),
        ("disable", _) => run_host_cli(&["invite", "disable"]),
        ("service", None) => run_host_cli(&["invite", "service"]),
        ("service", Some(val)) => run_host_cli(&["invite", "service", val]),
        ("public-direct", Some(val)) => run_host_cli(&["invite", "public-direct", val]),
        _ => bail!("unsupported local host invite action: {action}"),
    }
}

fn run_host_cli_with_stdin(args: &[&str], stdin_payload: &str) -> Result<serde_json::Value> {
    use std::io::Write;
    use std::process::Stdio;
    let Some(bin) = resolve_linux_host_binary() else {
        bail!("piulink-linux-host binary not found");
    };
    let safe_args = format_host_cli_args_redacted(args);
    let mut child = Command::new(&bin)
        .arg("--json")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("spawn {} {}", bin.display(), safe_args))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(stdin_payload.as_bytes())
            .with_context(|| format!("write stdin to {} {}", bin.display(), safe_args))?;
    }
    let out = child
        .wait_with_output()
        .with_context(|| format!("wait for {} {}", bin.display(), safe_args))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        bail!(
            "piulink-linux-host {} failed ({}): {}",
            safe_args,
            out.status,
            if !stderr.is_empty() { stderr } else { stdout }
        );
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Ok(serde_json::json!({ "ok": true }));
    }
    serde_json::from_str(trimmed).or_else(|_| Ok(serde_json::json!({ "output": trimmed })))
}

pub fn local_host_access_password(action: &str, password: Option<&str>) -> Result<serde_json::Value> {
    match (action, password) {
        ("status", _) => run_host_cli(&["access-password", "status"]),
        ("set", Some(pw)) => {
            let len = pw.chars().count();
            if !(8..=128).contains(&len)
                || pw.chars().all(char::is_whitespace)
                || pw.chars().any(char::is_control)
            {
                bail!("访问密码长度须为 8 到 128 个字符，且不能全为空白或包含控制字符");
            }
            // Pass secret via stdin pipe so it never appears in process argv or environ.
            run_host_cli_with_stdin(&["access-password", "set", "--stdin"], pw)
        }
        ("clear", _) => run_host_cli(&["access-password", "clear"]),
        _ => bail!("unsupported access-password action: {action}"),
    }
}

pub fn rotate_local_host_temp_password() -> Result<serde_json::Value> {
    run_host_cli(&["password", "rotate-temp"])
}

pub fn set_local_host_temp_password(password: &str) -> Result<serde_json::Value> {
    let trimmed = password.trim();
    if trimmed.is_empty() {
        bail!("请输入新的临时密码（4-32 位）。");
    }
    // Pass secret via stdin pipe so it never appears in process argv (/proc/<pid>/cmdline).
    run_host_cli_with_stdin(&["password", "set-temp", "--stdin"], trimmed)
}

pub fn set_local_host_temp_password_rotation(
    mode: &str,
    minutes: Option<u32>,
) -> Result<serde_json::Value> {
    let mode = mode.trim();
    if let Some(m) = minutes {
        let mins = m.to_string();
        run_host_cli(&["password", "set-temp-rotation", mode, &mins])
    } else {
        run_host_cli(&["password", "set-temp-rotation", mode])
    }
}

pub fn local_host_approve_ssh(request_id: &str, fingerprint: &str) -> Result<serde_json::Value> {
    run_host_cli(&["ssh-approve", request_id, fingerprint])
}

pub fn local_host_decide_approval(id: &str, decision: &str) -> Result<serde_json::Value> {
    let verb = match decision {
        "allowOnce" | "allow" => "allowOnce",
        "deny" => "deny",
        other => bail!("unsupported approval decision '{other}' (only allowOnce or deny allowed)"),
    };
    run_host_cli(&["approval", verb, id])
}

pub fn local_host_set_peer_trust(fingerprint: &str, trusted: bool) -> Result<serde_json::Value> {
    let verb = if trusted { "trust" } else { "untrust" };
    run_host_cli(&["peers", verb, fingerprint])
}

pub fn local_host_virtual_display(
    action: &str,
    resolution: Option<&str>,
) -> Result<serde_json::Value> {
    match action {
        "status" => run_host_cli(&["virtual-display", "status"]),
        "create" => {
            if let Some(spec) = resolution.filter(|s| !s.trim().is_empty()) {
                run_host_cli(&["virtual-display", "create", spec.trim()])
            } else {
                run_host_cli(&["virtual-display", "create"])
            }
        }
        "remove" => run_host_cli(&["virtual-display", "remove"]),
        other => bail!("unsupported virtual-display action: {other}"),
    }
}

/// Reads the local Linux Host's `uniqueid` / `hostId` from its state file if present,
/// allowing LAN discovery and invite flows to identify self-host records without subprocess calls.
pub fn local_host_unique_id() -> Option<String> {
    let mut candidates = Vec::new();
    if let Some(state_home) = std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(state_home).join("piulink-host/state.json"));
    }
    if let Some(cfg_home) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(cfg_home).join("piulink-host/state.json"));
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        let h = PathBuf::from(home);
        candidates.push(h.join(".local/state/piulink-host/state.json"));
        candidates.push(h.join(".config/piulink-host/state.json"));
    }
    for path in candidates {
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        if let Some(uid) = val
            .get("uniqueid")
            .or_else(|| val.get("uniqueId"))
            .or_else(|| val.get("hostId"))
            .or_else(|| val.get("root").and_then(|r| r.get("uniqueid")))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(uid.to_string());
        }
    }
    None
}

pub(crate) fn is_self_host_address_with_local_ips(
    raw_target: &str,
    local_ips: &[std::net::IpAddr],
) -> bool {
    let trimmed = raw_target.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
    {
        return false;
    }
    let host_part = if trimmed.starts_with('[') {
        trimmed
            .split(']')
            .next()
            .unwrap_or(trimmed)
            .trim_start_matches('[')
    } else if trimmed.matches(':').count() == 1 {
        trimmed.rsplit_once(':').map(|(h, _)| h).unwrap_or(trimmed)
    } else {
        trimmed
    };
    let host_no_zone = host_part.split('%').next().unwrap_or(host_part);
    if host_no_zone.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let Ok(ip) = host_no_zone.parse::<std::net::IpAddr>() else {
        return false;
    };
    if ip.is_unspecified()
        || ip == std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
        || ip == std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)
    {
        return true;
    }
    // Note: synthetic per-host P2P tunnel addresses in 127.x.y.z (where x != 0 || y != 0 || z != 1)
    // are local forwarders to a REMOTE host and must NOT be rejected as self-connect.
    local_ips.contains(&ip)
}

/// Returns `true` if `raw_target` points to this Linux machine itself (`localhost`,
/// `127.0.0.1`, `::1`, unspecified, or any local interface IPv4/IPv6), while allowing
/// synthetic P2P tunnel forwarder addresses (`127.x.y.z` != `127.0.0.1`).
pub fn is_self_host_address(raw_target: &str) -> bool {
    if cfg!(test) || std::env::var("PIULINK_ALLOW_SELF_CONNECT").as_deref() == Ok("1") {
        return false;
    }
    let mut local_ips = Vec::new();
    if let Ok(out) = Command::new("ip").args(["-o", "addr", "show"]).output() {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            let mut it = line.split_whitespace();
            while let Some(tok) = it.next() {
                if tok == "inet" || tok == "inet6" {
                    if let Some(cidr) = it.next() {
                        let bare = cidr.split('/').next().unwrap_or(cidr);
                        if let Ok(addr) = bare.parse::<std::net::IpAddr>() {
                            local_ips.push(addr);
                        }
                    }
                }
            }
        }
    }
    is_self_host_address_with_local_ips(raw_target, &local_ips)
}

#[cfg(test)]
mod tests {
    use super::{format_host_cli_args_redacted, is_self_host_address_with_local_ips};
    use std::net::{IpAddr, Ipv4Addr};

    #[test]
    fn format_host_cli_args_redacts_password_arguments() {
        assert_eq!(
            format_host_cli_args_redacted(&["access-password", "set", "SuperSecret123"]),
            "[\"access-password\", \"set\", \"<redacted>\"]"
        );
        assert_eq!(
            format_host_cli_args_redacted(&["password", "set-temp", "TempPass99"]),
            "[\"password\", \"set-temp\", \"<redacted>\"]"
        );
        assert_eq!(
            format_host_cli_args_redacted(&["access-password", "set-temp", "TempPass99"]),
            "[\"access-password\", \"set-temp\", \"<redacted>\"]"
        );
        assert_eq!(
            format_host_cli_args_redacted(&["password", "set-temp", "--stdin"]),
            "[\"password\", \"set-temp\", \"--stdin\"]"
        );
    }

    #[test]
    fn self_host_check_blocks_real_self_ips_but_allows_p2p_tunnel_loopback() {
        let local_ips = vec![
            IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 30)),
        ];
        assert!(is_self_host_address_with_local_ips("127.0.0.1", &local_ips));
        assert!(is_self_host_address_with_local_ips("127.0.0.1:48989", &local_ips));
        assert!(is_self_host_address_with_local_ips("localhost", &local_ips));
        assert!(is_self_host_address_with_local_ips("[::1]:48011", &local_ips));
        assert!(is_self_host_address_with_local_ips("192.168.1.30", &local_ips));
        // Synthetic P2P tunnel forwarder IP (loopback_for_host) must NOT be blocked
        assert!(!is_self_host_address_with_local_ips("127.42.18.99", &local_ips));
        assert!(!is_self_host_address_with_local_ips("127.42.18.99:48989", &local_ips));
        assert!(!is_self_host_address_with_local_ips("192.168.1.46", &local_ips));
    }
}
