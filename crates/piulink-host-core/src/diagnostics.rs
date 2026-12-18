//! Host diagnostics service (`HostDiagnosticsService`) and remote host TCP/HTTP probe.

use crate::config::{HostConfig, DEFAULT_HTTP_PORT};
use crate::install::system_powershell_exe;
use crate::models::{ComponentHealth, ComponentState, GpuInfo, HostSnapshot};
use crate::tailscale;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const SUBPROCESS_TIMEOUT: Duration = Duration::from_secs(4);
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeReport {
    pub target: String,
    pub resolved_address: Option<String>,
    pub tcp_reachable: bool,
    pub latency_ms: Option<u64>,
    pub server_info_ok: bool,
    pub error: Option<String>,
}

pub struct HostDiagnosticsService {
    config: HostConfig,
}

impl Default for HostDiagnosticsService {
    fn default() -> Self {
        Self::new(HostConfig::default())
    }
}

impl HostDiagnosticsService {
    pub fn new(config: HostConfig) -> Self {
        Self { config }
    }

    pub fn check(&self) -> HostSnapshot {
        let checked_at = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string());
        let device_name = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "PiuLink-Host".to_string());
        let windows_version = format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH);
        let architecture = std::env::consts::ARCH.to_string();

        let gpus = detect_gpus();
        let lan_addresses = detect_lan_ipv4();
        let (tailscale_health, tailscale_ip) = probe_tailscale();

        let ports = self.config.derived_ports();
        let endpoint_ready = TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], ports.http)),
            Duration::from_millis(250),
        )
        .is_ok();

        let sunshine = ComponentHealth::new(
            "Streaming Engine",
            if endpoint_ready {
                ComponentState::Ready
            } else {
                ComponentState::Stopped
            },
            if endpoint_ready {
                format!("Listening on port {}", ports.http)
            } else {
                format!("Not listening on loopback port {}", ports.http)
            },
            Some(format!("Config: {}", self.config.sunshine_conf_path().display())),
        );

        let sunshine_endpoint = Some(ComponentHealth::new(
            "HTTP Discovery",
            if endpoint_ready {
                ComponentState::Ready
            } else {
                ComponentState::Stopped
            },
            if endpoint_ready {
                format!("TCP {} reachable", ports.http)
            } else {
                format!("TCP {} unreachable", ports.http)
            },
            None,
        ));

        let firewall = Some(probe_firewall(ports.http));
        let has_physical_display = crate::companion::has_active_physical_display();
        let vdd_info = crate::virtual_devices::inspect_vdd(None);
        let display = Some(
            if crate::companion::is_host_display_ready(has_physical_display, vdd_info.installed) {
                let summary = match (has_physical_display, vdd_info.installed) {
                    (true, true) => "Physical display and PiuLink virtual display available",
                    (true, false) => "Physical display available",
                    (false, true) => "PiuLink virtual display installed",
                    (false, false) => unreachable!(),
                };
                ComponentHealth::new("Display", ComponentState::Ready, summary, None)
            } else {
                let mut health = ComponentHealth::new(
                    "Display",
                    ComponentState::NeedsAttention,
                    "No physical display and no PiuLink virtual display installed",
                    Some("Install PiuLink Virtual Display (MttVDD) or connect a physical monitor.".to_string()),
                );
                health.code = Some("DISPLAY_NOT_READY".to_string());
                health
            },
        );

        HostSnapshot {
            checked_at,
            device_name,
            windows_version,
            architecture,
            gpus,
            tailscale: tailscale_health,
            sunshine,
            tailscale_ip,
            sunshine_endpoint,
            firewall,
            display,
            lan_addresses,
        }
    }

    pub fn format_report(snapshot: &HostSnapshot) -> String {
        let mut out = String::new();
        out.push_str(&format!("PiuLink Host Diagnostics ({})\n", snapshot.checked_at));
        out.push_str(&format!(
            "Device: {} | OS: {} | Arch: {}\n",
            snapshot.device_name, snapshot.windows_version, snapshot.architecture
        ));
        if snapshot.gpus.is_empty() {
            out.push_str("GPUs: none detected\n");
        } else {
            let names: Vec<String> = snapshot
                .gpus
                .iter()
                .map(|g| format!("{} ({:?})", g.name, g.vendor))
                .collect();
            out.push_str(&format!("GPUs: {}\n", names.join(", ")));
        }
        out.push_str(&format!(
            "Engine: {:?} - {}\n",
            snapshot.sunshine.state, snapshot.sunshine.summary
        ));
        out.push_str(&format!(
            "Tailscale: {:?} - {}\n",
            snapshot.tailscale.state, snapshot.tailscale.summary
        ));
        if !snapshot.lan_addresses.is_empty() {
            out.push_str(&format!("LAN IPs: {}\n", snapshot.lan_addresses.join(", ")));
        }
        out.push_str(&format!("{}\n", snapshot.connection_summary()));
        out
    }

    pub fn probe_remote(target: &str, timeout: Duration) -> ProbeReport {
        let normalized = match parse_probe_target(target, DEFAULT_HTTP_PORT) {
            Ok(n) => n,
            Err(err) => {
                return ProbeReport {
                    target: target.trim().to_string(),
                    resolved_address: None,
                    tcp_reachable: false,
                    latency_ms: None,
                    server_info_ok: false,
                    error: Some(err),
                };
            }
        };
        let addr = match normalized.to_socket_addrs() {
            Ok(mut iter) => match iter.next() {
                Some(addr) => addr,
                None => {
                    return ProbeReport {
                        target: normalized,
                        resolved_address: None,
                        tcp_reachable: false,
                        latency_ms: None,
                        server_info_ok: false,
                        error: Some("Host name did not resolve to any address.".to_string()),
                    };
                }
            },
            Err(err) => {
                return ProbeReport {
                    target: normalized,
                    resolved_address: None,
                    tcp_reachable: false,
                    latency_ms: None,
                    server_info_ok: false,
                    error: Some(format!("DNS resolution failed: {err}")),
                };
            }
        };

        let started = Instant::now();
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(mut stream) => {
                let latency_ms = started.elapsed().as_millis() as u64;
                let _ = stream.set_read_timeout(Some(timeout));
                let _ = stream.set_write_timeout(Some(timeout));
                let req = format!(
                    "GET /serverinfo HTTP/1.1\r\nHost: {normalized}\r\nConnection: close\r\n\r\n"
                );
                let mut server_info_ok = false;
                if stream.write_all(req.as_bytes()).is_ok() {
                    let mut buf = [0u8; 512];
                    if let Ok(n) = stream.read(&mut buf) {
                        let resp = String::from_utf8_lossy(&buf[..n]);
                        server_info_ok = is_http_200_response(&resp);
                    }
                }
                ProbeReport {
                    target: normalized,
                    resolved_address: Some(addr.to_string()),
                    tcp_reachable: true,
                    latency_ms: Some(latency_ms),
                    server_info_ok,
                    error: None,
                }
            }
            Err(err) => ProbeReport {
                target: normalized,
                resolved_address: Some(addr.to_string()),
                tcp_reachable: false,
                latency_ms: None,
                server_info_ok: false,
                error: Some(format!("TCP connect failed: {err}")),
            },
        }
    }
}

fn run_command_with_timeout(mut cmd: Command, timeout: Duration) -> Option<Output> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stdout {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stderr {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return None;
            }
        }
    };
    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();
    Some(Output {
        status,
        stdout: stdout_bytes,
        stderr: stderr_bytes,
    })
}

fn detect_gpus() -> Vec<GpuInfo> {
    if !cfg!(windows) {
        return Vec::new();
    }
    let mut cmd = Command::new(system_powershell_exe());
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "(Get-CimInstance Win32_VideoController | Select-Object -ExpandProperty Name) -join \"`n\"",
    ]);
    let Some(output) = run_command_with_timeout(cmd, SUBPROCESS_TIMEOUT) else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(GpuInfo::classify)
        .collect()
}

/// Returns `true` if `ip` is a valid local/LAN/Tailscale IPv4 hint address,
/// filtering out loopback, link-local (`169.254.0.0/16`), multicast/reserved,
/// and Clash/TUN fake-IP benchmark range (`198.18.0.0/15`).
pub fn is_local_hint_ipv4(ip: std::net::Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    if a == 0 || a == 127 || a >= 224 {
        return false;
    }
    if a == 169 && b == 254 {
        return false;
    }
    // Reject RFC 2544 benchmark range 198.18.0.0/15 (Clash / Mihomo / Surge TUN fake-IP)
    if a == 198 && (b == 18 || b == 19) {
        return false;
    }
    // RFC 1918 private LAN + CGNAT/Tailscale (100.64.0.0/10) — matches HostInvite.IsLocalHint
    a == 10
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 100 && (64..=127).contains(&b))
}

fn is_rfc1918_ipv4(ip: std::net::Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168)
}

#[cfg(windows)]
fn enumerate_windows_ipv4_addrs() -> Vec<std::net::Ipv4Addr> {
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MibIpAddrRow {
        dw_addr: u32,
        dw_index: u32,
        dw_mask: u32,
        dw_bcast_addr: u32,
        dw_reasm_size: u32,
        unused1: u16,
        w_type: u16,
    }
    #[repr(C)]
    struct MibIpAddrTable {
        dw_num_entries: u32,
        table: [MibIpAddrRow; 1],
    }
    #[link(name = "iphlpapi")]
    extern "system" {
        fn GetIpAddrTable(
            p_ip_addr_table: *mut MibIpAddrTable,
            pdw_size: *mut u32,
            b_order: i32,
        ) -> u32;
    }

    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const MIB_IPADDR_DISCONNECTED: u16 = 0x0008;
    const MIB_IPADDR_DELETED: u16 = 0x0040;
    const MIB_IPADDR_TRANSIENT: u16 = 0x0080;

    let mut size: u32 = 0;
    let first = unsafe { GetIpAddrTable(std::ptr::null_mut(), &mut size, 0) };
    if first != ERROR_INSUFFICIENT_BUFFER || size == 0 {
        return Vec::new();
    }
    let mut buf = vec![0u8; size as usize];
    let rc = unsafe { GetIpAddrTable(buf.as_mut_ptr() as *mut MibIpAddrTable, &mut size, 0) };
    if rc != 0 {
        return Vec::new();
    }
    let table_ptr = buf.as_ptr() as *const MibIpAddrTable;
    let count = unsafe { (*table_ptr).dw_num_entries } as usize;
    let rows_ptr = unsafe { std::ptr::addr_of!((*table_ptr).table) as *const MibIpAddrRow };
    let max_possible = (buf.len().saturating_sub(std::mem::size_of::<u32>()))
        / std::mem::size_of::<MibIpAddrRow>();
    let count = count.min(max_possible);
    let rows = unsafe { std::slice::from_raw_parts(rows_ptr, count) };
    let mut out = Vec::new();
    for row in rows {
        if (row.w_type & (MIB_IPADDR_DISCONNECTED | MIB_IPADDR_DELETED | MIB_IPADDR_TRANSIENT)) != 0
        {
            continue;
        }
        let ip = std::net::Ipv4Addr::from(row.dw_addr.to_ne_bytes());
        out.push(ip);
    }
    out
}

pub fn filter_lan_ipv4_candidates(candidates: impl IntoIterator<Item = std::net::Ipv4Addr>) -> Vec<String> {
    let mut rfc1918 = Vec::new();
    let mut cgnat = Vec::new();
    for ip in candidates {
        if !is_local_hint_ipv4(ip) {
            continue;
        }
        let s = ip.to_string();
        if is_rfc1918_ipv4(ip) {
            if !rfc1918.contains(&s) {
                rfc1918.push(s);
            }
        } else if !cgnat.contains(&s) {
            cgnat.push(s);
        }
    }
    rfc1918.extend(cgnat);
    rfc1918
}

pub fn detect_lan_ipv4() -> Vec<String> {
    let mut candidates = Vec::new();
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(local) = sock.local_addr() {
                if let std::net::IpAddr::V4(v4) = local.ip() {
                    candidates.push(v4);
                }
            }
        }
    }
    #[cfg(windows)]
    {
        candidates.extend(enumerate_windows_ipv4_addrs());
    }
    filter_lan_ipv4_candidates(candidates)
}

pub(crate) fn probe_tailscale() -> (ComponentHealth, Option<String>) {
    let mut cmd = Command::new("tailscale");
    cmd.args(["status", "--json", "--peers=false"]);
    let Some(output) = run_command_with_timeout(cmd, SUBPROCESS_TIMEOUT) else {
        return (
            ComponentHealth::new(
                "Tailscale",
                ComponentState::Missing,
                "Tailscale CLI not found or timed out",
                None,
            ),
            None,
        );
    };
    if !output.status.success() {
        return (
            ComponentHealth::new(
                "Tailscale",
                ComponentState::Stopped,
                "Tailscale is not connected",
                None,
            ),
            None,
        );
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    if let Some(status) = tailscale::parse_status(&stdout) {
        let ip = status.tailscale_ips.first().cloned();
        let state = if status.is_running() {
            ComponentState::Ready
        } else {
            ComponentState::NeedsAttention
        };
        let summary = status
            .backend_state
            .unwrap_or_else(|| "Unknown".to_string());
        return (
            ComponentHealth::new("Tailscale", state, summary, ip.clone()),
            ip,
        );
    }
    (
        ComponentHealth::new(
            "Tailscale",
            ComponentState::Unknown,
            "Unable to parse Tailscale status",
            None,
        ),
        None,
    )
}

/// Validates and normalizes a probe target (`host`, `host:port`, `ipv6`, `[ipv6]`, or `[ipv6]:port`).
/// Rejects malformed brackets, empty hosts, and ports outside `1..=65535`.
pub fn parse_probe_target(target: &str, default_port: u16) -> Result<String, String> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err("Invalid host target: empty target".to_string());
    }
    if trimmed.parse::<std::net::Ipv6Addr>().is_ok() {
        return Ok(format!("[{trimmed}]:{default_port}"));
    }
    if trimmed.starts_with('[') {
        let Some(close) = trimmed.find(']') else {
            return Err(format!("Invalid host target: {trimmed}"));
        };
        if close <= 1 {
            return Err(format!("Invalid host target: {trimmed}"));
        }
        let host = &trimmed[1..close];
        if host.trim().is_empty() {
            return Err(format!("Invalid host target: {trimmed}"));
        }
        if close + 1 == trimmed.len() {
            return Ok(format!("{trimmed}:{default_port}"));
        }
        let rest = &trimmed[close + 1..];
        let Some(port_str) = rest.strip_prefix(':') else {
            return Err(format!("Invalid port in target: {trimmed}"));
        };
        let port = port_str
            .parse::<u16>()
            .ok()
            .filter(|&p| p >= 1)
            .ok_or_else(|| format!("Invalid port in target: {trimmed}"))?;
        return Ok(format!("[{host}]:{port}"));
    }
    let colon_count = trimmed.bytes().filter(|&b| b == b':').count();
    if colon_count == 1 {
        let (host, port_str) = trimmed.split_once(':').unwrap();
        if host.trim().is_empty() {
            return Err(format!("Invalid port in target: {trimmed}"));
        }
        let port = port_str
            .parse::<u16>()
            .ok()
            .filter(|&p| p >= 1)
            .ok_or_else(|| format!("Invalid port in target: {trimmed}"))?;
        return Ok(format!("{host}:{port}"));
    }
    if colon_count > 1 {
        return Err(format!("Invalid host target: {trimmed}"));
    }
    Ok(format!("{trimmed}:{default_port}"))
}

#[cfg(test)]
fn normalize_probe_target(target: &str, default_port: u16) -> String {
    parse_probe_target(target, default_port).unwrap_or_else(|_| target.trim().to_string())
}

fn is_http_200_response(resp: &str) -> bool {
    let Some(status_line) = resp.lines().next() else {
        return false;
    };
    let mut parts = status_line.split_whitespace();
    let proto_ok = parts
        .next()
        .is_some_and(|p| p == "HTTP/1.0" || p == "HTTP/1.1");
    let status_ok = parts.next() == Some("200");
    proto_ok && status_ok
}

fn find_streaming_engine_binary() -> Option<std::path::PathBuf> {
    let candidates = ["piulink-stream-host.exe", "PiuLink.Engine.exe", "sunshine.exe"];
    let mut roots = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            roots.push(dir.join("engine"));
            roots.push(dir.to_path_buf());
        }
    }
    if let Ok(program_files) = std::env::var("ProgramFiles") {
        roots.push(
            std::path::PathBuf::from(program_files)
                .join("ATIPiu Labs")
                .join("PiuLink Host")
                .join("engine"),
        );
    }
    for root in roots {
        for name in &candidates {
            let p = root.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn parse_json_string_list(val: &serde_json::Value) -> Vec<String> {
    match val {
        serde_json::Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Vec::new()
            } else {
                vec![trimmed.to_string()]
            }
        }
        serde_json::Value::Array(arr) => arr
            .iter()
            .filter_map(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct FirewallProbeSummary {
    allow: Vec<String>,
    block: Vec<String>,
    companion_allow: Vec<String>,
    companion_block: Vec<String>,
    firewall_disabled: bool,
    third_party: Vec<String>,
}

fn parse_firewall_rule_summary(json: &str) -> (Vec<String>, Vec<String>) {
    let summary = parse_firewall_probe_summary(json);
    (summary.allow, summary.block)
}

fn parse_firewall_probe_summary(json: &str) -> FirewallProbeSummary {
    let trimmed = json.trim();
    if trimmed.is_empty() {
        return FirewallProbeSummary::default();
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        return FirewallProbeSummary::default();
    };
    if let Some(obj) = val.as_object() {
        FirewallProbeSummary {
            allow: obj.get("allow").map(parse_json_string_list).unwrap_or_default(),
            block: obj.get("block").map(parse_json_string_list).unwrap_or_default(),
            companion_allow: obj
                .get("companionAllow")
                .map(parse_json_string_list)
                .unwrap_or_default(),
            companion_block: obj
                .get("companionBlock")
                .map(parse_json_string_list)
                .unwrap_or_default(),
            firewall_disabled: obj
                .get("firewallDisabled")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            third_party: obj
                .get("thirdParty")
                .map(parse_json_string_list)
                .unwrap_or_default(),
        }
    } else {
        FirewallProbeSummary {
            allow: parse_json_string_list(&val),
            ..Default::default()
        }
    }
}

fn evaluate_firewall_health(summary: &FirewallProbeSummary, has_companion_exe: bool) -> ComponentHealth {
    let mut all_blocks = summary.block.clone();
    all_blocks.extend(summary.companion_block.iter().cloned());
    if !all_blocks.is_empty() {
        return ComponentHealth::new(
            "Windows Firewall",
            ComponentState::NeedsAttention,
            format!("Blocked by {} inbound rule(s)", all_blocks.len()),
            Some(all_blocks.join(", ")),
        )
        .with_code("FIREWALL_BLOCKED");
    }
    if !summary.third_party.is_empty() {
        let products = summary.third_party.join(", ");
        let missing_note = if has_companion_exe && summary.companion_allow.is_empty() {
            " (TCP 48011 allow rule also missing)"
        } else {
            ""
        };
        return ComponentHealth::new(
            "Windows Firewall",
            ComponentState::NeedsAttention,
            format!("Third-party security/firewall active: {products}{missing_note}"),
            Some(format!(
                "Detected {products}. Ensure inbound TCP 48011/48989 and UDP 48998-49000 are allowed."
            )),
        )
        .with_code("FIREWALL_THIRD_PARTY_CONTROLLED");
    }
    if summary.firewall_disabled {
        return ComponentHealth::new(
            "Windows Firewall",
            ComponentState::Ready,
            "Windows Firewall is disabled on active profile(s)",
            Some("Inbound LAN ports are not filtered by Windows Defender Firewall.".to_string()),
        )
        .with_code("FIREWALL_DISABLED");
    }
    if summary.allow.is_empty() {
        return ComponentHealth::new(
            "Windows Firewall",
            ComponentState::NeedsAttention,
            "No enabled inbound allow rule for this engine path",
            Some("Check the active profile, port-specific rules and blocking rules.".to_string()),
        )
        .with_code("FIREWALL_MISSING_ENGINE");
    }
    if has_companion_exe && summary.companion_allow.is_empty() {
        return ComponentHealth::new(
            "Windows Firewall",
            ComponentState::NeedsAttention,
            "Missing inbound allow rule for PiuLink Host (TCP 48011)",
            Some("Display discovery / pairing uses TCP 48011; allow PiuLink.Host.exe on active network profile.".to_string()),
        )
        .with_code("FIREWALL_MISSING_48011");
    }
    let mut all_allows = summary.allow.clone();
    all_allows.extend(summary.companion_allow.iter().cloned());
    ComponentHealth::new(
        "Windows Firewall",
        ComponentState::Ready,
        format!("{} enabled PiuLink/Sunshine inbound rule(s)", all_allows.len()),
        Some(all_allows.join(", ")),
    )
    .with_code("FIREWALL_OK")
}

fn find_host_companion_binary() -> Option<std::path::PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if exe
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("PiuLink.Host.exe"))
        {
            return Some(exe);
        }
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("PiuLink.Host.exe");
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }
    let default = std::path::PathBuf::from(r"C:\Program Files\ATIPiu Labs\PiuLink Host\PiuLink.Host.exe");
    default.is_file().then_some(default)
}

fn probe_firewall(http_port: u16) -> ComponentHealth {
    if !cfg!(windows) {
        return ComponentHealth::new(
            "Windows Firewall",
            ComponentState::Unknown,
            format!("Base port {http_port} configured (non-Windows host)"),
            None,
        );
    }
    let Some(engine_path) = find_streaming_engine_binary() else {
        return ComponentHealth::new(
            "Windows Firewall",
            ComponentState::Unknown,
            format!("Base port {http_port} configured (streaming engine path unavailable)"),
            None,
        );
    };
    let companion_path = find_host_companion_binary();
    let escaped_engine = engine_path.to_string_lossy().replace('\'', "''");
    let escaped_companion = companion_path
        .as_ref()
        .map(|p| p.to_string_lossy().replace('\'', "''"))
        .unwrap_or_default();
    let script = format!(
        "$engine = [IO.Path]::GetFullPath('{escaped_engine}'); \
         $companion = if ('{escaped_companion}') {{ [IO.Path]::GetFullPath('{escaped_companion}') }} else {{ '' }}; \
         $ErrorActionPreference = 'Stop'; \
         $activeProfiles = @(Get-NetConnectionProfile -ErrorAction SilentlyContinue | ForEach-Object {{ \
             if ($_.NetworkCategory -eq 'DomainAuthenticated') {{ 'Domain' }} else {{ $_.NetworkCategory.ToString() }} \
         }} | Select-Object -Unique); \
         $fwProfiles = @(Get-NetFirewallProfile -ErrorAction SilentlyContinue | Where-Object {{ $activeProfiles.Count -eq 0 -or $activeProfiles -contains $_.Name }}); \
         $fwDisabled = ($fwProfiles.Count -gt 0) -and (@($fwProfiles | Where-Object {{ $_.Enabled -eq 'True' }}).Count -eq 0); \
         $tpMap = @{{ 'HipsDaemon'='火绒安全'; 'HipsTray'='火绒安全'; 'HRService'='火绒安全'; \
                      '360Tray'='360安全卫士'; 'ZhuDongFangYu'='360安全卫士'; '360Safe'='360安全卫士'; \
                      'QQPCTray'='腾讯电脑管家'; 'QQPCRTP'='腾讯电脑管家'; \
                      'avp'='Kaspersky'; 'ekrn'='ESET'; 'NortonSecurity'='Norton'; 'mfemms'='McAfee'; 'vsserv'='Bitdefender'; 'AvastSvc'='Avast' }}; \
         $procs = @(Get-Process -ErrorAction SilentlyContinue | Select-Object -ExpandProperty ProcessName); \
         $thirdParty = @($tpMap.Keys | Where-Object {{ $procs -contains $_ }} | ForEach-Object {{ $tpMap[$_] }} | Select-Object -Unique); \
         function Get-AppRules([string]$targetPath) {{ \
             if (-not $targetPath) {{ return @{{ allow = @(); block = @() }} }}; \
             $filters = Get-NetFirewallApplicationFilter -PolicyStore ActiveStore | Where-Object {{ \
                 -not [string]::IsNullOrWhiteSpace($_.Program) -and \
                 [Environment]::ExpandEnvironmentVariables($_.Program) -eq $targetPath \
             }}; \
             $rules = @(foreach ($filter in $filters) {{ Get-NetFirewallRule -AssociatedNetFirewallApplicationFilter $filter }}); \
             $matching = @($rules | Where-Object {{ \
                 $_.Enabled -eq 'True' -and $_.Direction -eq 'Inbound' -and ( \
                     $activeProfiles.Count -eq 0 -or \
                     $_.Profile -eq 'Any' -or \
                     (@($_.Profile.ToString().Split(',') | ForEach-Object {{ $_.Trim() }} | Where-Object {{ $activeProfiles -contains $_ }}).Count -gt 0) \
                 ) \
             }}); \
             @{{ allow = @($matching | Where-Object {{ $_.Action -eq 'Allow' }} | Select-Object -ExpandProperty DisplayName -Unique); \
                 block = @($matching | Where-Object {{ $_.Action -eq 'Block' }} | Select-Object -ExpandProperty DisplayName -Unique) }} \
         }}; \
         $eng = Get-AppRules $engine; \
         $cmp = Get-AppRules $companion; \
         @{{ allow = $eng.allow; block = $eng.block; companionAllow = $cmp.allow; companionBlock = $cmp.block; firewallDisabled = $fwDisabled; thirdParty = $thirdParty }} | ConvertTo-Json -Compress"
    );
    let mut cmd = Command::new(system_powershell_exe());
    cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", &script]);
    let Some(output) = run_command_with_timeout(cmd, Duration::from_secs(10)) else {
        return ComponentHealth::new(
            "Windows Firewall",
            ComponentState::Unknown,
            "Rule inspection timed out",
            None,
        )
        .with_code("FIREWALL_INSPECT_TIMEOUT");
    };
    if !output.status.success() {
        let stderr_text = String::from_utf8_lossy(&output.stderr);
        let detail = stderr_text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("No detail was returned.")
            .to_string();
        return ComponentHealth::new(
            "Windows Firewall",
            ComponentState::Unknown,
            "Rule inspection failed",
            Some(detail),
        )
        .with_code("FIREWALL_INSPECT_FAILED");
    }
    let stdout_text = String::from_utf8_lossy(&output.stdout);
    let summary = parse_firewall_probe_summary(&stdout_text);
    evaluate_firewall_health(&summary, companion_path.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_target_brackets_ipv6_and_validates_http_200_status_token() {
        assert_eq!(normalize_probe_target("::1", 48989), "[::1]:48989");
        assert_eq!(normalize_probe_target("[::1]", 48989), "[::1]:48989");
        assert_eq!(normalize_probe_target("[::1]:49000", 48989), "[::1]:49000");
        assert_eq!(normalize_probe_target("192.168.1.5", 48989), "192.168.1.5:48989");
        assert_eq!(normalize_probe_target("192.168.1.5:49000", 48989), "192.168.1.5:49000");

        assert!(is_http_200_response("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n"));
        assert!(is_http_200_response("HTTP/1.0 200 OK\r\n"));
        assert!(!is_http_200_response("HTTP/1.1 404 Not Found\r\nContent-Length: 200\r\n\r\n"));
        assert!(!is_http_200_response("HTTP/1.1 2000 Weird\r\n"));
        assert!(!is_http_200_response(""));
    }

    #[test]
    fn parse_probe_target_rejects_invalid_ports_and_malformed_brackets() {
        assert_eq!(parse_probe_target("::1", 48989).unwrap(), "[::1]:48989");
        assert_eq!(parse_probe_target("[::1]:49000", 48989).unwrap(), "[::1]:49000");
        assert!(parse_probe_target("", 48989).is_err());
        assert!(parse_probe_target("[::1", 48989).is_err());
        assert!(parse_probe_target("[]:48989", 48989).is_err());
        assert!(parse_probe_target("[::1]:0", 48989).is_err());
        assert!(parse_probe_target("[::1]:70000", 48989).is_err());
        assert!(parse_probe_target("127.0.0.1:0", 48989).is_err());
        assert!(parse_probe_target("127.0.0.1:99999", 48989).is_err());
        assert!(parse_probe_target(":48989", 48989).is_err());
    }

    #[test]
    fn parse_firewall_rule_summary_handles_scalar_array_and_empty() {
        assert_eq!(parse_firewall_rule_summary(""), (vec![], vec![]));
        assert_eq!(parse_firewall_rule_summary("not-json"), (vec![], vec![]));
        assert_eq!(
            parse_firewall_rule_summary(r#"{"allow":"PiuLink Stream Host","block":null}"#),
            (vec!["PiuLink Stream Host".to_string()], vec![])
        );
        assert_eq!(
            parse_firewall_rule_summary(
                r#"{"allow":["Rule A","Rule B"],"block":["Block Rule"]}"#
            ),
            (
                vec!["Rule A".to_string(), "Rule B".to_string()],
                vec!["Block Rule".to_string()]
            )
        );
    }

    #[test]
    fn lan_ipv4_filter_excludes_clash_tun_and_preserves_lan_and_tailscale() {
        use std::net::Ipv4Addr;
        assert!(!is_local_hint_ipv4(Ipv4Addr::new(198, 18, 0, 1)));
        assert!(!is_local_hint_ipv4(Ipv4Addr::new(198, 19, 255, 254)));
        assert!(!is_local_hint_ipv4(Ipv4Addr::new(127, 0, 0, 1)));
        assert!(!is_local_hint_ipv4(Ipv4Addr::new(169, 254, 1, 2)));
        assert!(!is_local_hint_ipv4(Ipv4Addr::new(8, 8, 8, 8)));

        assert!(is_local_hint_ipv4(Ipv4Addr::new(192, 168, 1, 42)));
        assert!(is_local_hint_ipv4(Ipv4Addr::new(10, 0, 0, 5)));
        assert!(is_local_hint_ipv4(Ipv4Addr::new(172, 16, 10, 2)));
        assert!(is_local_hint_ipv4(Ipv4Addr::new(100, 101, 2, 3)));

        let filtered = filter_lan_ipv4_candidates([
            Ipv4Addr::new(198, 18, 0, 1),
            Ipv4Addr::new(100, 64, 1, 9),
            Ipv4Addr::new(192, 168, 1, 42),
            Ipv4Addr::new(127, 0, 0, 1),
            Ipv4Addr::new(192, 168, 1, 42),
            Ipv4Addr::new(169, 254, 12, 34),
            Ipv4Addr::new(10, 0, 0, 8),
        ]);
        assert_eq!(filtered, vec!["192.168.1.42", "10.0.0.8", "100.64.1.9"]);
    }

    #[test]
    fn firewall_health_emits_structured_status_codes() {
        let ok = evaluate_firewall_health(
            &parse_firewall_probe_summary(
                r#"{"allow":["PiuLink stream discovery"],"block":[],"companionAllow":["PiuLink display discovery"],"companionBlock":[],"firewallDisabled":false,"thirdParty":[]}"#,
            ),
            true,
        );
        assert_eq!(ok.code.as_deref(), Some("FIREWALL_OK"));
        assert_eq!(ok.state, ComponentState::Ready);

        let missing_48011 = evaluate_firewall_health(
            &parse_firewall_probe_summary(
                r#"{"allow":["PiuLink stream discovery"],"block":[],"companionAllow":[],"companionBlock":[],"firewallDisabled":false,"thirdParty":[]}"#,
            ),
            true,
        );
        assert_eq!(missing_48011.code.as_deref(), Some("FIREWALL_MISSING_48011"));
        assert_eq!(missing_48011.state, ComponentState::NeedsAttention);

        let huorong = evaluate_firewall_health(
            &parse_firewall_probe_summary(
                r#"{"allow":["PiuLink stream discovery"],"block":[],"companionAllow":[],"companionBlock":[],"firewallDisabled":true,"thirdParty":["火绒安全"]}"#,
            ),
            true,
        );
        assert_eq!(huorong.code.as_deref(), Some("FIREWALL_THIRD_PARTY_CONTROLLED"));
        assert_eq!(huorong.state, ComponentState::NeedsAttention);

        let disabled = evaluate_firewall_health(
            &parse_firewall_probe_summary(
                r#"{"allow":[],"block":[],"companionAllow":[],"companionBlock":[],"firewallDisabled":true,"thirdParty":[]}"#,
            ),
            true,
        );
        assert_eq!(disabled.code.as_deref(), Some("FIREWALL_DISABLED"));
        assert_eq!(disabled.state, ComponentState::Ready);

        let blocked = evaluate_firewall_health(
            &parse_firewall_probe_summary(
                r#"{"allow":[],"block":[],"companionAllow":[],"companionBlock":["Block 48011"],"firewallDisabled":false,"thirdParty":[]}"#,
            ),
            true,
        );
        assert_eq!(blocked.code.as_deref(), Some("FIREWALL_BLOCKED"));
        assert_eq!(blocked.state, ComponentState::NeedsAttention);
    }
}
