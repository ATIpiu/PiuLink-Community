use super::paths::{host_profile_dir, local_rfc1918_ipv4s};
use super::MacRuntime;
use crate::state::{
    parse_arp_an_lan_ipv4s, parse_dns_sd_addr_ips, parse_dns_sd_browse_instances,
    parse_dns_sd_lookup_targets, DeviceEntry, DiscoveredHost,
};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

// --- LAN Discovery (`dns-sd` + HTTP GET /serverinfo) ---

#[derive(Debug)]
pub struct ServerInfo {
    pub hostname: String,
    pub uniqueid: String,
    pub https_port: Option<u16>,
    pub external_port: Option<u16>,
    pub companion_port: Option<u16>,
    pub device_access: Option<String>,
    pub mac: Option<String>,
}

fn is_clash_tun_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 198 && (b & 0xfe) == 18
}

fn normalize_mac_address(raw: &str) -> Option<String> {
    let parts: Vec<&str> = raw
        .trim()
        .split(|c| c == ':' || c == '-')
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() != 6 {
        return None;
    }
    let mut bytes = [0u8; 6];
    for (i, part) in parts.iter().enumerate() {
        bytes[i] = u8::from_str_radix(part, 16).ok()?;
    }
    if bytes.iter().all(|&b| b == 0) || (bytes[0] & 1) != 0 {
        return None;
    }
    Some(format!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5]
    ))
}

fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].trim().to_owned())
}

pub fn parse_serverinfo_xml(xml: &str) -> Option<ServerInfo> {
    let hostname = extract_xml_tag(xml, "hostname").unwrap_or_default();
    let uniqueid = extract_xml_tag(xml, "uniqueid").unwrap_or_default();
    if hostname.is_empty() && uniqueid.is_empty() {
        return None;
    }
    Some(ServerInfo {
        hostname,
        uniqueid,
        https_port: extract_xml_tag(xml, "HttpsPort").and_then(|s| s.parse().ok()),
        external_port: extract_xml_tag(xml, "ExternalPort").and_then(|s| s.parse().ok()),
        companion_port: extract_xml_tag(xml, "PiuLinkCompanionPort").and_then(|s| s.parse().ok()),
        device_access: extract_xml_tag(xml, "PiuLinkDeviceAccess"),
        mac: extract_xml_tag(xml, "mac").and_then(|m| normalize_mac_address(&m)),
    })
}

fn fetch_serverinfo_with_timeout(
    ip: IpAddr,
    port: u16,
    connect_timeout: Duration,
) -> Option<ServerInfo> {
    let addr = SocketAddr::new(ip, port);
    let mut stream = TcpStream::connect_timeout(&addr, connect_timeout).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1200)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(600)));
    let host_hdr = match ip {
        IpAddr::V4(v4) => format!("{v4}:{port}"),
        IpAddr::V6(v6) => format!("[{v6}]:{port}"),
    };
    let req = format!(
        "GET /serverinfo HTTP/1.1\r\nHost: {host_hdr}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).ok()?;
    let mut buf = Vec::with_capacity(8192);
    let _ = stream.take(16384).read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    if !text.starts_with("HTTP/") {
        return None;
    }
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or(&text);
    parse_serverinfo_xml(body)
}

fn fetch_serverinfo(ip: IpAddr, port: u16) -> Option<ServerInfo> {
    fetch_serverinfo_with_timeout(ip, port, Duration::from_millis(1200))
}

fn run_dns_sd_bounded(args: &[&str], budget: Duration) -> String {
    let bin = if std::path::Path::new("/usr/bin/dns-sd").exists() {
        "/usr/bin/dns-sd"
    } else {
        "dns-sd"
    };
    let Ok(mut child) = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return String::new();
    };
    let stdout = child.stdout.take();
    let reader = thread::spawn(move || {
        let mut out = String::new();
        if let Some(mut s) = stdout {
            let _ = s.read_to_string(&mut out);
        }
        out
    });
    thread::sleep(budget);
    let _ = child.kill();
    let _ = child.wait();
    reader.join().unwrap_or_default()
}

pub fn local_host_uniqueid() -> Option<String> {
    let raw = fs::read_to_string(host_profile_dir().join("state.json")).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    val.get("root")
        .and_then(|r| r.get("uniqueid"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn local_all_interface_ips() -> BTreeSet<IpAddr> {
    let mut ips = BTreeSet::new();
    for v4 in local_rfc1918_ipv4s() {
        ips.insert(IpAddr::V4(v4));
    }
    if let Ok(out) = Command::new("/sbin/ifconfig").output() {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            let t = line.trim();
            if let Some(rest) = t.strip_prefix("inet ") {
                if let Some(tok) = rest.split_whitespace().next() {
                    if let Ok(ip) = tok.parse::<IpAddr>() {
                        ips.insert(ip);
                    }
                }
            } else if let Some(rest) = t.strip_prefix("inet6 ") {
                if let Some(tok) = rest.split_whitespace().next() {
                    let clean = tok.split('%').next().unwrap_or(tok);
                    if let Ok(ip) = clean.parse::<IpAddr>() {
                        ips.insert(ip);
                    }
                }
            }
        }
    }
    ips
}

pub fn extract_host_from_target(raw_target: &str) -> &str {
    let trimmed = raw_target.trim();
    if trimmed.starts_with('[') {
        trimmed
            .split(']')
            .next()
            .unwrap_or(trimmed)
            .trim_start_matches('[')
    } else if trimmed.matches(':').count() == 1 {
        trimmed.rsplit_once(':').map(|(h, _)| h).unwrap_or(trimmed)
    } else {
        trimmed
    }
}

pub fn format_host_port(host: &str, port: u16) -> String {
    let bare = host.trim().trim_matches(['[', ']']);
    if bare.contains(':') {
        format!("[{bare}]:{port}")
    } else {
        format!("{bare}:{port}")
    }
}

pub fn is_self_host_address(raw_target: &str) -> bool {
    let trimmed = raw_target.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("https://")
        || trimmed.starts_with("http://")
    {
        return false;
    }
    let host_part = extract_host_from_target(trimmed);
    let host_no_zone = host_part.split('%').next().unwrap_or(host_part);
    if host_no_zone.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let Ok(ip) = host_no_zone.parse::<IpAddr>() else {
        return false;
    };
    if ip.is_loopback() || ip.is_unspecified() {
        return true;
    }
    local_all_interface_ips().contains(&ip)
}

fn is_ipv6_link_local(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) == 0xfe80)
}

fn resolve_mdns_host_ips(host_clean: &str, port: u16) -> Vec<IpAddr> {
    let mut ips: Vec<IpAddr> = Vec::new();
    if let Ok(ip) = host_clean.parse::<IpAddr>() {
        ips.push(ip);
        return ips;
    }
    if let Ok(addrs) = (host_clean, port).to_socket_addrs() {
        let mut sorted: Vec<SocketAddr> = addrs.collect();
        sorted.sort_by_key(|a| if a.is_ipv4() { 0 } else { 1 });
        for sa in sorted {
            let ip = sa.ip();
            if !is_ipv6_link_local(ip) && !ips.contains(&ip) {
                ips.push(ip);
            }
        }
    }
    if !ips.iter().any(IpAddr::is_ipv4) {
        let host_dot = if host_clean.ends_with('.') {
            host_clean.to_owned()
        } else {
            format!("{host_clean}.")
        };
        let out = run_dns_sd_bounded(&["-G", "v4v6", &host_dot], Duration::from_millis(750));
        for ip in parse_dns_sd_addr_ips(&out) {
            if !is_ipv6_link_local(ip) && !ips.contains(&ip) {
                ips.push(ip);
            }
        }
        ips.sort_by_key(|ip| if ip.is_ipv4() { 0 } else { 1 });
    }
    ips
}

fn arp_table_lan_ipv4s() -> Vec<Ipv4Addr> {
    let Ok(out) = Command::new("/usr/sbin/arp").arg("-an").output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    parse_arp_an_lan_ipv4s(&String::from_utf8_lossy(&out.stdout))
}

pub fn discover_lan_hosts() -> Vec<DiscoveredHost> {
    discover_lan_hosts_with_port(None)
}

pub fn discover_lan_hosts_with_port(custom_port: Option<u16>) -> Vec<DiscoveredHost> {
    let self_ips = local_all_interface_ips();
    let self_uid = local_host_uniqueid();
    let fallback_port = custom_port.unwrap_or(48989);

    // Run mDNS browse and ARP neighbor collection concurrently so LAN discovery
    // succeeds even when routers block mDNS multicast or Bonjour is unavailable.
    let arp_handle = thread::spawn(arp_table_lan_ipv4s);
    let browse_out =
        run_dns_sd_bounded(&["-B", "_nvstream._tcp", "local."], Duration::from_millis(1200));
    let instances = parse_dns_sd_browse_instances(&browse_out);

    // Resolve up to 16 mDNS instances in parallel.
    let mut lookup_handles = Vec::new();
    for instance in instances.into_iter().take(16) {
        let self_ips_clone = self_ips.clone();
        lookup_handles.push(thread::spawn(move || {
            let lookup_out = run_dns_sd_bounded(
                &["-L", &instance, "_nvstream._tcp", "local."],
                Duration::from_millis(700),
            );
            let mut results: Vec<(String, String, ServerInfo)> = Vec::new();
            for (host_clean, srv_port) in parse_dns_sd_lookup_targets(&lookup_out) {
                let ips = resolve_mdns_host_ips(&host_clean, srv_port);
                let mut ports_to_try = vec![srv_port];
                if let Some(cp) = custom_port {
                    if cp != srv_port {
                        ports_to_try.push(cp);
                    }
                }
                let mut verified = false;
                let mut first_candidate_ep: Option<String> = None;
                'ip_loop: for ip in ips {
                    if ip.is_loopback()
                        || self_ips_clone.contains(&ip)
                        || is_ipv6_link_local(ip)
                        || matches!(ip, IpAddr::V4(v4) if is_clash_tun_ipv4(v4) || v4.is_link_local())
                    {
                        continue;
                    }
                    if first_candidate_ep.is_none() {
                        first_candidate_ep = Some(match ip {
                            IpAddr::V4(v4) => format!("{v4}:{srv_port}"),
                            IpAddr::V6(v6) => format!("[{v6}]:{srv_port}"),
                        });
                    }
                    for &port in &ports_to_try {
                        if let Some(info) = fetch_serverinfo(ip, port) {
                            let ep = match ip {
                                IpAddr::V4(v4) => format!("{v4}:{port}"),
                                IpAddr::V6(v6) => format!("[{v6}]:{port}"),
                            };
                            results.push((instance.clone(), ep, info));
                            verified = true;
                            break 'ip_loop;
                        }
                    }
                }
                if !verified {
                    if let Some(ep) = first_candidate_ep {
                        results.push((
                            instance.clone(),
                            ep,
                            ServerInfo {
                                hostname: instance.clone(),
                                uniqueid: String::new(),
                                https_port: None,
                                external_port: Some(srv_port),
                                companion_port: None,
                                device_access: None,
                                mac: None,
                            },
                        ));
                    }
                }
            }
            results
        }));
    }

    let mut seen_addrs = BTreeSet::new();
    let mut seen_uids = BTreeSet::new();
    let mut discovered = Vec::new();

    fn push_candidate(
        self_uid: Option<&str>,
        seen_addrs: &mut BTreeSet<String>,
        seen_uids: &mut BTreeSet<String>,
        discovered: &mut Vec<DiscoveredHost>,
        fallback_name: String,
        ep: String,
        info: ServerInfo,
    ) {
        if self_uid
            .is_some_and(|uid| !uid.is_empty() && uid.eq_ignore_ascii_case(&info.uniqueid))
        {
            return;
        }
        if !info.uniqueid.is_empty() && !seen_uids.insert(info.uniqueid.to_ascii_lowercase()) {
            return;
        }
        if !seen_addrs.insert(ep.clone()) {
            return;
        }
        let name = if info.hostname.is_empty() {
            fallback_name
        } else {
            info.hostname
        };
        discovered.push(DiscoveredHost { name, address: ep });
    }

    for handle in lookup_handles {
        if let Ok(items) = handle.join() {
            for (instance, ep, info) in items {
                push_candidate(
                    self_uid.as_deref(),
                    &mut seen_addrs,
                    &mut seen_uids,
                    &mut discovered,
                    instance,
                    ep,
                    info,
                );
            }
        }
    }

    // Probe active LAN ARP neighbors on the configured discovery port (default 48989)
    // in parallel, catching hosts whose mDNS advertisements were dropped or disabled.
    let arp_ips: Vec<Ipv4Addr> = arp_handle
        .join()
        .unwrap_or_default()
        .into_iter()
        .filter(|v4| {
            let ip = IpAddr::V4(*v4);
            let ep = format!("{v4}:{fallback_port}");
            !v4.is_loopback()
                && !v4.is_link_local()
                && !is_clash_tun_ipv4(*v4)
                && !self_ips.contains(&ip)
                && !seen_addrs.contains(&ep)
        })
        .take(64)
        .collect();

    if !arp_ips.is_empty() {
        let mut probe_handles = Vec::with_capacity(arp_ips.len());
        for v4 in arp_ips {
            probe_handles.push(thread::spawn(move || {
                fetch_serverinfo_with_timeout(
                    IpAddr::V4(v4),
                    fallback_port,
                    Duration::from_millis(400),
                )
                .map(|info| (v4, info))
            }));
        }
        for handle in probe_handles {
            if let Ok(Some((v4, info))) = handle.join() {
                let ep = format!("{v4}:{fallback_port}");
                push_candidate(
                    self_uid.as_deref(),
                    &mut seen_addrs,
                    &mut seen_uids,
                    &mut discovered,
                    v4.to_string(),
                    ep,
                    info,
                );
            }
        }
    }

    discovered
}

impl MacRuntime {
    pub fn read_device_mac(&self, device: &DeviceEntry) -> Result<String, String> {
        let raw_addr = device
            .preferred_route_id
            .as_deref()
            .and_then(|rid| device.routes.iter().find(|r| r.id == rid))
            .map(|r| r.address.as_str())
            .or_else(|| device.routes.iter().find(|r| r.active).map(|r| r.address.as_str()))
            .unwrap_or(device.address.as_str())
            .trim();
        if raw_addr.is_empty() || raw_addr.starts_with("http://") || raw_addr.starts_with("https://") {
            return Err("当前设备地址不支持自动读取 MAC 地址。".into());
        }
        let (host, port) = if let Some(rest) = raw_addr.strip_prefix('[') {
            if let Some((h, tail)) = rest.split_once(']') {
                let p = tail
                    .strip_prefix(':')
                    .and_then(|s| s.parse::<u16>().ok())
                    .unwrap_or(48989);
                (h.to_owned(), p)
            } else {
                (raw_addr.to_owned(), 48989)
            }
        } else if let Some((h, p_str)) = raw_addr.rsplit_once(':') {
            if let Ok(p) = p_str.parse::<u16>() {
                (h.to_owned(), p)
            } else {
                (raw_addr.to_owned(), 48989)
            }
        } else {
            (raw_addr.to_owned(), 48989)
        };

        let mut resolved_ips: Vec<IpAddr> = Vec::new();
        if let Ok(ip) = host.parse::<IpAddr>() {
            resolved_ips.push(ip);
        }
        if let Ok(addrs) = (host.as_str(), port).to_socket_addrs() {
            for sa in addrs {
                if !resolved_ips.contains(&sa.ip()) {
                    resolved_ips.push(sa.ip());
                }
                if let Some(info) = fetch_serverinfo(sa.ip(), port) {
                    if let Some(mac) = info.mac {
                        return Ok(mac);
                    }
                }
            }
        }

        for ip in resolved_ips {
            let ip_str = ip.to_string();
            if let Ok(out) = Command::new("/usr/sbin/arp").args(["-n", &ip_str]).output() {
                if out.status.success() {
                    let text = String::from_utf8_lossy(&out.stdout);
                    for token in text.split_whitespace() {
                        if let Some(mac) = normalize_mac_address(token) {
                            return Ok(mac);
                        }
                    }
                }
            }
        }
        Err("无法从主机或局域网 ARP 表读取有效 MAC 地址。".into())
    }
}
