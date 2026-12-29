use super::storage::{Device, Settings};
use super::types::{
    Channel, ChannelRoute, Enrollment, Outcome, CHALLENGE_LIFETIME, MAX_DEVICES, MAX_PENDING,
    PASSWORD_WINDOW,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    net::IpAddr,
    time::Instant,
};
use subtle::ConstantTimeEq;
use uuid::Uuid;
use zeroize::Zeroizing;

pub(super) struct Entry {
    pub(super) channel: Channel,
    pub(super) nonce: String,
    pub(super) expires: Instant,
    pub(super) allow_approval: bool,
    pub(super) invitation: Option<[u8; 32]>,
    pub(super) stage: Stage,
}

pub(super) enum Stage {
    Challenge,
    VerifyPassword,
    Approval(Device),
    Enrollment(Device, &'static str),
    Enrolling(Device),
}

impl Stage {
    pub(super) fn device(&self) -> Option<&Device> {
        match self {
            Self::Approval(device) | Self::Enrollment(device, _) | Self::Enrolling(device) => {
                Some(device)
            }
            _ => None,
        }
    }
}

pub(super) struct Permit {
    pub(super) channel: Channel,
    pub(super) expires: Instant,
    pub(super) request: Option<Uuid>,
}

pub(super) struct Invitation {
    pub(super) digest: [u8; 32],
    pub(super) route: InvitationRoute,
    pub(super) expires: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InvitationRoute {
    Direct(IpAddr),
    Tunnel,
}

impl InvitationRoute {
    pub(super) fn allows(self, channel: Channel) -> bool {
        match self {
            Self::Direct(address) => {
                channel.route == ChannelRoute::Lan && channel.local.ip() == address
            }
            Self::Tunnel => {
                channel.route == ChannelRoute::Tunnel
                    && channel.local.ip().is_loopback()
                    && channel.remote.ip().is_loopback()
            }
        }
    }
}

use super::authority::TempPasswordRotationMode;

pub(super) struct State {
    pub(super) settings: Settings,
    pub(super) current_password: Option<Zeroizing<String>>,
    pub(super) temp_password: Zeroizing<String>,
    pub(super) temp_password_rotation_mode: TempPasswordRotationMode,
    pub(super) temp_password_rotation_minutes: u32,
    pub(super) temp_password_updated_at_epoch_secs: u64,
    pub(super) entries: HashMap<Uuid, Entry>,
    pub(super) permits: HashMap<String, Permit>,
    pub(super) once_devices: HashMap<[u8; 32], Device>,
    pub(super) failed_passwords: VecDeque<Instant>,
    pub(super) failed_local_passwords: VecDeque<Instant>,
    pub(super) verifying_passwords: usize,
    pub(super) invitation: Option<Invitation>,
}

impl State {
    pub(super) fn purge(&mut self, now: Instant) {
        self.entries
            .retain(|_, entry| matches!(entry.stage, Stage::Approval(_)) || entry.expires > now);
        self.permits.retain(|_, permit| permit.expires > now);
        while self
            .failed_passwords
            .front()
            .is_some_and(|attempt| now.duration_since(*attempt) >= PASSWORD_WINDOW)
        {
            self.failed_passwords.pop_front();
        }
        while self
            .failed_local_passwords
            .front()
            .is_some_and(|attempt| now.duration_since(*attempt) >= PASSWORD_WINDOW)
        {
            self.failed_local_passwords.pop_front();
        }
        if self
            .invitation
            .as_ref()
            .is_some_and(|invite| invite.expires <= now)
        {
            self.close_invitation();
        }
    }

    pub(super) fn clear_pending(&mut self) {
        self.entries.clear();
        self.permits.clear();
    }

    pub(super) fn close_invitation(&mut self) {
        if self
            .invitation
            .take()
            .is_some_and(|invite| invite.route == InvitationRoute::Tunnel)
        {
            self.entries
                .retain(|_, entry| entry.channel.route != ChannelRoute::Tunnel);
            self.permits
                .retain(|_, permit| permit.channel.route != ChannelRoute::Tunnel);
        }
    }

    pub(super) fn tunnel_active(&self, now: Instant) -> bool {
        self.settings.enabled
            && self.invitation.as_ref().is_some_and(|invite| {
                invite.route == InvitationRoute::Tunnel && invite.expires > now
            })
    }

    pub(super) fn route_enabled(&self, channel: Channel, now: Instant) -> bool {
        match channel.route {
            ChannelRoute::Lan => true,
            ChannelRoute::Tunnel => {
                self.tunnel_active(now) && InvitationRoute::Tunnel.allows(channel)
            }
            ChannelRoute::Unavailable => false,
        }
    }

    pub(super) fn invitation_valid(&self, digest: &[u8; 32], channel: Channel, now: Instant) -> bool {
        self.invitation.as_ref().is_some_and(|invite| {
            invite.route.allows(channel)
                && invite.expires > now
                && bool::from(invite.digest.ct_eq(digest))
        })
    }

    pub(super) fn verify_invitation(
        &self,
        encoded: Option<&str>,
        channel: Channel,
        now: Instant,
    ) -> Option<[u8; 32]> {
        let secret = Zeroizing::new(STANDARD.decode(encoded?).ok()?);
        if secret.len() != 32 {
            return None;
        }
        let digest = Sha256::digest(&*secret).into();
        self.invitation_valid(&digest, channel, now)
            .then_some(digest)
    }

    pub(super) fn entry_invitation_valid(&self, entry: &Entry, now: Instant) -> bool {
        entry
            .invitation
            .as_ref()
            .is_none_or(|digest| self.invitation_valid(digest, entry.channel, now))
    }

    pub(super) fn clear_owner_grants(&mut self, owner: [u8; 32]) {
        self.entries.retain(|_, entry| entry.channel.owner != owner);
        self.permits
            .retain(|_, permit| permit.channel.owner != owner);
    }

    pub(super) fn binding_status(
        &self,
        device: &Device,
        allow_rebind: bool,
        allow_concurrent_password: bool,
    ) -> Option<&'static str> {
        let key_mismatch = self
            .settings
            .devices
            .iter()
            .any(|item| item.key == device.key && item.certificate != device.certificate);
        let cert_mismatch = self
            .settings
            .devices
            .iter()
            .any(|item| item.certificate == device.certificate && item.key != device.key);
        if (key_mismatch || cert_mismatch) && !allow_rebind {
            return Some("ProofRejected");
        }
        if self.entries.values().any(|entry| {
            if allow_concurrent_password && matches!(entry.stage, Stage::Approval(_)) {
                return false;
            }
            entry.stage.device().is_some_and(|item| {
                item.key == device.key || item.certificate == device.certificate
            })
        }) {
            return Some("Unavailable");
        }
        if !self
            .settings
            .devices
            .iter()
            .any(|item| item.key == device.key || item.certificate == device.certificate)
        {
            let new_pending = self
                .entries
                .values()
                .filter(|entry| {
                    entry.stage.device().is_some_and(|item| {
                        !self
                            .settings
                            .devices
                            .iter()
                            .any(|existing| {
                                existing.key == item.key || existing.certificate == item.certificate
                            })
                    })
                })
                .count();
            if self.settings.devices.len() + new_pending >= MAX_DEVICES {
                return Some("DeviceLimit");
            }
        }
        None
    }
}

pub(super) fn ready(
    state: &mut State,
    id: Uuid,
    mut entry: Entry,
    device: Device,
    method: &'static str,
) -> Outcome {
    if !state.entry_invitation_valid(&entry, Instant::now()) {
        return Outcome::reject("InviteRequired");
    }
    if let Some(status) = state.binding_status(&device, true, false) {
        return Outcome::reject(status);
    }
    if state.permits.len() >= MAX_PENDING {
        return Outcome::reject("RateLimited");
    }
    entry.expires = Instant::now() + CHALLENGE_LIFETIME;
    entry.stage = Stage::Enrollment(device, method);
    state.entries.insert(id, entry);
    Outcome::Enrollment(Enrollment { id })
}
