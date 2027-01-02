use crate::native_files::FileRoute;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use piulink_tunnel::{Config, InputConfig, TunnelSession, DESKTOP_FILE_RECEIVE_PORT};
use std::{net::Ipv4Addr, sync::atomic::AtomicBool};

pub(super) enum Failure {
    Cancelled,
    LocalPortConflict(String),
    Negotiation(String),
}

fn is_local_port_conflict_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    if !lower.contains("start forwarders") {
        return false;
    }
    lower.contains("10013")
        || lower.contains("10048")
        || lower.contains("permission denied")
        || lower.contains("address already in use")
        || lower.contains("addr in use")
        || lower.contains("eaddrinuse")
        || lower.contains("eacces")
        || message.contains("访问权限不允许")
        || message.contains("通常每个套接字地址")
}

pub(super) struct Tunnel {
    address: Ipv4Addr,
    session: TunnelSession,
}

fn normalized_transport_mode(raw: Option<&str>) -> Option<&'static str> {
    match raw?.trim().to_ascii_lowercase().as_str() {
        "auto" => Some("auto"),
        "udp" => Some("udp"),
        "tcp-relay" | "tcp_relay" | "tcp" => Some("tcp-relay"),
        _ => None,
    }
}

fn build_tunnel_input_config(
    service_base: &str,
    lease_id: &str,
    ticket: &str,
    secret: &[u8; 32],
    address: Ipv4Addr,
    transport_mode: Option<&str>,
    tcp_relay_addr: Option<&str>,
) -> Result<InputConfig, String> {
    let base = serde_json::json!({
        "lease": {
            "serviceBase": service_base,
            "leaseId": lease_id,
            "ticket": ticket,
            "transportKey": URL_SAFE_NO_PAD.encode(secret),
            "sourceClientId": "source",
            "hostClientId": "host",
        },
        "clientId": "source",
        "role": "source",
        "listenHost": address.to_string(),
        "forwardHost": "127.0.0.1",
        "privateCompanion": false,
        "privateFileTransferPort": 0,
        "allowEphemeralPortFallback": false,
        "ephemeralFilePort": false,
        "reverseFileTargetPort": 0,
        "tcpPorts": [],
        "udpPorts": [],
        "reverseFileTransfer": true,
    });

    let mode = normalized_transport_mode(transport_mode);
    let relay = tcp_relay_addr.map(str::trim).filter(|s| !s.is_empty());
    if mode.is_some() || relay.is_some() {
        let mut with_transport = base.clone();
        if let Some(obj) = with_transport.as_object_mut() {
            if let Some(m) = mode {
                obj.insert("transportMode".into(), serde_json::Value::String(m.into()));
            }
            if let Some(addr) = relay {
                obj.insert(
                    "tcpRelayAddr".into(),
                    serde_json::Value::String(addr.into()),
                );
            }
        }
        if let Ok(parsed) = serde_json::from_value::<InputConfig>(with_transport) {
            return Ok(parsed);
        }
    }

    serde_json::from_value::<InputConfig>(base)
        .map_err(|e| format!("failed to build tunnel input config: {e}"))
}

impl Tunnel {
    pub(super) fn start(
        service_base: &str,
        lease_id: &str,
        ticket: &str,
        secret: &[u8; 32],
        address: Ipv4Addr,
        cancelled: &AtomicBool,
    ) -> Result<Self, Failure> {
        let env_mode = std::env::var("PIULINK_TRANSPORT_MODE").ok();
        let env_relay = std::env::var("PIULINK_TCP_RELAY_ADDR").ok();
        let input = build_tunnel_input_config(
            service_base,
            lease_id,
            ticket,
            secret,
            address,
            env_mode.as_deref(),
            env_relay.as_deref(),
        )
        .map_err(Failure::Negotiation)?;
        let cfg = Config::from_input(input, true, DESKTOP_FILE_RECEIVE_PORT);
        let session = TunnelSession::start(cfg, Some(cancelled)).map_err(|e| {
            if e == "cancelled" || cancelled.load(std::sync::atomic::Ordering::Acquire) {
                Failure::Cancelled
            } else {
                crate::settings::record_event_detail(
                    "connect.tunnel",
                    format!("tunnel start failed: {e}"),
                );
                if is_local_port_conflict_error(&e) {
                    Failure::LocalPortConflict(e)
                } else {
                    Failure::Negotiation(e)
                }
            }
        })?;
        let actual_address = session
            .listen_host()
            .parse::<Ipv4Addr>()
            .unwrap_or(address);
        Ok(Self {
            address: actual_address,
            session,
        })
    }

    pub(super) fn address(&self) -> Ipv4Addr {
        self.address
    }

    pub(super) fn stop(&self) {
        self.session.stop();
    }

    pub(super) fn is_live(&self) -> bool {
        self.session.alive()
    }

    pub(super) fn file_route(&self) -> Option<FileRoute> {
        self.session.alive().then(|| FileRoute {
            port: self.session.file_transfer_local_port(),
            can_receive: self.session.supports_reverse_file_transfer(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        build_tunnel_input_config, is_local_port_conflict_error, normalized_transport_mode,
    };
    use std::net::Ipv4Addr;

    #[test]
    fn classifies_start_forwarders_port_conflicts_only() {
        assert!(is_local_port_conflict_error(
            "start forwarders: bind TCP 127.68.12.34:48989 failed: 以一种访问权限不允许的方式做了一个访问套接字的尝试。 (os error 10013)"
        ));
        assert!(is_local_port_conflict_error(
            "start forwarders: 通常每个套接字地址(协议/网络地址/端口)只允许使用一次。 (os error 10048)"
        ));
        assert!(is_local_port_conflict_error(
            "start forwarders: bind UDP 127.0.0.1:49010 failed: Address already in use (os error 98)"
        ));
        assert!(!is_local_port_conflict_error(
            "tunnel establishment timed out"
        ));
        assert!(!is_local_port_conflict_error(
            "ICE handshake failed on port 48989 (os error 10013)"
        ));
    }

    #[test]
    fn builds_tunnel_input_config_with_optional_transport_overrides() {
        assert_eq!(normalized_transport_mode(Some("AUTO")), Some("auto"));
        assert_eq!(normalized_transport_mode(Some("udp")), Some("udp"));
        assert_eq!(
            normalized_transport_mode(Some("tcp-relay")),
            Some("tcp-relay")
        );
        assert_eq!(
            normalized_transport_mode(Some("tcp_relay")),
            Some("tcp-relay")
        );
        assert_eq!(normalized_transport_mode(Some("invalid")), None);

        let secret = [7u8; 32];
        let base_cfg = build_tunnel_input_config(
            "https://example.test/piulink/",
            "lease-1",
            "ticket-1",
            &secret,
            Ipv4Addr::new(127, 152, 151, 51),
            None,
            None,
        )
        .expect("default config should deserialize");
        assert_eq!(base_cfg.listen_host, "127.152.151.51");
        assert_eq!(base_cfg.forward_host, "127.0.0.1");

        let relay_cfg = build_tunnel_input_config(
            "https://example.test/piulink/",
            "lease-2",
            "ticket-2",
            &secret,
            Ipv4Addr::new(127, 152, 151, 52),
            Some("tcp-relay"),
            Some("relay.example.test:7443"),
        )
        .expect("transport override config should deserialize");
        assert_eq!(relay_cfg.listen_host, "127.152.151.52");
    }
}
