//! Host diagnostics service (`HostDiagnosticsService`) and remote host TCP/HTTP probe.

use crate::config::{HostConfig, DEFAULT_HTTP_PORT};
use crate::install::system_powershell_exe;
use crate::models::{ComponentHealth, ComponentState, GpuInfo, HostSnapshot};
use crate::tailscale;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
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

        let ports = self.config.derived_ports();
        let expected_host_id = self.config.read_host_unique_id();

        let (
            gpus,
            lan_addresses,
            (tailscale_health, tailscale_ip),
            (engine_probe, svc_snap),
            firewall_health,
            (has_physical_display, vdd_info),
        ) = std::thread::scope(|scope| {
            let gpu_h = scope.spawn(detect_gpus);
            let lan_h = scope.spawn(detect_lan_ipv4);
            let ts_h = scope.spawn(probe_tailscale);
            let fw_h = scope.spawn(|| probe_firewall(ports.http));
            let vdd_h = scope.spawn(|| {
                (
                    crate::companion::has_active_physical_display(),
                    crate::virtual_devices::inspect_vdd(None),
                )
            });
            let engine_probe = crate::service_control::probe_local_stream_engine(
                ports.http,
                expected_host_id.as_deref(),
            );
            let svc_snap = crate::service_control::guardian_check();
            (
                gpu_h.join().unwrap_or_default(),
                lan_h.join().unwrap_or_default(),
                ts_h.join().unwrap_or_else(|_| {
                    (
                        ComponentHealth::new("Tailscale", ComponentState::Missing, "Tailscale probe panicked", None),
                        None,
                    )
                }),
                (engine_probe, svc_snap),
                fw_h.join().unwrap_or_else(|_| {
                    ComponentHealth::new("Windows Firewall", ComponentState::Unknown, "Firewall probe panicked", None)
                }),
                vdd_h.join().unwrap_or_else(|_| (false, crate::virtual_devices::VddDeviceInfo::default())),
            )
        });
        let endpoint_ready = engine_probe.verified;
        let svc_running =
            svc_snap.installed && svc_snap.state == crate::service_control::ServiceRunState::Running;
        let engine_ready = endpoint_ready && svc_running;
        let engine_summary = if engine_ready {
            format!(
                "Service {} running and verified PiuLink engine on port {}",
                svc_snap.service_name, ports.http
            )
        } else if let Some(ref conflict) = engine_probe.conflict_detail {
            format!(
                "Port {} conflict or unresponsive engine: {} (service {} is {:?})",
                ports.http, conflict, svc_snap.service_name, svc_snap.state
            )
        } else if !svc_snap.installed {
            format!(
                "Windows service {} is not installed (port {} {})",
                svc_snap.service_name,
                ports.http,
                if endpoint_ready {
                    "verified"
                } else {
                    "not ready"
                }
            )
        } else if !svc_running {
            format!(
                "Windows service {} is {:?} (port {} not ready)",
                svc_snap.service_name, svc_snap.state, ports.http
            )
        } else if !engine_probe.worker_process_running {
            format!(
                "Windows service {} is Running, but piulink-stream-host.exe is not running (port {} not listening)",
                svc_snap.service_name, ports.http
            )
        } else {
            format!(
                "Windows service {} is Running, but loopback port {} is not responding as PiuLink",
                svc_snap.service_name, ports.http
            )
        };

        let sunshine = ComponentHealth::new(
            "Streaming Engine",
            if engine_ready {
                ComponentState::Ready
            } else if engine_probe.conflict_detail.is_some() {
                ComponentState::NeedsAttention
            } else {
                ComponentState::Stopped
            },
            engine_summary,
            Some(format!("Config: {}", self.config.host_conf_path().display())),
        );

        let sunshine_endpoint = Some(ComponentHealth::new(
            "HTTP Discovery",
            if endpoint_ready {
                ComponentState::Ready
            } else if engine_probe.conflict_detail.is_some() {
                ComponentState::NeedsAttention
            } else {
                ComponentState::Stopped
            },
            if endpoint_ready {
                format!("TCP {} verified (PiuLink /serverinfo OK)", ports.http)
            } else if let Some(ref conflict) = engine_probe.conflict_detail {
                conflict.clone()
            } else {
                format!("TCP {} unreachable", ports.http)
            },
            None,
        ));

        let firewall = Some(firewall_health);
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
        if let Some(display) = &snapshot.display {
            out.push_str(&format!(
                "Display: {:?} - {}\n",
                display.state, display.summary
            ));
            if let Some(detail) = &display.detail {
                out.push_str(&format!("  Detail: {detail}\n"));
            }
        }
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
    #[cfg(windows)]
    {
        let reg_gpus = detect_gpus_from_registry();
        if !reg_gpus.is_empty() {
            return reg_gpus;
        }
    }
    let mut cmd = Command::new(system_powershell_exe());
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "(Get-CimInstance Win32_VideoController | Select-Object -ExpandProperty Name) -join \"`n\"",
    ]);
    let Some(output) = run_command_with_timeout(cmd, Duration::from_millis(2000)) else {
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

#[cfg(windows)]
fn detect_gpus_from_registry() -> Vec<GpuInfo> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE,
        KEY_READ, REG_SZ,
    };

    struct RegKey(HKEY);
    impl Drop for RegKey {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { RegCloseKey(self.0) };
            }
        }
    }

    let subkey: Vec<u16> = std::ffi::OsStr::new(
        r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}",
    )
    .encode_wide()
    .chain(Some(0))
    .collect();
    let mut class_key: HKEY = std::ptr::null_mut();
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut class_key) }
        != ERROR_SUCCESS
        || class_key.is_null()
    {
        return Vec::new();
    }
    let _class_guard = RegKey(class_key);
    let value_name: Vec<u16> = std::ffi::OsStr::new("DriverDesc")
        .encode_wide()
        .chain(Some(0))
        .collect();
    let mut gpus = Vec::new();
    for idx in 0..64u32 {
        let mut name_buf = [0u16; 128];
        let mut name_len = name_buf.len() as u32;
        if unsafe {
            RegEnumKeyExW(
                class_key,
                idx,
                name_buf.as_mut_ptr(),
                &mut name_len,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        } != ERROR_SUCCESS
        {
            break;
        }
        let child_name = &name_buf[..name_len as usize];
        if !child_name.iter().all(|c| (*c >= b'0' as u16) && (*c <= b'9' as u16)) {
            continue;
        }
        let mut adapter_key: HKEY = std::ptr::null_mut();
        let mut child_nul = child_name.to_vec();
        child_nul.push(0);
        if unsafe { RegOpenKeyExW(class_key, child_nul.as_ptr(), 0, KEY_READ, &mut adapter_key) }
            != ERROR_SUCCESS
            || adapter_key.is_null()
        {
            continue;
        }
        let _adapter_guard = RegKey(adapter_key);
        let mut reg_type = 0u32;
        let mut buf = vec![0u16; 256];
        let mut bytes = (buf.len() * 2) as u32;
        if unsafe {
            RegQueryValueExW(
                adapter_key,
                value_name.as_ptr(),
                std::ptr::null_mut(),
                &mut reg_type,
                buf.as_mut_ptr().cast(),
                &mut bytes,
            )
        } == ERROR_SUCCESS
            && reg_type == REG_SZ
            && bytes >= 2
        {
            let words = (bytes as usize / 2).min(buf.len());
            let end = buf[..words].iter().position(|&c| c == 0).unwrap_or(words);
            let desc = String::from_utf16_lossy(&buf[..end]).trim().to_string();
            if !desc.is_empty() {
                gpus.push(GpuInfo::classify(&desc));
            }
        }
    }
    gpus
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

#[cfg(any(windows, test))]
fn is_physical_windows_adapter_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty()
        || lower == "lo"
        || lower == "lo0"
        || lower.starts_with("loopback")
        || lower.contains("vpn")
        || lower.contains("bluetooth")
        || lower.contains("蓝牙")
        || lower.starts_with("local area connection*")
        || lower.starts_with("本地连接*")
    {
        return false;
    }
    ![
        "tailscale",
        "radmin",
        "hamachi",
        "nordlynx",
        "mullvad",
        "easytier",
        "oray",
        "pgy",
        "sangfor",
        "tun",
        "tap",
        "utun",
        "meta",
        "clash",
        "mihomo",
        "sing-box",
        "singbox",
        "wintun",
        "wireguard",
        "zerotier",
        "vethernet",
        "vmenet",
        "feth",
        "zt",
        "cni",
        "flannel",
        "cilium",
        "podman",
        "lxc",
        "incus",
        "cali",
        "veth",
        "virbr",
        "br-",
        "vmware",
        "virtualbox",
        "vbox",
        "docker",
        "awdl",
        "llw",
        "anpi",
        "bridge",
        "gif",
        "stf",
        "ppp",
        "wg",
        "dummy",
        "ipsec",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
}

#[cfg(any(windows, test))]
fn is_virtual_windows_adapter_description(desc: &str) -> bool {
    let lower = desc.to_ascii_lowercase();
    [
        "wintun",
        "tap-windows",
        "tap-win",
        "openvpn",
        "wireguard",
        "zerotier",
        "tailscale",
        "radmin",
        "hamachi",
        "virtual",
        "hyper-v",
        "vmware",
        "virtualbox",
        "wi-fi direct",
        "bluetooth",
        "npcap",
        "loopback",
        "vpn",
        "sangfor",
        "oray",
        "easytier",
        "anyconnect",
        "fortinet",
        "tunnel",
        "wsl",
        "clash",
        "mihomo",
        "sing-box",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

#[cfg(windows)]
unsafe fn decode_wide_cstr(ptr: *const u16) -> String {
    const MAX_WIDE_CSTR_LEN: usize = 4096;
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while len < MAX_WIDE_CSTR_LEN && *ptr.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
}

#[cfg(windows)]
fn enumerate_windows_ipv4_addrs() -> Vec<std::net::Ipv4Addr> {
    windows_adapter_ipv4_addrs(false)
}

#[cfg(windows)]
fn is_tailscale_adapter(name: &str, description: &str) -> bool {
    description.eq_ignore_ascii_case("Tailscale Tunnel")
        || (name.eq_ignore_ascii_case("Tailscale")
            && description.eq_ignore_ascii_case("Tailscale"))
}

#[cfg(windows)]
fn windows_adapter_ipv4_addrs(tailscale_only: bool) -> Vec<std::net::Ipv4Addr> {
    use std::ffi::c_void;
    use std::net::Ipv4Addr;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SocketAddress {
        lp_sockaddr: *const SockAddrIn,
        i_sockaddr_length: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SockAddrIn {
        sin_family: u16,
        sin_port: u16,
        sin_addr: u32,
        sin_zero: [u8; 8],
    }

    #[repr(C)]
    struct IpAdapterUnicastAddressLh {
        alignment: u64,
        next: *mut IpAdapterUnicastAddressLh,
        address: SocketAddress,
        prefix_origin: i32,
        suffix_origin: i32,
        dad_state: i32,
        valid_lifetime: u32,
        preferred_lifetime: u32,
        lease_lifetime: u32,
        on_link_prefix_length: u8,
    }

    #[repr(C)]
    struct IpAdapterGatewayAddressLh {
        alignment: u64,
        next: *mut IpAdapterGatewayAddressLh,
        address: SocketAddress,
    }

    #[repr(C)]
    struct IpAdapterAddressesLh {
        alignment: u64,
        next: *mut IpAdapterAddressesLh,
        adapter_name: *mut u8,
        first_unicast_address: *mut IpAdapterUnicastAddressLh,
        first_anycast_address: *mut c_void,
        first_multicast_address: *mut c_void,
        first_dns_server_address: *mut c_void,
        dns_suffix: *const u16,
        description: *const u16,
        friendly_name: *const u16,
        physical_address: [u8; 8],
        physical_address_length: u32,
        flags: u32,
        mtu: u32,
        if_type: u32,
        oper_status: i32,
        ipv6_if_index: u32,
        zone_indices: [u32; 16],
        first_prefix: *mut c_void,
        transmit_link_speed: u64,
        receive_link_speed: u64,
        first_wins_server_address: *mut c_void,
        first_gateway_address: *mut IpAdapterGatewayAddressLh,
        ipv4_metric: u32,
        ipv6_metric: u32,
    }

    #[link(name = "iphlpapi")]
    extern "system" {
        fn GetAdaptersAddresses(
            family: u32,
            flags: u32,
            reserved: *mut c_void,
            adapter_addresses: *mut IpAdapterAddressesLh,
            size_pointer: *mut u32,
        ) -> u32;
    }

    const AF_INET: u16 = 2;
    const NO_ERROR: u32 = 0;
    const ERROR_BUFFER_OVERFLOW: u32 = 111;
    const GAA_FLAG_SKIP_ANYCAST: u32 = 0x0002;
    const GAA_FLAG_SKIP_MULTICAST: u32 = 0x0004;
    const GAA_FLAG_SKIP_DNS_SERVER: u32 = 0x0008;
    const GAA_FLAG_INCLUDE_GATEWAYS: u32 = 0x0080;
    const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
    const IF_TYPE_TUNNEL: u32 = 131;
    const IF_OPER_STATUS_UP: i32 = 1;
    const IP_DAD_STATE_PREFERRED: i32 = 4;

    const {
        assert!(std::mem::align_of::<IpAdapterAddressesLh>() <= std::mem::align_of::<u64>());
    }

    let flags = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 32 * 1024;
    let mut storage: Option<Vec<u64>> = None;
    for _ in 0..4 {
        let capacity = size;
        let mut buf = vec![0u64; (capacity as usize).div_ceil(std::mem::size_of::<u64>())];
        let rc = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_INET),
                flags,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast::<IpAdapterAddressesLh>(),
                &mut size,
            )
        };
        if rc == NO_ERROR {
            storage = Some(buf);
            break;
        }
        if rc == ERROR_BUFFER_OVERFLOW && size > capacity {
            continue;
        }
        return Vec::new();
    }
    let Some(buf) = storage else {
        return Vec::new();
    };

    let mut primary_v4: Vec<(u32, Ipv4Addr)> = Vec::new();
    let mut secondary_v4: Vec<(u8, u32, Ipv4Addr)> = Vec::new();

    let mut adapter = buf.as_ptr().cast::<IpAdapterAddressesLh>();
    while !adapter.is_null() {
        let entry = unsafe { &*adapter };
        if entry.oper_status == IF_OPER_STATUS_UP
            && entry.if_type != IF_TYPE_SOFTWARE_LOOPBACK
            && (tailscale_only || entry.if_type != IF_TYPE_TUNNEL)
        {
            let name = unsafe { decode_wide_cstr(entry.friendly_name) };
            let desc = unsafe { decode_wide_cstr(entry.description) };
            let matches = if tailscale_only {
                is_tailscale_adapter(&name, &desc)
            } else {
                !name.is_empty()
                    && is_physical_windows_adapter_name(&name)
                    && !is_virtual_windows_adapter_description(&desc)
            };
            if matches {
                let mut has_gateway = false;
                let mut gw = entry.first_gateway_address;
                while !gw.is_null() {
                    let g = unsafe { &*gw };
                    if !g.address.lp_sockaddr.is_null()
                        && g.address.i_sockaddr_length >= 0
                        && (g.address.i_sockaddr_length as usize) >= std::mem::size_of::<SockAddrIn>()
                    {
                        let sin = unsafe { std::ptr::read_unaligned(g.address.lp_sockaddr) };
                        if sin.sin_family == AF_INET {
                            let gw_ip = Ipv4Addr::from(sin.sin_addr.to_ne_bytes());
                            if !gw_ip.is_unspecified() && !gw_ip.is_loopback() {
                                has_gateway = true;
                                break;
                            }
                        }
                    }
                    gw = g.next;
                }

                let metric = entry.ipv4_metric;
                let mut unicast = entry.first_unicast_address;
                while !unicast.is_null() {
                    let u = unsafe { &*unicast };
                    if !u.address.lp_sockaddr.is_null()
                        && u.dad_state == IP_DAD_STATE_PREFERRED
                        && u.address.i_sockaddr_length >= 0
                        && (u.address.i_sockaddr_length as usize) >= std::mem::size_of::<SockAddrIn>()
                    {
                        let sin = unsafe { std::ptr::read_unaligned(u.address.lp_sockaddr) };
                        if sin.sin_family == AF_INET {
                            let ip = Ipv4Addr::from(sin.sin_addr.to_ne_bytes());
                            if tailscale_only {
                                if matches!(ip.octets(), [100, 64..=127, _, _]) {
                                    primary_v4.push((metric, ip));
                                }
                            } else if is_local_hint_ipv4(ip) {
                                if has_gateway && is_rfc1918_ipv4(ip) {
                                    primary_v4.push((metric, ip));
                                } else {
                                    secondary_v4.push((u8::from(!is_rfc1918_ipv4(ip)), metric, ip));
                                }
                            }
                        }
                    }
                    unicast = u.next;
                }
            }
        }
        adapter = entry.next;
    }

    primary_v4.sort_by_key(|(metric, _)| *metric);
    secondary_v4.sort_by_key(|(not_rfc1918, metric, _)| (*not_rfc1918, *metric));

    let mut out = Vec::with_capacity(primary_v4.len() + secondary_v4.len());
    for (_, ip) in primary_v4 {
        if !out.contains(&ip) {
            out.push(ip);
        }
    }
    for (_, _, ip) in secondary_v4 {
        if !out.contains(&ip) {
            out.push(ip);
        }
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
    #[cfg(windows)]
    {
        candidates.extend(enumerate_windows_ipv4_addrs());
    }
    // Only fall back to an outbound 8.8.8.8 UDP route probe on non-Windows or if
    // adapter enumeration returned empty, so a VPN/TUN default route (e.g. 10.8.0.2)
    // can never jump ahead of physical gateway-bearing LAN NICs.
    if candidates.is_empty() {
        if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
            if sock.connect("8.8.8.8:80").is_ok() {
                if let Ok(local) = sock.local_addr() {
                    if let std::net::IpAddr::V4(v4) = local.ip() {
                        candidates.push(v4);
                    }
                }
            }
        }
    }
    filter_lan_ipv4_candidates(candidates)
}

#[cfg(windows)]
fn is_running_elevated() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0
        || token.is_null()
    {
        return true;
    }
    let mut elevation = TOKEN_ELEVATION::default();
    let mut needed = 0u32;
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut needed,
        )
    };
    unsafe { CloseHandle(token) };
    ok == 0 || elevation.TokenIsElevated != 0
}

#[cfg(windows)]
fn is_safe_non_reparse_chain(path: &std::path::Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileAttributesW, FILE_ATTRIBUTE_REPARSE_POINT, INVALID_FILE_ATTRIBUTES,
    };

    for ancestor in path.ancestors() {
        if ancestor.parent().is_none() {
            break;
        }
        let w: Vec<u16> = ancestor.as_os_str().encode_wide().chain(Some(0)).collect();
        let attrs = unsafe { GetFileAttributesW(w.as_ptr()) };
        if attrs == INVALID_FILE_ATTRIBUTES || (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return false;
        }
    }
    true
}

#[cfg(windows)]
fn is_trusted_tailscale_exe(candidate: &std::path::Path, from_local_appdata: bool) -> bool {
    if !candidate.is_file() || !is_safe_non_reparse_chain(candidate) {
        return false;
    }
    if !from_local_appdata {
        return true;
    }
    if is_running_elevated() {
        return false;
    }
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{LocalFree, ERROR_SUCCESS, HLOCAL};
    use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{
        CreateWellKnownSid, EqualSid, GetAce, GetAclInformation, WinAuthenticatedUserSid,
        WinBuiltinUsersSid, WinWorldSid, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
        ACL_SIZE_INFORMATION, AclSizeInformation, DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
        PSID,
    };

    const WRITE_MASK: u32 = 0x4000_0000
        | 0x1000_0000
        | 0x0008_0000
        | 0x0004_0000
        | 0x0000_0002
        | 0x0000_0004
        | 0x0000_0100;

    let path_not_publicly_writable = |target: &std::path::Path| -> bool {
        let w: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        if unsafe {
            GetNamedSecurityInfoW(
                w.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut dacl,
                std::ptr::null_mut(),
                &mut sd,
            )
        } != ERROR_SUCCESS
        {
            return false;
        }
        struct SdGuard(PSECURITY_DESCRIPTOR);
        impl Drop for SdGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe { LocalFree(self.0 as HLOCAL) };
                }
            }
        }
        let _sd = SdGuard(sd);
        if dacl.is_null() {
            return false;
        }
        let mut untrusted = Vec::new();
        for wk in [WinWorldSid, WinBuiltinUsersSid, WinAuthenticatedUserSid] {
            let mut sz = 68u32;
            let mut buf = vec![0u8; sz as usize];
            if unsafe {
                CreateWellKnownSid(wk, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut sz)
            } != 0
            {
                untrusted.push(buf);
            }
        }
        let mut info = ACL_SIZE_INFORMATION::default();
        if unsafe {
            GetAclInformation(
                dacl.cast(),
                (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
                std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
                AclSizeInformation,
            )
        } == 0
        {
            return false;
        }
        for idx in 0..info.AceCount {
            let mut ace_ptr: *mut c_void = std::ptr::null_mut();
            if unsafe { GetAce(dacl.cast(), idx, &mut ace_ptr) } == 0 || ace_ptr.is_null() {
                continue;
            }
            let hdr = unsafe { &*ace_ptr.cast::<ACE_HEADER>() };
            if hdr.AceType == 0 {
                let ace = unsafe { &*ace_ptr.cast::<ACCESS_ALLOWED_ACE>() };
                if (ace.Mask & WRITE_MASK) == 0 {
                    continue;
                }
                let sid = (&ace.SidStart as *const u32) as PSID;
                if untrusted
                    .iter()
                    .any(|u| unsafe { EqualSid(sid, u.as_ptr().cast_mut().cast()) } != 0)
                {
                    return false;
                }
            }
        }
        true
    };

    candidate
        .parent()
        .is_some_and(|parent| path_not_publicly_writable(parent) && path_not_publicly_writable(candidate))
}

fn resolve_tailscale_executable() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Ok(base) = std::env::var(var) {
                if !base.trim().is_empty() {
                    let candidate = PathBuf::from(base).join("Tailscale").join("tailscale.exe");
                    if is_trusted_tailscale_exe(&candidate, false) {
                        return Some(candidate);
                    }
                }
            }
        }
        if !is_running_elevated() {
            if let Ok(base) = std::env::var("LOCALAPPDATA") {
                if !base.trim().is_empty() {
                    let candidate = PathBuf::from(base).join("Tailscale").join("tailscale.exe");
                    if is_trusted_tailscale_exe(&candidate, true) {
                        return Some(candidate);
                    }
                }
            }
        }
        let default = PathBuf::from(r"C:\Program Files\Tailscale\tailscale.exe");
        is_trusted_tailscale_exe(&default, false).then_some(default)
    }
    #[cfg(not(windows))]
    {
        for candidate in [
            "/usr/bin/tailscale",
            "/usr/local/bin/tailscale",
            "/opt/homebrew/bin/tailscale",
            "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
        ] {
            let p = PathBuf::from(candidate);
            if p.is_file() {
                return Some(p);
            }
        }
        None
    }
}

#[cfg(windows)]
fn tailscale_service_health(
    state: crate::service_control::ServiceRunState,
    tunnel_ip: Option<std::net::Ipv4Addr>,
) -> (ComponentHealth, Option<String>) {
    use crate::service_control::ServiceRunState;
    let (health, summary, ip) = match (state, tunnel_ip) {
        (ServiceRunState::Running, Some(ip)) =>
            (ComponentState::Ready, "Tailscale tunnel active", Some(ip.to_string())),
        (ServiceRunState::Running, None) =>
            (ComponentState::NeedsAttention, "Tailscale service running, tunnel address unavailable", None),
        (ServiceRunState::Stopped, _) =>
            (ComponentState::Stopped, "Tailscale service stopped", None),
        (ServiceRunState::NotInstalled, _) =>
            (ComponentState::Missing, "Tailscale service and CLI not found", None),
        _ => (ComponentState::Unknown, "Unable to verify Tailscale service status", None),
    };
    (ComponentHealth::new("Tailscale", health, summary, ip.clone()), ip)
}

pub(crate) fn probe_tailscale() -> (ComponentHealth, Option<String>) {
    probe_tailscale_with_cli(resolve_tailscale_executable())
}

#[cfg(windows)]
#[test]
#[ignore = "requires a running Tailscale service with a live IPv4 adapter"]
fn live_tailscale_without_cli() {
    let (health, address) = probe_tailscale_with_cli(None);
    assert_eq!(health.state, ComponentState::Ready);
    assert!(address.is_some());
    assert!(address == probe_tailscale().1);
}

fn probe_tailscale_with_cli(exe: Option<PathBuf>) -> (ComponentHealth, Option<String>) {
    let Some(exe) = exe else {
        // Detect custom installs without executing an arbitrary PATH entry.
        #[cfg(windows)]
        {
            let status = crate::service_control::query_service_status("Tailscale");
            let ip = if status.state == crate::service_control::ServiceRunState::Running {
                windows_adapter_ipv4_addrs(true).into_iter().next()
            } else {
                None
            };
            return tailscale_service_health(status.state, ip);
        }
        #[cfg(not(windows))]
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
    let mut cmd = Command::new(exe);
    cmd.args(["status", "--json", "--peers=false"]);
    let Some(output) = run_command_with_timeout(cmd, Duration::from_millis(2000)) else {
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
        let Some((host, port_str)) = trimmed.split_once(':') else {
            return Err(format!("Invalid port in target: {trimmed}"));
        };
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
    let candidates = ["piulink-stream-host.exe", "PiuLink.Engine.exe"];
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
        format!("{} enabled PiuLink inbound rule(s)", all_allows.len()),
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
    let Some(output) = run_command_with_timeout(cmd, Duration::from_millis(2500)) else {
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
    #[cfg(windows)]
    fn nonstandard_tailscale_install_requires_running_service_and_active_tunnel_for_ready() {
        use crate::service_control::ServiceRunState;
        assert!(super::is_tailscale_adapter("renamed", "Tailscale Tunnel"));
        assert!(!super::is_tailscale_adapter("Tailscale", "Other VPN"));
        let ip = Some(std::net::Ipv4Addr::new(100, 65, 1, 2));
        for (state, address, expected) in [
            (ServiceRunState::Running, ip, super::ComponentState::Ready),
            (ServiceRunState::Running, None, super::ComponentState::NeedsAttention),
            (ServiceRunState::Stopped, ip, super::ComponentState::Stopped),
            (ServiceRunState::NotInstalled, ip, super::ComponentState::Missing),
            (ServiceRunState::AccessDenied, ip, super::ComponentState::Unknown),
        ] {
            let (health, hint) = super::tailscale_service_health(state, address);
            assert_eq!(health.state, expected);
            assert_eq!(hint.is_some(), expected == super::ComponentState::Ready);
        }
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
    fn windows_virtual_vpn_wsl_and_bluetooth_adapters_are_excluded() {
        for excluded_name in [
            "vEthernet (WSL)",
            "vEthernet (Default Switch)",
            "VMware Network Adapter VMnet8",
            "VirtualBox Host-Only Network",
            "Radmin VPN",
            "Tailscale",
            "ZeroTier One",
            "WireGuard Tunnel",
            "Meta",
            "Clash",
            "Mihomo",
            "Bluetooth Network Connection",
            "蓝牙网络连接",
            "本地连接* 12",
            "Local Area Connection* 9",
        ] {
            assert!(
                !is_physical_windows_adapter_name(excluded_name),
                "{excluded_name} should be excluded by FriendlyName"
            );
        }
        for physical_name in ["Ethernet", "Ethernet 2", "以太网", "Wi-Fi", "WLAN"] {
            assert!(
                is_physical_windows_adapter_name(physical_name),
                "{physical_name} should be allowed by FriendlyName"
            );
        }
        for virtual_desc in [
            "Wintun Userspace Tunnel",
            "TAP-Windows Adapter V9",
            "Hyper-V Virtual Ethernet Adapter",
            "VMware Virtual Ethernet Adapter for VMnet8",
            "VirtualBox Host-Only Ethernet Adapter",
            "Microsoft Wi-Fi Direct Virtual Adapter",
            "Bluetooth Device (Personal Area Network)",
            "WireGuard Tunnel",
            "Cisco AnyConnect Secure Mobility Client Virtual Miniport Adapter",
        ] {
            assert!(
                is_virtual_windows_adapter_description(virtual_desc),
                "{virtual_desc} should be flagged virtual by Description"
            );
        }
        for real_desc in [
            "Intel(R) Wi-Fi 6E AX211 160MHz",
            "Realtek PCIe 2.5GbE Family Controller",
            "Intel(R) Ethernet Controller I226-V",
        ] {
            assert!(
                !is_virtual_windows_adapter_description(real_desc),
                "{real_desc} should be allowed by Description"
            );
        }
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

    #[test]
    fn diagnostics_check_finishes_within_local_access_ipc_budget() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-diag-perf-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let start = Instant::now();
        let snap = HostDiagnosticsService::new(HostConfig::new(dir.clone())).check();
        let elapsed = start.elapsed();
        assert!(!snap.checked_at.is_empty());
        assert!(
            elapsed < Duration::from_millis(3500),
            "HostDiagnosticsService::check took {elapsed:?}, exceeding LocalAccess budget"
        );
    }
}
