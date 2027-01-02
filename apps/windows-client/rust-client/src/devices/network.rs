use super::{check_cancelled, configured_default_port, Endpoint, SaveError};
use crate::commands::Device;
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    io,
    net::{IpAddr, Ipv4Addr, ToSocketAddrs, UdpSocket},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use ureq::Agent;
use uuid::Uuid;
use zeroize::Zeroizing;

const SERVER_INFO_LIMIT: u64 = 32_768;

#[derive(Clone, Copy)]
struct Interface {
    address: Ipv4Addr,
    prefix: u8,
    active: bool,
}

pub(super) fn discover(cancelled: &AtomicBool) -> Result<Vec<Device>, String> {
    let interfaces =
        ipv4_interfaces().map_err(|error| format!("无法读取本机网络接口（{error}）。"))?;
    let self_uid = local_host_uniqueid();
    let addresses = candidates(&interfaces);
    let scan_port = configured_default_port();
    let agent = direct_http(Duration::from_millis(450));
    let next = AtomicUsize::new(0);
    let (tx, rx) = mpsc::channel();
    thread::scope(|scope| {
        for _ in 0..addresses.len().min(48) {
            let (next, addresses, agent, tx) = (&next, &addresses, &agent, tx.clone());
            scope.spawn(move || {
                while !cancelled.load(Ordering::Acquire) {
                    let Some(address) = addresses.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        break;
                    };
                    let ip = address.to_string();
                    let endpoint = Endpoint {
                        host: ip.clone(),
                        port: scan_port,
                    };
                    let info = server_info(agent, &endpoint, parse_discovery_info);
                    if let Some(info) = info {
                        let name = info.name.unwrap_or_else(|| ip.clone());
                        let saved_address = endpoint.moonlight_target();
                        if tx
                            .send((
                                info.unique_id,
                                Device {
                                    name,
                                    address: saved_address,
                                    ..Device::default()
                                },
                            ))
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            });
        }
    });
    check_cancelled(cancelled)?;
    drop(tx);
    let mut entries: Vec<_> = rx.into_iter().collect();
    entries.sort_by_cached_key(|(_, device)| (device.name.to_lowercase(), device.address.clone()));
    let mut seen_hosts = std::collections::HashSet::new();
    let mut devices = Vec::with_capacity(entries.len());
    for (unique_id, device) in entries {
        if let Some(id) = unique_id.map(|id| id.to_ascii_lowercase()) {
            if self_uid.as_deref() == Some(id.as_str()) {
                continue;
            }
            if !seen_hosts.insert(id) {
                continue;
            }
        }
        if is_self_host_address(&device.address) {
            continue;
        }
        devices.push(device);
    }
    Ok(devices)
}

fn local_host_uniqueid() -> Option<String> {
    let mut candidates = Vec::new();
    if let Some(base) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(
            std::path::PathBuf::from(base)
                .join("PiuLink")
                .join("RustHost")
                .join("state.json"),
        );
    }
    if let Some(program_data) =
        std::env::var_os("ProgramData").or_else(|| std::env::var_os("PROGRAMDATA"))
    {
        let pd = std::path::PathBuf::from(program_data);
        candidates.push(pd.join("ATIPiu Labs").join("PiuLink Host").join("state.json"));
        candidates.push(pd.join("PiuLink").join("RustHost").join("state.json"));
    }
    for path in candidates {
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        if let Some(uid) = val
            .get("root")
            .and_then(|r| r.get("uniqueid"))
            .and_then(serde_json::Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
        {
            return Some(uid);
        }
    }
    None
}

pub(crate) fn self_connect_allowed() -> bool {
    cfg!(test) || std::env::var("PIULINK_ALLOW_SELF_CONNECT").as_deref() == Ok("1")
}

fn matches_local_computer_name(host: &str) -> bool {
    let Ok(local_name) = std::env::var("COMPUTERNAME") else {
        return false;
    };
    let local_name = local_name.trim();
    if local_name.is_empty() {
        return false;
    }
    let stripped = match host.rsplit_once('.') {
        Some((prefix, suffix)) if !prefix.is_empty() && suffix.eq_ignore_ascii_case("local") => {
            prefix
        }
        _ => host,
    };
    host.eq_ignore_ascii_case(local_name) || stripped.eq_ignore_ascii_case(local_name)
}

pub(crate) fn matches_self_host_address(raw_target: &str) -> bool {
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
    if host_no_zone.eq_ignore_ascii_case("localhost")
        || matches_local_computer_name(host_no_zone)
    {
        return true;
    }
    let Ok(ip) = host_no_zone.parse::<IpAddr>() else {
        return false;
    };
    let ip = ip.to_canonical();
    let is_exact_localhost = match ip {
        IpAddr::V4(v4) => v4 == Ipv4Addr::LOCALHOST,
        IpAddr::V6(v6) => v6 == std::net::Ipv6Addr::LOCALHOST,
    };
    if is_exact_localhost || ip.is_unspecified() {
        return true;
    }
    // PiuLink P2P virtual tunnels bind 127.1..=254.y.z; never classify them as local machine.
    if matches!(ip, IpAddr::V4(v4) if v4.is_loopback()) {
        return false;
    }
    // Let Winsock check all local unicast addresses, including VPN adapters
    // and IPv6. Binding port zero sends no packets and needs no DNS lookup.
    !ip.is_multicast()
        && !matches!(ip, IpAddr::V4(v4) if v4.is_broadcast())
        && std::net::UdpSocket::bind((ip, 0)).is_ok()
}

pub(crate) fn is_self_host_address(raw_target: &str) -> bool {
    if self_connect_allowed() {
        return false;
    }
    matches_self_host_address(raw_target)
}

fn candidates(interfaces: &[Interface]) -> Vec<Ipv4Addr> {
    let local: BTreeSet<_> = interfaces
        .iter()
        .map(|interface| u32::from(interface.address))
        .collect();
    let mut addresses = BTreeSet::new();
    for interface in interfaces {
        if !interface.active
            || !interface.address.is_private()
            || !(24..=30).contains(&interface.prefix)
        {
            continue;
        }
        let mask = subnet_mask(interface.prefix);
        let network = u32::from(interface.address) & mask;
        let broadcast = network | !mask;
        addresses.extend((network + 1..broadcast).filter(|candidate| !local.contains(candidate)));
    }
    addresses.into_iter().map(Ipv4Addr::from).collect()
}

fn subnet_mask(prefix: u8) -> u32 {
    u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0)
}

// A VPN adapter can have a /32 address and independent routes to remote
// subnets. Never use the default Internet route or expand discovery scans.
fn routed_private_hint(target: Ipv4Addr) -> bool {
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetBestRoute, MIB_IPFORWARDROW};
    if !target.is_private() {
        return false;
    }
    let mut row = MIB_IPFORWARDROW::default();
    let destination = u32::from_ne_bytes(target.octets());
    // SAFETY: row is writable for the duration of this synchronous call.
    if unsafe { GetBestRoute(destination, 0, &mut row) } != 0 {
        return false;
    }
    private_route_mask(target, u32::from_be(row.dwForwardMask))
}

fn private_route_mask(target: Ipv4Addr, mask: u32) -> bool {
    let min_prefix = match target.octets() {
        [10, ..] => 8,
        [172, 16..=31, ..] => 12,
        [192, 168, ..] => 16,
        _ => return false,
    };
    mask.leading_ones() >= min_prefix && mask.count_ones() == mask.leading_ones()
}

#[test]
fn overlay_routes_accept_private_host_and_subnet_but_not_split_defaults() {
    let addr = Ipv4Addr::new(10, 9, 8, 7);
    for prefix in [8, 16, 24, 32] {
        assert!(private_route_mask(addr, subnet_mask(prefix)));
    }
    for mask in [0, 0x80000000, 0xff00ff00] {
        assert!(!private_route_mask(addr, mask));
    }
    assert!(!private_route_mask(Ipv4Addr::new(192, 168, 3, 4), 0xff000000));
    assert!(!private_route_mask(Ipv4Addr::new(198, 18, 3, 4), u32::MAX));
}

#[test]
#[ignore = "needs a private routed peer and a local adapter"]
fn live_private_route_and_local_adapter() {
    let target = std::env::var("PIULINK_TEST_PEER_IPV4").unwrap().parse().unwrap();
    assert!(routed_private_hint(target));
    assert!(!matches_self_host_address(&target.to_string()));
    let local = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    local.connect((target, 48989)).unwrap();
    assert!(matches_self_host_address(&local.local_addr().unwrap().ip().to_string()));
}

pub(super) fn on_link_ipv4(endpoint: &Endpoint) -> bool {
    let Ok(target) = endpoint.host.parse::<Ipv4Addr>() else {
        return false;
    };
    if target.is_loopback() || target.is_unspecified() || is_benchmark_or_tun_fake_ip(target) {
        return false;
    }
    enumerate_ipv4_interfaces(false).is_ok_and(|interfaces| {
        interfaces.iter().any(|interface| {
            interface.active
                && (1..=32).contains(&interface.prefix)
                && interface.address != target
                && (u32::from(target) ^ u32::from(interface.address))
                    & subnet_mask(interface.prefix)
                    == 0
        })
    }) || routed_private_hint(target)
}

pub(crate) fn is_local_approval_route(source: IpAddr, target: IpAddr) -> bool {
    match (source.to_canonical(), target.to_canonical()) {
        (IpAddr::V4(source), IpAddr::V4(target)) => ipv4_interfaces().is_ok_and(|interfaces| {
            is_local_approval_route_with_interfaces(
                IpAddr::V4(source),
                IpAddr::V4(target),
                &interfaces,
            )
        }),
        (source, target) => is_local_approval_route_with_interfaces(source, target, &[]),
    }
}

fn is_local_ipv6_link_local(ip: std::net::Ipv6Addr) -> bool {
    (ip.segments()[0] & 0xffc0) == 0xfe80
}

fn is_local_ipv6_ula(ip: std::net::Ipv6Addr) -> bool {
    (ip.segments()[0] & 0xfe00) == 0xfc00
}

fn is_local_approval_route_with_interfaces(
    source: IpAddr,
    target: IpAddr,
    interfaces: &[Interface],
) -> bool {
    match (source.to_canonical(), target.to_canonical()) {
        (IpAddr::V4(source), IpAddr::V4(target)) => {
            if !source.is_private() || !target.is_private() {
                return false;
            }
            interfaces.iter().any(|interface| {
                if !interface.active || interface.address != source || interface.prefix == 0 {
                    return false;
                }
                let mask = subnet_mask(interface.prefix);
                u32::from(source) & mask == u32::from(target) & mask
            })
        }
        (IpAddr::V6(source), IpAddr::V6(target)) => {
            if source.is_loopback()
                || target.is_loopback()
                || source.is_unspecified()
                || target.is_unspecified()
                || source.is_multicast()
                || target.is_multicast()
            {
                return false;
            }
            if is_local_ipv6_link_local(source) && is_local_ipv6_link_local(target) {
                return true;
            }
            is_local_ipv6_ula(source)
                && is_local_ipv6_ula(target)
                && source.segments()[..4] == target.segments()[..4]
        }
        _ => false,
    }
}

fn direct_http(timeout: Duration) -> Agent {
    Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(timeout))
        .proxy(None)
        .build()
        .into()
}

fn server_info<T>(
    agent: &Agent,
    endpoint: &Endpoint,
    parse: impl FnOnce(&roxmltree::Document<'_>) -> Option<T>,
) -> Option<T> {
    let host = if endpoint.host.contains(':') {
        format!("[{}]", endpoint.host)
    } else {
        endpoint.host.clone()
    };
    let response = agent
        .get(format!("http://{host}:{}/serverinfo", endpoint.port))
        .call()
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let xml = response
        .into_body()
        .into_with_config()
        .limit(SERVER_INFO_LIMIT)
        .read_to_string()
        .ok()?;
    parse(&roxmltree::Document::parse(&xml).ok()?)
}

struct DiscoveryInfo {
    name: Option<String>,
    unique_id: Option<String>,
}

#[cfg(test)]
fn parse_discovery(xml: &roxmltree::Document<'_>) -> Option<Option<String>> {
    parse_discovery_info(xml).map(|info| info.name)
}

fn parse_discovery_info(xml: &roxmltree::Document<'_>) -> Option<DiscoveryInfo> {
    let value = |tag| {
        xml.descendants()
            .find(|node| node.has_tag_name(tag))
            .and_then(|node| node.text())
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    value("appversion")?;
    Some(DiscoveryInfo {
        name: value("hostname").map(str::to_owned),
        unique_id: value("uniqueid").map(str::to_owned),
    })
}

pub(super) fn read_host_id(endpoint: &Endpoint, cancelled: &AtomicBool) -> Option<Uuid> {
    if cancelled.load(Ordering::Acquire) {
        return None;
    }
    server_info(
        &direct_http(Duration::from_millis(800)),
        endpoint,
        parse_host_id,
    )
}

pub(super) fn read_host_name(
    endpoint: &Endpoint,
    expected: Option<Uuid>,
    cancelled: &AtomicBool,
) -> Option<String> {
    if cancelled.load(Ordering::Acquire)
        || (expected.is_none() && endpoint.host.parse::<IpAddr>()
            .is_ok_and(|ip| ip.to_canonical().is_loopback()))
    {
        return None;
    }
    server_info(
        &direct_http(Duration::from_millis(800)),
        endpoint,
        |doc| parse_host_name(doc, expected),
    )
}

fn parse_host_name(xml: &roxmltree::Document<'_>, expected: Option<Uuid>) -> Option<String> {
    // A stopped tunnel's local address may now reach our wildcard Host.
    // Check identity in the very same response that supplies the name.
    if expected.is_some() && parse_host_id(xml) != expected {
        return None;
    }
    let root = xml.root_element();
    if root.attribute("status_code")? != "200" {
        return None;
    }
    let name = root
        .children()
        .find(|node| node.has_tag_name("hostname"))?
        .text()?
        .trim();
    (!name.is_empty()).then(|| name.to_owned())
}

pub(super) fn is_self_host_invite(invite: &Invite<'_>) -> bool {
    if self_connect_allowed() {
        return false;
    }
    invite
        .hints
        .iter()
        .any(|hint| is_self_host_address(&hint.address.to_string()))
}

fn parse_host_id(xml: &roxmltree::Document<'_>) -> Option<Uuid> {
    let root = xml.root_element();
    if root.attribute("status_code")? != "200" {
        return None;
    }
    root.children()
        .find(|node| node.has_tag_name("uniqueid"))?
        .text()?
        .trim()
        .parse()
        .ok()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct HintEndpoint {
    address: IpAddr,
    port: Option<u16>,
}

fn parse_hint(hint: &str) -> Option<HintEndpoint> {
    let (address, port) = if let Some(rest) = hint.strip_prefix('[') {
        let (addr, port_str) = rest.split_once("]:")?;
        let ip = IpAddr::V6(addr.parse().ok()?);
        let port: u16 = port_str.parse().ok()?;
        if !(1024..=65514).contains(&port) {
            return None;
        }
        (ip, Some(port))
    } else if let Some((addr, port_str)) = hint.split_once(':') {
        if port_str.contains(':') {
            // Bare IPv6 address without port.
            (hint.parse::<IpAddr>().ok()?, None)
        } else {
            let ip = IpAddr::V4(addr.parse().ok()?);
            let port: u16 = port_str.parse().ok()?;
            if !(1024..=65514).contains(&port) {
                return None;
            }
            (ip, Some(port))
        }
    } else {
        (hint.parse::<IpAddr>().ok()?, None)
    };
    is_local_hint(address).then_some(HintEndpoint { address, port })
}

pub(crate) struct Invite<'a> {
    authority: &'a str,
    pub(crate) room: &'a str,
    pub(crate) host_id: Uuid,
    pub(crate) host_key: Option<&'a str>,
    pub(crate) access_secret: Option<&'a str>,
    hints: Vec<HintEndpoint>,
}

pub(crate) enum DirectInviteError {
    Unavailable,
    Invalid(String),
}

impl<'a> Invite<'a> {
    pub(crate) fn parse(input: &'a str) -> Result<Self, String> {
        let invalid = || "请输入从 PiuLink Host 复制的完整邀请链接。".to_owned();
        let (service, fragment) = input
            .trim()
            .split_once("/piulink/join#")
            .ok_or_else(invalid)?;
        let (scheme, authority) = service.split_once("://").ok_or_else(invalid)?;
        if !scheme.eq_ignore_ascii_case("https")
            || !authority.is_ascii()
            || authority.bytes().any(|byte| byte.is_ascii_whitespace())
            || authority.contains(['/', '?', '#', '\\', '@', '%'])
        {
            return Err(invalid());
        }
        let address = Endpoint::parse(authority).map_err(|_| invalid())?;
        // Explicit brackets prevent the directory URL from reinterpreting an IPv6 host as a port.
        if address.host.contains(':') && !authority.starts_with('[') {
            return Err(invalid());
        }
        let parts: Vec<_> = fragment.splitn(5, '.').collect();
        let is_lower_hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
        let is_upper_hex = |byte: u8| byte.is_ascii_digit() || (b'A'..=b'F').contains(&byte);
        let (room, id, host_key, access_secret, hints) = match parts.as_slice() {
            [room, id] => (*room, *id, None, None, ""),
            [room, id, key, secret]
                if key.len() == 64
                    && key.bytes().all(is_upper_hex)
                    && secret.len() == 64
                    && secret.bytes().all(is_upper_hex) =>
            {
                (*room, *id, Some(*key), Some(*secret), "")
            }
            [room, id, key, secret, hints]
                if key.len() == 64
                    && key.bytes().all(is_upper_hex)
                    && secret.len() == 64
                    && secret.bytes().all(is_upper_hex) =>
            {
                (*room, *id, Some(*key), Some(*secret), *hints)
            }
            _ => return Err(invalid()),
        };
        if room.len() != 64
            || !room.bytes().all(is_lower_hex)
            || id.len() != 36
            || hints.len() > 256
        {
            return Err(invalid());
        }
        let host_id: Uuid = id.parse().map_err(|_| invalid())?;
        let hints: Vec<HintEndpoint> = if hints.is_empty() {
            Vec::new()
        } else {
            hints
                .split('~')
                .filter_map(parse_hint)
                .take(4)
                .collect()
        };
        Ok(Self {
            authority,
            room,
            host_id,
            host_key,
            access_secret,
            hints,
        })
    }

    pub(super) fn resolve(&self, cancelled: &AtomicBool) -> Result<Endpoint, SaveError> {
        self.resolve_direct("", cancelled)
            .map_err(|error| match error {
                DirectInviteError::Unavailable => SaveError::InviteRouteUnavailable,
                DirectInviteError::Invalid(message) => SaveError::Other(message),
            })
    }

    pub(crate) fn service_base(&self) -> String {
        format!("https://{}/piulink/", self.authority.to_ascii_lowercase())
    }

    pub(crate) fn room_prefix(&self) -> &str {
        &self.room[..self.room.len().min(8)]
    }

    pub(crate) fn has_host_key(&self) -> bool {
        self.host_key.is_some()
    }

    pub(crate) fn has_secret(&self) -> bool {
        self.access_secret.is_some()
    }

    pub(crate) fn port_hint(&self) -> Option<u16> {
        self.hints.iter().find_map(|hint| hint.port)
    }

    pub(crate) fn hint_count(&self) -> usize {
        self.hints.len()
    }

    pub(crate) fn hint_kinds(&self) -> Vec<&'static str> {
        self.hints
            .iter()
            .map(|hint| match hint.address {
                IpAddr::V4(v4) => {
                    let [first, second, _, _] = v4.octets();
                    if first == 100 && (64..=127).contains(&second) {
                        "tailscale"
                    } else {
                        "lan_ipv4"
                    }
                }
                IpAddr::V6(_) => "ipv6",
            })
            .collect()
    }

    pub(crate) fn hint_targets(&self) -> Vec<String> {
        self.hints
            .iter()
            .map(|hint| {
                Endpoint {
                    host: hint.address.to_string(),
                    port: hint.port.unwrap_or_else(configured_default_port),
                }
                .moonlight_target()
            })
            .collect()
    }

    pub(crate) fn tunnel_responds(host_id: Uuid, address: Ipv4Addr) -> bool {
        let endpoint = Endpoint {
            host: address.to_string(),
            port: crate::devices::DEFAULT_PORT,
        };
        server_info(&direct_http(Duration::from_millis(750)), &endpoint, parse_host_id)
            == Some(host_id)
    }

    pub(crate) fn verify_route(&self, endpoint: &Endpoint) -> bool {
        server_info(
            &direct_http(Duration::from_secs(3)),
            endpoint,
            parse_host_id,
        ) == Some(self.host_id)
    }

    pub(crate) fn resolve_direct(
        &self,
        cached: &str,
        cancelled: &AtomicBool,
    ) -> Result<Endpoint, DirectInviteError> {
        use DirectInviteError::{Invalid, Unavailable};
        // Fast 750ms LAN/Overlay probe budget so unreachable cross-network hints never stall
        // P2P hole-punching by 3s + 3s = 6s before v2/open starts.
        let direct = direct_http(Duration::from_millis(750));
        check_cancelled(cancelled).map_err(Invalid)?;
        let local_ifaces = enumerate_ipv4_interfaces(false).unwrap_or_default();
        let is_plausible_direct = |ip: IpAddr| -> bool {
            let ip = ip.to_canonical();
            if !is_candidate(ip) {
                return false;
            }
            match ip {
                IpAddr::V4(v4) if v4.is_private() => {
                    // Include VPN routes independent of the adapter prefix.
                    local_ifaces.is_empty()
                        || routed_private_hint(v4)
                        || local_ifaces.iter().any(|iface| {
                            iface.active
                                && (1..=32).contains(&iface.prefix)
                                && (u32::from(v4) ^ u32::from(iface.address))
                                    & subnet_mask(iface.prefix)
                                    == 0
                        })
                }
                // Un-punched public IPv6 TCP :48989 is dropped by Windows/ONT stateful firewalls for 3s;
                // let P2P UDP Stage 0 punch IPv6 directly in <200ms instead of blocking here.
                IpAddr::V6(v6) if !v6.is_unique_local() => false,
                _ => true,
            }
        };
        let mut probed: BTreeSet<HintEndpoint> = BTreeSet::new();
        let hint_port = self.hints.iter().find_map(|hint| hint.port);
        if let Some(cached_ip) = cached
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .ok()
            .map(|ip| ip.to_canonical())
            .filter(|&ip| is_plausible_direct(ip))
        {
            let h = HintEndpoint {
                address: cached_ip,
                port: hint_port,
            };
            probed.insert(h);
            if let Some(endpoint) = self.probe(&direct, [h], cancelled).map_err(Invalid)? {
                return Ok(endpoint);
            }
        }
        let initial_hints: Vec<HintEndpoint> = self
            .hints
            .iter()
            .copied()
            .map(|h| HintEndpoint {
                address: h.address.to_canonical(),
                port: h.port,
            })
            .filter(|h| is_plausible_direct(h.address) && probed.insert(*h))
            .collect();
        if !initial_hints.is_empty() {
            if let Some(endpoint) = self
                .probe(&direct, initial_hints, cancelled)
                .map_err(Invalid)?
            {
                return Ok(endpoint);
            }
        }

        let candidates = crate::devices::candidate_rendezvous_servers(&self.service_base());
        let resolved_addresses =
            resolve_v1_from_candidates(&candidates, self.room, self.host_id, cancelled)?;

        let addresses: Vec<HintEndpoint> = resolved_addresses
            .iter()
            .filter_map(|address| {
                address
                    .trim_matches(['[', ']'])
                    .parse::<IpAddr>()
                    .ok()
                    .map(|ip| HintEndpoint {
                        address: ip.to_canonical(),
                        port: hint_port,
                    })
            })
            .filter(|h| is_plausible_direct(h.address) && probed.insert(*h))
            .collect();
        if addresses.is_empty() {
            return Err(Unavailable);
        }
        self.probe(&direct, addresses, cancelled)
            .map_err(Invalid)?
            .ok_or(Unavailable)
    }

    fn probe(
        &self,
        agent: &Agent,
        addresses: impl IntoIterator<Item = HintEndpoint>,
        cancelled: &AtomicBool,
    ) -> Result<Option<Endpoint>, String> {
        let addresses: BTreeSet<_> = addresses
            .into_iter()
            .map(|hint| HintEndpoint {
                address: hint.address.to_canonical(),
                port: hint.port,
            })
            .filter(|hint| is_candidate(hint.address))
            .collect();
        if addresses.is_empty() {
            return Ok(None);
        }
        let total = addresses.len();
        let (tx, rx) = mpsc::channel();
        let expected_host_id = self.host_id;
        let cancel_flag = std::sync::Arc::new(AtomicBool::new(cancelled.load(Ordering::Acquire)));
        for hint in addresses {
            let tx = tx.clone();
            let agent = agent.clone();
            let cancel_flag = std::sync::Arc::clone(&cancel_flag);
            thread::spawn(move || {
                if cancel_flag.load(Ordering::Acquire) {
                    let _ = tx.send(None);
                    return;
                }
                let endpoint = Endpoint {
                    host: hint.address.to_string(),
                    port: hint.port.unwrap_or_else(configured_default_port),
                };
                if server_info(&agent, &endpoint, parse_host_id) == Some(expected_host_id) {
                    let _ = tx.send(Some(endpoint));
                } else {
                    let _ = tx.send(None);
                }
            });
        }
        drop(tx);
        let mut remaining = total;
        while remaining > 0 {
            if let Err(err) = check_cancelled(cancelled) {
                cancel_flag.store(true, Ordering::Release);
                return Err(err);
            }
            match rx.recv_timeout(Duration::from_millis(40)) {
                Ok(Some(endpoint)) => {
                    cancel_flag.store(true, Ordering::Release);
                    return Ok(Some(endpoint));
                }
                Ok(None) => remaining -= 1,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        if let Err(err) = check_cancelled(cancelled) {
            cancel_flag.store(true, Ordering::Release);
            return Err(err);
        }
        Ok(None)
    }
}

fn resolve_v1_from_candidates(
    candidates: &[String],
    room: &str,
    expected_host_id: Uuid,
    cancelled: &AtomicBool,
) -> Result<Vec<String>, DirectInviteError> {
    use DirectInviteError::{Invalid, Unavailable};

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Presence {
        host_id: String,
        addresses: Vec<String>,
    }

    enum ResolveOutcome {
        Ok(Vec<String>),
        Unavailable,
        HostMismatch(String),
    }

    if candidates.is_empty() {
        return Err(Unavailable);
    }

    let (tx, rx) = mpsc::channel::<ResolveOutcome>();
    let room = Zeroizing::new(room.to_owned());
    let total = candidates.len();

    for base in candidates {
        let tx = tx.clone();
        let base = base.clone();
        let room = room.clone();
        thread::spawn(move || {
            let directory: Agent = Agent::config_builder()
                .max_redirects(0)
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_millis(2500)))
                .proxy(None)
                .build()
                .into();
            let service = format!("{base}v1/resolve");
            let authorization = Zeroizing::new(format!("Bearer {}", room.as_str()));
            let Ok(mut header) = ureq::http::HeaderValue::from_str(&authorization) else {
                let _ = tx.send(ResolveOutcome::Unavailable);
                return;
            };
            header.set_sensitive(true);
            let response = match directory
                .post(service)
                .header("Authorization", header)
                .send_empty()
            {
                Ok(response) if response.status().is_success() => response,
                // v1/resolve is strictly an optional direct-route accelerator.
                // 404 / 429 / 5xx / network errors soft-fallback to v2 P2P signaling.
                Ok(_) | Err(_) => {
                    let _ = tx.send(ResolveOutcome::Unavailable);
                    return;
                }
            };
            let presence: Presence = match response
                .into_body()
                .into_with_config()
                .limit(4096)
                .read_json()
            {
                Ok(p) => p,
                Err(_) => {
                    let _ = tx.send(ResolveOutcome::Unavailable);
                    return;
                }
            };
            if presence.host_id.parse::<Uuid>().ok() != Some(expected_host_id) {
                let _ = tx.send(ResolveOutcome::HostMismatch(
                    "邀请与服务返回的主机信息不符。".into(),
                ));
                return;
            }
            if presence.addresses.is_empty() || presence.addresses.len() > 13 {
                let _ = tx.send(ResolveOutcome::Unavailable);
                return;
            }
            let _ = tx.send(ResolveOutcome::Ok(presence.addresses));
        });
    }
    drop(tx);

    let mut remaining = total;
    let mut host_mismatch: Option<String> = None;
    loop {
        check_cancelled(cancelled).map_err(Invalid)?;
        if remaining == 0 {
            if let Some(msg) = host_mismatch {
                return Err(Invalid(msg));
            }
            return Err(Unavailable);
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(ResolveOutcome::Ok(addresses)) => return Ok(addresses),
            Ok(ResolveOutcome::HostMismatch(msg)) => {
                if host_mismatch.is_none() {
                    host_mismatch = Some(msg);
                }
                remaining -= 1;
            }
            Ok(ResolveOutcome::Unavailable) => {
                remaining -= 1;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                remaining = 0;
            }
        }
    }
}

fn is_benchmark_or_tun_fake_ip(address: Ipv4Addr) -> bool {
    matches!(address.octets(), [198, 18..=19, ..])
}

fn is_candidate(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            let [first, _, _, _] = address.octets();
            !address.is_loopback()
                && !address.is_link_local()
                && !is_benchmark_or_tun_fake_ip(address)
                && (1..224).contains(&first)
        }
        IpAddr::V6(address) => address.octets()[0] >> 5 == 1 || address.is_unique_local(),
    }
}

fn is_local_hint(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            let [first, second, _, _] = address.octets();
            address.is_private() || first == 100 && (64..=127).contains(&second)
        }
        IpAddr::V6(address) => address.is_unique_local(),
    }
}

fn wake_ports(port: u16) -> BTreeSet<u16> {
    [7, 9, 47_009]
        .into_iter()
        .chain(
            [9, 10, 11, 13, 21]
                .into_iter()
                .filter_map(|offset| port.checked_add(offset)),
        )
        .collect()
}

fn subnet_broadcast(address: Ipv4Addr, prefix: u8) -> Option<Ipv4Addr> {
    if !(1..=30).contains(&prefix) {
        return None;
    }
    let mask = subnet_mask(prefix);
    Some(Ipv4Addr::from((u32::from(address) & mask) | !mask))
}

pub(super) fn wake(endpoint: &Endpoint, mac: &str, cancelled: &AtomicBool) -> Result<(), String> {
    let packet = magic_packet(mac).ok_or("此设备保存的 MAC 地址无效。")?;
    let ports = wake_ports(endpoint.port);
    let mut sent = false;

    // Bind per active LAN interface so VPN/TUN or virtual adapters (Clash, WSL, Hyper-V)
    // do not swallow subnet or limited broadcasts before they reach the physical NIC.
    if let Ok(interfaces) = ipv4_interfaces() {
        for iface in interfaces.into_iter().filter(|i| i.active) {
            check_cancelled(cancelled)?;
            let Ok(sock) = UdpSocket::bind((iface.address, 0)) else {
                continue;
            };
            if sock.set_broadcast(true).is_err() {
                continue;
            }
            let _ = sock.set_write_timeout(Some(Duration::from_millis(200)));
            let mut targets = BTreeSet::from([Ipv4Addr::BROADCAST]);
            if let Some(bcast) = subnet_broadcast(iface.address, iface.prefix) {
                targets.insert(bcast);
            }
            for target in targets {
                for &port in &ports {
                    check_cancelled(cancelled)?;
                    sent |= sock.send_to(&packet, (target, port)).is_ok();
                }
            }
        }
    }

    if let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) {
        if socket.set_broadcast(true).is_ok() {
            let _ = socket.set_write_timeout(Some(Duration::from_millis(200)));
            let mut destinations = BTreeSet::new();
            if !sent {
                destinations.insert(Ipv4Addr::BROADCAST);
            }
            destinations.extend(
                host_ipv4(endpoint)
                    .filter(|ip| !ip.is_loopback() && !ip.is_unspecified()),
            );
            for address in destinations {
                for &port in &ports {
                    check_cancelled(cancelled)?;
                    sent |= socket.send_to(&packet, (address, port)).is_ok();
                }
            }
        }
    } else if !sent {
        return Err(wake_error(io::Error::other("socket unavailable")));
    }

    if sent {
        Ok(())
    } else {
        Err("无法发送网络唤醒数据包。".into())
    }
}

fn wake_error(error: io::Error) -> String {
    format!("无法打开网络唤醒套接字（{error}）。")
}

pub(crate) fn magic_packet(mac: &str) -> Option<[u8; 102]> {
    let compact: String = mac.chars().filter(|ch| ch.is_ascii_hexdigit()).collect();
    if compact.len() != 12
        || mac
            .chars()
            .any(|ch| !ch.is_ascii_hexdigit() && !matches!(ch, ':' | '-' | '.' | ' '))
    {
        return None;
    }
    let mut bytes = [0; 6];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&compact[index * 2..index * 2 + 2], 16).ok()?;
    }
    if bytes == [0; 6] || bytes[0] & 1 != 0 {
        return None;
    }
    let mut packet = [0xff; 102];
    for repeat in packet[6..].chunks_exact_mut(6) {
        repeat.copy_from_slice(&bytes);
    }
    Some(packet)
}

fn host_ipv4(endpoint: &Endpoint) -> impl Iterator<Item = Ipv4Addr> {
    (endpoint.host.as_str(), endpoint.port)
        .to_socket_addrs()
        .into_iter()
        .flatten()
        .filter_map(|address| match address.ip() {
            IpAddr::V4(ip) => Some(ip),
            _ => None,
        })
}

pub(super) fn read_mac(endpoint: &Endpoint, cancelled: &AtomicBool) -> Option<String> {
    use windows_sys::Win32::NetworkManagement::IpHelper::SendARP;

    if cancelled.load(Ordering::Acquire) {
        return None;
    }
    let interfaces = ipv4_interfaces().ok()?;
    for destination in host_ipv4(endpoint) {
        if cancelled.load(Ordering::Acquire) {
            return None;
        }
        let dst = u32::from(destination);
        let on_link = interfaces.iter().find(|iface| {
            iface.active
                && (1..=32).contains(&iface.prefix)
                && (dst ^ u32::from(iface.address)) & subnet_mask(iface.prefix) == 0
                && iface.address != destination
        });
        if let Some(source) = on_link {
            // SendARP consumes IPv4 bytes in network order and writes at most two ULONGs.
            let mut mac = [0_u32; 2];
            let mut bytes = std::mem::size_of_val(&mac) as u32;
            let status = unsafe {
                SendARP(
                    u32::from_ne_bytes(destination.octets()),
                    u32::from_ne_bytes(source.address.octets()),
                    mac.as_mut_ptr().cast(),
                    &mut bytes,
                )
            };
            if status == 0 && bytes == 6 {
                let [first, second] = mac.map(u32::to_ne_bytes);
                let bytes = [first[0], first[1], first[2], first[3], second[0], second[1]];
                if bytes != [0; 6] && bytes[0] & 1 == 0 {
                    return Some(bytes.map(|byte| format!("{byte:02X}")).join(":"));
                }
            }
        }
    }
    None
}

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

unsafe fn decode_wide_cstr(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *ptr.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
}

fn ipv4_interfaces() -> io::Result<Vec<Interface>> {
    enumerate_ipv4_interfaces(true)
}

fn enumerate_ipv4_interfaces(physical_only: bool) -> io::Result<Vec<Interface>> {
    use std::{mem::size_of, ptr::null};
    use windows_sys::Win32::{
        Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_NO_DATA},
        NetworkManagement::{
            IpHelper::{
                GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
                GAA_FLAG_SKIP_MULTICAST, IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL,
                IP_ADAPTER_ADDRESSES_LH,
            },
            Ndis::IfOperStatusUp,
        },
        Networking::WinSock::{IpDadStatePreferred, AF_INET, SOCKADDR_IN},
    };

    // The returned linked structures live inside this suitably aligned allocation.
    let mut size = 32 * 1024;
    for _ in 0..4 {
        let unit = size_of::<IP_ADAPTER_ADDRESSES_LH>();
        let mut buffer = vec![IP_ADAPTER_ADDRESSES_LH::default(); (size as usize).div_ceil(unit)];
        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_DNS_SERVER | GAA_FLAG_SKIP_MULTICAST;
        let mut adapter = buffer.as_mut_ptr();
        let status =
            unsafe { GetAdaptersAddresses(u32::from(AF_INET), flags, null(), adapter, &mut size) };
        match status {
            ERROR_BUFFER_OVERFLOW => continue,
            ERROR_NO_DATA => return Ok(Vec::new()),
            0 => (),
            status => return Err(io::Error::from_raw_os_error(status as i32)),
        }
        let mut interfaces = Vec::new();
        unsafe {
            while let Some(current) = adapter.as_ref() {
                if current.IfType != IF_TYPE_SOFTWARE_LOOPBACK
                    && (!physical_only || current.IfType != IF_TYPE_TUNNEL)
                {
                    let friendly_name = decode_wide_cstr(current.FriendlyName);
                    let description = decode_wide_cstr(current.Description);
                    if !physical_only
                        || (!friendly_name.is_empty()
                            && is_physical_windows_adapter_name(&friendly_name)
                            && !is_virtual_windows_adapter_description(&description))
                    {
                        let active = current.OperStatus == IfOperStatusUp;
                        let mut unicast = current.FirstUnicastAddress;
                        while let Some(current) = unicast.as_ref() {
                            if current.DadState == IpDadStatePreferred {
                                let socket = current.Address;
                                if socket.iSockaddrLength >= size_of::<SOCKADDR_IN>() as i32 {
                                    if let Some(ip) = socket.lpSockaddr.cast::<SOCKADDR_IN>().as_ref()
                                    {
                                        if ip.sin_family == AF_INET {
                                            interfaces.push(Interface {
                                                address: Ipv4Addr::from(
                                                    ip.sin_addr.S_un.S_addr.to_ne_bytes(),
                                                ),
                                                prefix: current.OnLinkPrefixLength,
                                                active,
                                            });
                                        }
                                    }
                                }
                            }
                            unicast = current.Next;
                        }
                    }
                }
                adapter = current.Next;
            }
        }
        return Ok(interfaces);
    }
    Err(io::Error::from_raw_os_error(ERROR_BUFFER_OVERFLOW as i32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    #[test]
    fn discovery_keeps_only_eligible_subnets_and_excludes_every_local_address() {
        let interface = |address: &str, prefix, active| Interface {
            address: address.parse().unwrap(),
            prefix,
            active,
        };
        let addresses = candidates(&[
            interface("192.168.10.1", 29, true),
            interface("192.168.10.2", 29, true),
            interface("192.168.10.3", 29, false),
            interface("192.168.20.1", 23, true),
            interface("192.168.40.1", 31, true),
            interface("100.64.24.1", 24, true),
        ]);
        assert_eq!(
            addresses,
            [4, 5, 6].map(|last| Ipv4Addr::new(192, 168, 10, last))
        );
    }

    #[test]
    fn wake_packet_matches_the_sunshine_ports_and_packet_format() {
        let packet = magic_packet("32-44-55:66:77:88").unwrap();
        assert_eq!(&packet[..6], &[0xff; 6]);
        assert!(packet[6..]
            .chunks_exact(6)
            .all(|bytes| bytes == [0x32, 0x44, 0x55, 0x66, 0x77, 0x88]));
        assert!(magic_packet("different data 32-44-55:66:77:88").is_none());
        assert!(magic_packet("00:00:00:00:00:00").is_none());
        assert!(magic_packet("01:11:22:33:44:55").is_none());
        assert_eq!(
            subnet_broadcast(Ipv4Addr::new(192, 168, 1, 42), 24),
            Some(Ipv4Addr::new(192, 168, 1, 255))
        );
        assert_eq!(subnet_broadcast(Ipv4Addr::new(192, 168, 1, 42), 32), None);
        assert_eq!(
            wake_ports(crate::devices::DEFAULT_PORT),
            BTreeSet::from([7, 9, 47_009, 48_998, 48_999, 49_000, 49_002, 49_010])
        );
        assert_eq!(
            wake_ports(47_989),
            BTreeSet::from([7, 9, 47_009, 47_998, 47_999, 48_000, 48_002, 48_010])
        );
        assert_eq!(wake_ports(65_530), BTreeSet::from([7, 9, 47_009]));
    }

    #[test]
    fn parses_sunshine_status_without_accepting_an_unverified_host_id() {
        let xml = roxmltree::Document::parse(r#"<root status_code="200"><uniqueid>2ada6f80-d8de-4aa3-9dda-6d586923f155</uniqueid><appversion>7.1</appversion><hostname> One &amp; Two </hostname></root>"#).unwrap();
        assert_eq!(parse_discovery(&xml), Some(Some("One & Two".into())));
        assert_eq!(
            parse_host_id(&xml),
            "2ada6f80-d8de-4aa3-9dda-6d586923f155".parse().ok()
        );
        let unauthorized = roxmltree::Document::parse(r#"<root status_code="403"><uniqueid>2ada6f80-d8de-4aa3-9dda-6d586923f155</uniqueid></root>"#).unwrap();
        assert_eq!(parse_discovery(&unauthorized), None);
        assert_eq!(parse_host_id(&unauthorized), None);
    }

    #[test]
    fn reads_sunshine_http_without_following_a_redirect() {
        fn request(response: &str) -> Option<Option<String>> {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let endpoint = Endpoint {
                host: Ipv4Addr::LOCALHOST.to_string(),
                port: listener.local_addr().unwrap().port(),
            };
            thread::scope(|scope| {
                scope.spawn(|| {
                    let (mut socket, _) = listener.accept().unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut request = Vec::new();
                    while !request.ends_with(b"\r\n\r\n") {
                        let mut byte = [0];
                        socket.read_exact(&mut byte).unwrap();
                        request.push(byte[0]);
                    }
                    assert!(request.starts_with(b"GET /serverinfo HTTP/1.1\r\n"));
                    socket.write_all(response.as_bytes()).unwrap();
                });
                server_info(
                    &direct_http(Duration::from_secs(2)),
                    &endpoint,
                    parse_discovery,
                )
            })
        }

        let xml = "<root><appversion>7.1</appversion><hostname>Desk</hostname></root>";
        let response = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{xml}\r\n0\r\n\r\n",
            xml.len()
        );
        assert_eq!(request(&response), Some(Some("Desk".into())));
        assert_eq!(
            request("HTTP/1.1 302 Found\r\nLocation: /alternate\r\nContent-Length: 0\r\n\r\n"),
            None
        );
    }

    #[test]
    fn invite_name_requires_the_expected_identity_in_the_same_response() {
        let id = uuid::Uuid::new_v4();
        let data = format!(r#"<root status_code="200"><hostname>PC</hostname><uniqueid>{id}</uniqueid></root>"#);
        let doc = roxmltree::Document::parse(&data).unwrap();
        assert_eq!(parse_host_name(&doc, Some(id)).as_deref(), Some("PC"));
        assert!(parse_host_name(&doc, Some(uuid::Uuid::new_v4())).is_none());
        let missing = roxmltree::Document::parse(r#"<root status_code="200"><hostname>PC</hostname></root>"#).unwrap();
        assert!(parse_host_name(&missing, Some(id)).is_none());
        assert_eq!(parse_host_name(&missing, None).as_deref(), Some("PC"));
    }

    #[test]
    fn enumerates_windows_adapters_without_invalid_prefixes() {
        for iface in enumerate_ipv4_interfaces(false).unwrap().into_iter().filter(|i| i.active) {
            assert!(matches_self_host_address(&format!("{}:48989", iface.address)));
        }
        assert!(matches_self_host_address("[::ffff:127.0.0.1]:48989"));
        assert!(!matches_self_host_address("[::ffff:127.22.33.44]:48989"));
        assert!(!matches_self_host_address("224.0.0.251"));
        assert!(ipv4_interfaces()
            .unwrap()
            .iter()
            .all(|interface| interface.prefix <= 32));
    }

    #[test]
    fn rejects_insecure_authorities_and_nonlocal_invite_hints() {
        let room = "b".repeat(64);
        let key = "A".repeat(64);
        let id = "2ada6f80-d8de-4aa3-9dda-6d586923f155";
        let invite = format!(
            "https://example.org:8443/piulink/join#{room}.{id}.{key}.{key}.192.168.1.2~fd00::7"
        );
        let parsed = Invite::parse(&invite).unwrap();
        assert_eq!(parsed.authority, "example.org:8443");
        assert_eq!(parsed.hints.len(), 2);
        let custom_port_invite = format!(
            "https://example.org:8443/piulink/join#{room}.{id}.{key}.{key}.192.168.1.4:8046~100.105.52.18:8046~[fd00::7]:8046"
        );
        let parsed_custom = Invite::parse(&custom_port_invite).unwrap();
        assert_eq!(parsed_custom.hints.len(), 3);
        assert_eq!(parsed_custom.hints[0].port, Some(8046));
        assert_eq!(parsed_custom.hints[1].port, Some(8046));
        assert_eq!(parsed_custom.hints[2].port, Some(8046));
        for bad in [
            invite.replace("https://", "http://"),
            invite.replace("example.org:", "example.org@elsewhere.org:"),
            invite.replace("example.org:", "example.org/path:"),
        ] {
            assert!(Invite::parse(&bad).is_err());
        }
        // Non-local or invalid-port hints are skipped individually by `filter_map(parse_hint)`
        // instead of rejecting the entire invite, preserving remaining valid hints.
        for skipped in [
            "127.0.0.1",
            "8.8.8.8",
            "::ffff:192.168.1.2",
            "192.168.1.2:80",
            "192.168.1.2:99999",
        ] {
            let mixed = invite.replace("192.168.1.2", skipped);
            let parsed = Invite::parse(&mixed).unwrap();
            assert_eq!(parsed.hints.len(), 1);
            assert_eq!(parsed.hints[0].address.to_string(), "fd00::7");
        }
    }

    #[test]
    fn local_approval_route_supports_all_rfc1918_and_local_ipv6_and_rejects_public() {
        let interfaces = vec![
            Interface {
                address: Ipv4Addr::new(10, 0, 1, 5),
                prefix: 24,
                active: true,
            },
            Interface {
                address: Ipv4Addr::new(172, 16, 4, 10),
                prefix: 20,
                active: true,
            },
            Interface {
                address: Ipv4Addr::new(192, 168, 1, 20),
                prefix: 24,
                active: true,
            },
            Interface {
                address: Ipv4Addr::new(8, 8, 8, 1),
                prefix: 24,
                active: true,
            },
        ];
        // RFC1918 same-subnet LANs pass
        assert!(is_local_approval_route_with_interfaces(
            IpAddr::V4(Ipv4Addr::new(10, 0, 1, 5)),
            IpAddr::V4(Ipv4Addr::new(10, 0, 1, 42)),
            &interfaces,
        ));
        assert!(is_local_approval_route_with_interfaces(
            IpAddr::V4(Ipv4Addr::new(172, 16, 4, 10)),
            IpAddr::V4(Ipv4Addr::new(172, 16, 15, 99)),
            &interfaces,
        ));
        assert!(is_local_approval_route_with_interfaces(
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20)),
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 88)),
            &interfaces,
        ));
        // Cross-subnet RFC1918 rejected
        assert!(!is_local_approval_route_with_interfaces(
            IpAddr::V4(Ipv4Addr::new(10, 0, 1, 5)),
            IpAddr::V4(Ipv4Addr::new(10, 0, 2, 42)),
            &interfaces,
        ));
        // Public IPv4 rejected even if on interface
        assert!(!is_local_approval_route_with_interfaces(
            IpAddr::V4(Ipv4Addr::new(8, 8, 8, 1)),
            IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
            &interfaces,
        ));
        // IPv6 link-local and same-/64 ULA pass
        assert!(is_local_approval_route_with_interfaces(
            "fe80::1".parse().unwrap(),
            "fe80::2".parse().unwrap(),
            &interfaces,
        ));
        assert!(is_local_approval_route_with_interfaces(
            "fd12:3456:789a:1::10".parse().unwrap(),
            "fd12:3456:789a:1::20".parse().unwrap(),
            &interfaces,
        ));
        // Public IPv6 and different-/64 ULA rejected
        assert!(!is_local_approval_route_with_interfaces(
            "2001:db8::1".parse().unwrap(),
            "2001:db8::2".parse().unwrap(),
            &interfaces,
        ));
        assert!(!is_local_approval_route_with_interfaces(
            "fd12:3456:789a:1::10".parse().unwrap(),
            "fd12:3456:789a:2::20".parse().unwrap(),
            &interfaces,
        ));
    }

    #[test]
    fn direct_candidate_filter_excludes_clash_tun_fake_ip_range() {
        assert!(!is_candidate(IpAddr::V4(Ipv4Addr::new(198, 18, 0, 1))));
        assert!(!is_candidate(IpAddr::V4(Ipv4Addr::new(198, 19, 255, 254))));
        assert!(is_candidate(IpAddr::V4(Ipv4Addr::new(198, 17, 0, 1))));
        assert!(is_candidate(IpAddr::V4(Ipv4Addr::new(198, 20, 0, 1))));
        assert!(is_candidate(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20))));
    }

    #[test]
    fn windows_adapter_filter_excludes_virtual_vpn_wsl_and_bluetooth() {
        for excluded in [
            "vEthernet (WSL)",
            "vEthernet (Default Switch)",
            "VMware Network Adapter VMnet8",
            "VirtualBox Host-Only Network",
            "Radmin VPN",
            "Tailscale",
            "ZeroTier One",
            "Bluetooth Network Connection",
            "蓝牙网络连接",
            "本地连接* 2",
        ] {
            assert!(!is_physical_windows_adapter_name(excluded));
        }
        for allowed in ["Ethernet", "Wi-Fi", "WLAN", "以太网"] {
            assert!(is_physical_windows_adapter_name(allowed));
        }
        for virtual_desc in [
            "Wintun Userspace Tunnel",
            "Hyper-V Virtual Ethernet Adapter",
            "VMware Virtual Ethernet Adapter",
            "VirtualBox Host-Only Ethernet Adapter",
            "Bluetooth Device (Personal Area Network)",
            "TAP-Windows Adapter V9",
        ] {
            assert!(is_virtual_windows_adapter_description(virtual_desc));
        }
        assert!(!is_virtual_windows_adapter_description(
            "Intel(R) Wi-Fi 6E AX211 160MHz"
        ));
    }

    #[test]
    fn v1_resolve_soft_falls_back_on_404_429_5xx_and_empty_but_rejects_host_mismatch() {
        fn spawn_mock_v1(response: &'static str) -> (String, thread::JoinHandle<()>) {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let handle = thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut req = Vec::new();
                while !req.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    if socket.read_exact(&mut byte).is_err() {
                        break;
                    }
                    req.push(byte[0]);
                }
                let _ = socket.write_all(response.as_bytes());
            });
            (format!("http://127.0.0.1:{port}/piulink/"), handle)
        }

        let expected: Uuid = "2ada6f80-d8de-4aa3-9dda-6d586923f155".parse().unwrap();
        let room = "a".repeat(64);
        let cancelled = AtomicBool::new(false);

        // 404, 429, 502, 503, and 200 with empty addresses must all soft-fallback (Unavailable)
        // so invite::resolve proceeds to v2 P2P hole-punching.
        for response in [
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 65\r\n\r\n{\"hostId\":\"2ada6f80-d8de-4aa3-9dda-6d586923f155\",\"addresses\":[]}",
        ] {
            let (base, handle) = spawn_mock_v1(response);
            let result = resolve_v1_from_candidates(&[base], &room, expected, &cancelled);
            handle.join().unwrap();
            assert!(
                matches!(result, Err(DirectInviteError::Unavailable)),
                "expected Unavailable for response: {response}"
            );
        }

        // Mixed 404 + valid 200 across two servers returns the valid addresses.
        let (base_404, h1) = spawn_mock_v1("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        let valid_body = "{\"hostId\":\"2ada6f80-d8de-4aa3-9dda-6d586923f155\",\"addresses\":[\"192.168.1.9\"]}";
        let valid_resp: &'static str = Box::leak(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                valid_body.len(),
                valid_body
            )
            .into_boxed_str(),
        );
        let (base_ok, h2) = spawn_mock_v1(valid_resp);
        let result = resolve_v1_from_candidates(&[base_404, base_ok], &room, expected, &cancelled);
        let _ = h1.join();
        let _ = h2.join();
        assert_eq!(result.ok(), Some(vec!["192.168.1.9".to_owned()]));

        // Explicit hostId mismatch must remain fatal (Invalid) to prevent connecting to wrong host.
        let mismatch_body = "{\"hostId\":\"00000000-0000-0000-0000-000000000001\",\"addresses\":[\"192.168.1.9\"]}";
        let mismatch_resp: &'static str = Box::leak(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                mismatch_body.len(),
                mismatch_body
            )
            .into_boxed_str(),
        );
        let (base_mismatch, h3) = spawn_mock_v1(mismatch_resp);
        let result = resolve_v1_from_candidates(&[base_mismatch], &room, expected, &cancelled);
        h3.join().unwrap();
        assert!(matches!(result, Err(DirectInviteError::Invalid(_))));
    }
}
