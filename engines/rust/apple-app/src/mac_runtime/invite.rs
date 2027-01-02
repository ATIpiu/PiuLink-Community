use super::host_ipc::InviteReplyJson;
use super::paths::{host_profile_dir, local_rfc1918_ipv4s, random_hex_32, sha256_hex};
use super::persistence::save_rendezvous_servers;
use super::MacRuntime;
use crate::p2p_rendezvous::P2pRendezvousRunner;
use crate::qr::encode_qr_svg_path;
use crate::state::AppleAppState;

impl MacRuntime {
    pub fn refresh_invite_state(&mut self, state: &mut AppleAppState) -> Result<(), String> {
        let json_str = self.send_ipc("Invite reply ", |id| format!("invite-list {id}"))?;
        self.apply_invite_reply(&json_str, state)
    }

    pub fn create_invite(&mut self, state: &mut AppleAppState) -> Result<(), String> {
        let local_ips = local_rfc1918_ipv4s();
        let target = if state.host_settings.has_password || local_ips.is_empty() {
            "p2p".to_owned()
        } else {
            local_ips[0].to_string()
        };
        let json_str = self.send_ipc("Invite reply ", |id| format!("invite-create {id} {target}"))?;
        self.apply_invite_reply(&json_str, state)
    }

    pub fn renew_or_rotate_invite(&mut self, state: &mut AppleAppState) -> Result<(), String> {
        if let Some(inv_id) = self.active_invitation_id.clone() {
            let _ = self.send_ipc("Invite reply ", |id| format!("invite-revoke {id} {inv_id}"));
        }
        self.create_invite(state)
    }

    pub fn apply_rendezvous_servers(&mut self, state: &mut AppleAppState) -> Result<(), String> {
        let normalized = crate::state::normalize_rendezvous_server_list(&state.rendezvous_servers);
        state.rendezvous_servers = normalized.clone();
        save_rendezvous_servers(&normalized)?;
        if state.host_settings.invite_enabled {
            if let Some(mut old) = self.p2p_runner.take() {
                old.stop();
            }
            self.active_p2p_servers.clear();
            if state.host_settings.running {
                let _ = self.refresh_invite_state(state);
            } else if let Some(ref existing) = state.host_settings.invite_link {
                if let Some((_, frag)) = existing.split_once('#') {
                    let updated = crate::state::invite_join_url(&normalized[0], frag);
                    state.host_settings.invite_link = Some(updated);
                }
            }
        }
        Ok(())
    }

    pub fn revoke_invite(&mut self, state: &mut AppleAppState) -> Result<(), String> {
        if let Some(mut p2p) = self.p2p_runner.take() {
            p2p.stop();
        }
        self.active_p2p_servers.clear();
        if let Some(inv_id) = self.active_invitation_id.clone() {
            let json_str = self.send_ipc("Invite reply ", |id| format!("invite-revoke {id} {inv_id}"))?;
            self.apply_invite_reply(&json_str, state)?;
        }
        self.active_invitation_id = None;
        self.active_invite_secret = None;
        self.active_p2p_owner = None;
        state.host_settings.invite_enabled = false;
        state.host_settings.invite_link = None;
        state.host_summary.invite_qr_size = 0;
        state.host_summary.invite_qr_path = None;
        state.host_summary.invite_status = None;
        Ok(())
    }

    fn apply_invite_reply(&mut self, json_str: &str, state: &mut AppleAppState) -> Result<(), String> {
        let reply: InviteReplyJson =
            serde_json::from_str(json_str).map_err(|e| format!("解析邀请响应失败：{e}"))?;
        if !reply.ok {
            let err = reply.error.unwrap_or_else(|| "主机未接受邀请操作。".into());
            state.host_summary.invite_status = Some(err.clone());
            return Err(err);
        }
        if !reply.addresses.is_empty() {
            let port = state.host_settings.port;
            state.host_settings.addresses = reply
                .addresses
                .iter()
                .map(|a| format!("{a}:{port}"))
                .collect();
        }
        let Some(inv) = reply.invitation else {
            if let Some(mut p2p) = self.p2p_runner.take() {
                p2p.stop();
            }
            self.active_invitation_id = None;
            self.active_invite_secret = None;
            self.active_p2p_owner = None;
            state.host_settings.invite_enabled = false;
            state.host_settings.invite_link = None;
            state.host_summary.invite_qr_size = 0;
            state.host_summary.invite_qr_path = None;
            return Ok(());
        };

        let same_invite = self.active_invitation_id.as_deref() == Some(inv.id.as_str());
        self.active_invitation_id = Some(inv.id.clone());
        if let Some(sec) = inv.secret.map(zeroize::Zeroizing::new) {
            self.active_invite_secret = Some(sec);
        }
        let secret = self
            .active_invite_secret
            .as_ref()
            .map(|s| s.as_str().to_owned())
            .unwrap_or_default();

        if secret.is_empty() {
            state.host_settings.invite_enabled = true;
            state.host_summary.invite_status = Some("邀请已激活，点击刷新生成新二维码。".into());
            return Ok(());
        }

        let port = inv.http_port.unwrap_or(state.host_settings.port);
        let hint_ips = if !inv.addresses.is_empty() {
            inv.addresses
        } else {
            local_rfc1918_ipv4s().into_iter().map(|ip| ip.to_string()).collect()
        };
        let local_hints: String = hint_ips
            .into_iter()
            .take(4)
            .map(|ip| if port != 48989 { format!("{ip}:{port}") } else { ip })
            .collect::<Vec<_>>()
            .join("~");

        let is_p2p = state.host_settings.has_password
            && (inv.mode.as_deref() == Some("p2p")
                || inv.mode.as_deref() == Some("direct")
                || state.host_settings.allow_public_direct);
        let owner_for_p2p = if is_p2p {
            if same_invite {
                if self.active_p2p_owner.is_none() {
                    self.active_p2p_owner = Some(random_hex_32());
                }
            } else {
                self.active_p2p_owner = Some(random_hex_32());
            }
            self.active_p2p_owner.clone()
        } else {
            self.active_p2p_owner = None;
            if let Some(mut old) = self.p2p_runner.take() {
                old.stop();
            }
            None
        };
        let room = if let Some(ref owner) = owner_for_p2p {
            sha256_hex(format!("{owner}\n{}", inv.host_id).as_bytes()).unwrap_or_else(random_hex_32)
        } else {
            random_hex_32()
        };
        let servers = crate::state::normalize_rendezvous_server_list(&state.rendezvous_servers);
        let primary_base = &servers[0];
        let link = format!(
            "{}join#{room}.{}.{}.{}.{}",
            primary_base, inv.host_id, inv.host_fingerprint, secret, local_hints
        );
        if state.host_settings.remote_code.is_empty() {
            state.host_settings.remote_code =
                piulink_tunnel::mobile_compat::derive_remote_code(&inv.host_id);
        }
        if let Some(owner) = owner_for_p2p {
            let servers_changed = self.active_p2p_servers != servers;
            if !same_invite || self.p2p_runner.is_none() || servers_changed {
                if let Some(mut old) = self.p2p_runner.take() {
                    old.stop();
                }
                self.active_p2p_servers = servers.clone();
                let shared = self.shared.clone();
                let files = crate::p2p_rendezvous::FileTunnelIpc::new(inv.id.clone(), move |cmd, payload| {
                    let reply = Self::send_shared_ipc(&shared, "File tunnel reply ", |id| {
                        format!("{cmd} {id} {payload}")
                    }).ok()?;
                    serde_json::from_str(&reply).ok()
                });
                self.p2p_runner = Some(P2pRendezvousRunner::start_with_file_tunnels(
                    servers,
                    inv.host_id.clone(),
                    owner,
                    host_profile_dir(),
                    self.paths.direct_bin.clone(),
                    inv.host_fingerprint.clone(),
                    local_hints.clone(),
                    Some(files),
                ));
            }
        }
        state.host_settings.invite_enabled = true;
        state.host_settings.invite_link = Some(link.clone());
        state.host_summary.invite_status = None;
        if let Ok((qr_size, qr_path)) = encode_qr_svg_path(&link) {
            state.host_summary.invite_qr_size = qr_size;
            state.host_summary.invite_qr_path = Some(qr_path);
        }
        Ok(())
    }
}
