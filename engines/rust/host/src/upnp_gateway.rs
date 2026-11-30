use crate::upnp_policy::{Control, Entry, Mapping};
use anyhow::{ensure, Context, Result};
use roxmltree::{Document, Node};
use std::{
    fmt::Write,
    io::ErrorKind,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket},
    time::{Duration, Instant},
};
use ureq::{http::Uri, Agent};

pub const SSDP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 1900);
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(2);
const REQUEST_TIMEOUT: Duration = Duration::from_millis(650);
const XML_LIMIT: u64 = 128 * 1024;
const IGD: &str = "urn:schemas-upnp-org:device:InternetGatewayDevice:";
const SERVICES: [&str; 3] = [
    "urn:schemas-upnp-org:service:WANIPConnection:2",
    "urn:schemas-upnp-org:service:WANIPConnection:1",
    "urn:schemas-upnp-org:service:WANPPPConnection:1",
];

pub struct Gateway {
    agent: Agent,
    control: Uri,
    service: &'static str,
    pub local: Ipv4Addr,
}

pub fn agent() -> Agent {
    Agent::new_with_config(
        Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .build(),
    )
}

fn validated_uri(value: &str, responder: Ipv4Addr) -> Result<Uri> {
    let uri = value.parse::<Uri>()?;
    ensure!(
        uri.scheme_str() == Some("http")
            && uri.host().and_then(|host| host.parse().ok()) == Some(responder)
            && uri
                .authority()
                .is_some_and(|authority| !authority.as_str().contains('@')),
        "UPnP URL must target the numeric address of its SSDP responder"
    );
    Ok(uri)
}

fn control_uri(value: &str, base: &Uri, responder: Ipv4Addr) -> Result<Uri> {
    ensure!(
        !value.starts_with("//") && !value.is_empty(),
        "invalid UPnP control URL"
    );
    if value.contains("://") {
        return validated_uri(value, responder);
    }
    let path = if value.starts_with('/') {
        value.to_owned()
    } else {
        let directory = base
            .path()
            .rsplit_once('/')
            .map_or("", |(directory, _)| directory);
        format!("{directory}/{value}")
    };
    let authority = base.authority().context("missing UPnP URL authority")?;
    validated_uri(&format!("http://{authority}{path}"), responder)
}

fn field<'a, 'input>(parent: Node<'a, 'input>, name: &str) -> Option<&'a str> {
    Some(
        parent
            .children()
            .find(|node| node.has_tag_name(name))?
            .text()
            .unwrap_or("")
            .trim(),
    )
}

fn service(document: &str, description: &Uri, responder: Ipv4Addr) -> Result<(&'static str, Uri)> {
    let xml = Document::parse(document)?;
    let igd = xml
        .descendants()
        .find(|node| {
            node.has_tag_name("device")
                && field(*node, "deviceType")
                    .and_then(|value| value.strip_prefix(IGD))
                    .is_some_and(|version| matches!(version, "1" | "2"))
        })
        .context("device does not advertise an Internet Gateway Device")?;
    let supplied_base = field(xml.root_element(), "URLBase")
        .filter(|base| !base.is_empty())
        .map(|base| validated_uri(base, responder))
        .transpose()?;
    for kind in SERVICES {
        if let Some(control) = igd
            .descendants()
            .find(|node| node.has_tag_name("service") && field(*node, "serviceType") == Some(kind))
            .and_then(|node| field(node, "controlURL"))
        {
            return Ok((
                kind,
                control_uri(
                    control,
                    supplied_base.as_ref().unwrap_or(description),
                    responder,
                )?,
            ));
        }
    }
    anyhow::bail!("gateway has no WAN port mapping service")
}

fn description_url(packet: &[u8], responder: Ipv4Addr) -> Result<Uri> {
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut response = httparse::Response::new(&mut headers);
    ensure!(
        response.parse(packet)?.is_complete() && response.code == Some(200),
        "invalid SSDP response"
    );
    let mut locations = response
        .headers
        .iter()
        .filter(|header| header.name.eq_ignore_ascii_case("location"));
    let location = locations.next().context("missing SSDP Location")?;
    ensure!(locations.next().is_none(), "duplicate SSDP Location");
    validated_uri(std::str::from_utf8(location.value)?.trim(), responder)
}

impl Gateway {
    pub fn discover(agent: &Agent, source: Ipv4Addr, target: SocketAddrV4) -> Result<Self> {
        let socket = UdpSocket::bind((source, 0))?;
        socket.set_multicast_ttl_v4(2)?;
        if target.ip().is_multicast() && !source.is_unspecified() {
            socket2::SockRef::from(&socket).set_multicast_if_v4(&source)?;
        }
        for version in [1, 2] {
            let search = format!("M-SEARCH * HTTP/1.1\r\nHOST: {target}\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: {IGD}{version}\r\n\r\n");
            socket.send_to(search.as_bytes(), target)?;
        }
        let deadline = Instant::now() + DISCOVERY_TIMEOUT;
        let mut packet = [0u8; 8192];
        loop {
            let timeout = deadline.saturating_duration_since(Instant::now());
            ensure!(!timeout.is_zero(), "UPnP gateway discovery timed out");
            socket.set_read_timeout(Some(timeout))?;
            let (read, responder) = match socket.recv_from(&mut packet) {
                Ok(response) => response,
                Err(error) if matches!(error.kind(), ErrorKind::Interrupted) => continue,
                Err(error) => return Err(error).context("UPnP gateway discovery"),
            };
            let SocketAddr::V4(responder) = responder else {
                continue;
            };
            let ip = *responder.ip();
            if ip.is_unspecified()
                || ip.is_multicast()
                || ip.is_broadcast()
                || ip.is_loopback() != source.is_loopback()
            {
                continue;
            }
            let Ok(description) = description_url(&packet[..read], ip) else {
                continue;
            };
            let Ok(mut response) = agent.get(&description).call() else {
                continue;
            };
            if !response.status().is_success() {
                continue;
            }
            let Ok(document) = response
                .body_mut()
                .with_config()
                .limit(XML_LIMIT)
                .read_to_string()
            else {
                continue;
            };
            let Ok((service, control)) = service(&document, &description, ip) else {
                continue;
            };
            socket.connect(responder)?;
            let SocketAddr::V4(local) = socket.local_addr()? else {
                unreachable!("IPv4 UDP socket")
            };
            ensure!(
                !local.ip().is_unspecified(),
                "missing gateway-facing local IPv4 address"
            );
            return Ok(Self {
                agent: agent.clone(),
                control,
                service,
                local: *local.ip(),
            });
        }
    }

    pub fn same_target(&self, other: &Self) -> bool {
        self.local == other.local && self.control == other.control && self.service == other.service
    }

    fn request(&self, name: &str, args: &str) -> Result<(bool, String)> {
        let service = self.service;
        let body = format!("<?xml version=\"1.0\"?>\
            <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
            <s:Body><u:{name} xmlns:u=\"{service}\">{args}</u:{name}></s:Body></s:Envelope>");
        let mut response = self
            .agent
            .post(&self.control)
            .header("Content-Type", "text/xml; charset=\"utf-8\"")
            .header("SOAPAction", format!("\"{service}#{name}\""))
            .send(body)?;
        let success = response.status().is_success();
        Ok((
            success,
            response
                .body_mut()
                .with_config()
                .limit(XML_LIMIT)
                .read_to_string()?,
        ))
    }

    fn mutate(&self, action: &str, args: &str) -> bool {
        self.request(action, args).is_ok_and(|(ok, xml)| {
            ok && Document::parse(&xml).is_ok_and(|document| {
                let expected = format!("{action}Response");
                document
                    .descendants()
                    .any(|node| node.has_tag_name(expected.as_str()))
            })
        })
    }
}

fn key(mapping: Mapping) -> String {
    format!("<NewRemoteHost></NewRemoteHost><NewExternalPort>{}</NewExternalPort><NewProtocol>{}</NewProtocol>", mapping.port, mapping.protocol)
}

impl Control for Gateway {
    fn lookup(&self, mapping: Mapping) -> Result<Option<Entry>, ()> {
        let (success, xml) = self
            .request("GetSpecificPortMappingEntry", &key(mapping))
            .map_err(|_| ())?;
        let document = Document::parse(&xml).map_err(|_| ())?;
        if !success {
            let missing = document.descendants().any(|node| {
                node.has_tag_name("UPnPError") && field(node, "errorCode") == Some("714")
            });
            return if missing { Ok(None) } else { Err(()) };
        }
        let response = document
            .descendants()
            .find(|node| node.has_tag_name("GetSpecificPortMappingEntryResponse"))
            .ok_or(())?;
        let ip = field(response, "NewInternalClient")
            .ok_or(())?
            .parse()
            .map_err(|_| ())?;
        let port = field(response, "NewInternalPort")
            .ok_or(())?
            .parse()
            .map_err(|_| ())?;
        let duration = field(response, "NewLeaseDuration")
            .ok_or(())?
            .parse()
            .map_err(|_| ())?;
        let enabled = match field(response, "NewEnabled") {
            Some("1" | "true" | "yes") => true,
            Some("0" | "false" | "no") => false,
            _ => return Err(()),
        };
        Ok(Some(Entry {
            destination: SocketAddrV4::new(ip, port),
            description: field(response, "NewPortMappingDescription")
                .unwrap_or_default()
                .to_owned(),
            enabled,
            duration,
        }))
    }

    fn add(&self, mapping: Mapping, destination: Ipv4Addr, duration: u32) -> bool {
        let mut args = key(mapping);
        write!(args, "<NewInternalPort>{}</NewInternalPort><NewInternalClient>{destination}</NewInternalClient>\
            <NewEnabled>1</NewEnabled><NewPortMappingDescription>{}</NewPortMappingDescription>\
            <NewLeaseDuration>{duration}</NewLeaseDuration>", mapping.port, mapping.description).expect("write to string");
        self.mutate("AddPortMapping", &args)
    }

    fn remove(&self, mapping: Mapping) -> bool {
        self.mutate("DeletePortMapping", &key(mapping))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upnp_description_and_control_must_stay_on_the_advertising_address() {
        let responder = Ipv4Addr::new(192, 0, 2, 2);
        let base = validated_uri("http://192.0.2.2:123/service/desc.xml", responder).unwrap();
        assert_eq!(
            control_uri("rpc", &base, responder).unwrap().to_string(),
            "http://192.0.2.2:123/service/rpc"
        );
        for url in [
            "http://192.0.2.3/rpc",
            "https://192.0.2.2/rpc",
            "http://user@192.0.2.2/rpc",
            "//192.0.2.3/rpc",
        ] {
            assert!(control_uri(url, &base, responder).is_err());
        }
        let duplicate = b"HTTP/1.1 200 OK\r\nLocation: http://192.0.2.2/x\r\nlocation: http://192.0.2.2/y\r\n\r\n";
        assert!(description_url(duplicate, responder).is_err());
        let different = b"HTTP/1.1 200 OK\r\nLocation: http://192.0.2.3/x\r\n\r\n";
        assert!(description_url(different, responder).is_err());
    }
}
