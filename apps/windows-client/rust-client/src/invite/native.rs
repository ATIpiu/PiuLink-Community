use crate::native_files::FileRoute;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use piulink_tunnel::{
    Config, InputConfig, Lease, Role, TunnelSession, DESKTOP_FILE_RECEIVE_PORT,
};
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

impl Tunnel {
    pub(super) fn start(
        service_base: &str,
        lease_id: &str,
        ticket: &str,
        secret: &[u8; 32],
        address: Ipv4Addr,
        cancelled: &AtomicBool,
    ) -> Result<Self, Failure> {
        let cfg = Config::from_input(
            InputConfig {
                lease: Lease {
                    service_base: service_base.into(),
                    lease_id: lease_id.into(),
                    ticket: ticket.into(),
                    transport_key: URL_SAFE_NO_PAD.encode(secret),
                    source_client_id: "source".into(),
                    host_client_id: "host".into(),
                    expires_at: None,
                },
                client_id: "source".into(),
                role: Role::Source,
                listen_host: address.to_string(),
                forward_host: "127.0.0.1".into(),
                private_companion: false,
                private_file_transfer_port: 0,
                allow_ephemeral_port_fallback: false,
                ephemeral_file_port: false,
                reverse_file_target_port: 0,
                tcp_ports: Vec::new(),
                udp_ports: Vec::new(),
                reverse_file_transfer: true,
                default_gateway_v4: None,
            },
            true,
            DESKTOP_FILE_RECEIVE_PORT,
        );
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
    use super::is_local_port_conflict_error;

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
}
