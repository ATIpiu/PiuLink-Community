use super::wire::Reply;
use serde::Serialize;
use std::time::Duration;
use uuid::Uuid;

pub(super) const MAX_PENDING: usize = 32;
pub(super) const MAX_DEVICES: usize = 128;
pub(super) const ATTEMPTS_PER_WINDOW: usize = 12;
pub(super) const MAX_CONCURRENT_PASSWORDS: usize = 2;
pub(super) const PASSWORD_WINDOW: Duration = Duration::from_secs(60);
pub(super) const CHALLENGE_LIFETIME: Duration = Duration::from_secs(30);
pub(super) const PERMIT_LIFETIME: Duration = Duration::from_secs(45);
pub(crate) const INVITATION_LIFETIME: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChannelRoute {
    Lan,
    Tunnel,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Channel {
    pub owner: [u8; 32],
    pub local: crate::listener::HostAddress,
    pub remote: crate::listener::HostAddress,
    pub route: ChannelRoute,
}

pub(crate) struct Challenge {
    pub id: Uuid,
    pub nonce: String,
}

pub(crate) struct Approval {
    pub id: Uuid,
    pub name: String,
    pub fingerprint: String,
    pub can_trust: bool,
}

pub(crate) enum Decision {
    Once,
    Trust,
    Deny,
}

pub(crate) struct Enrollment {
    pub(super) id: Uuid,
}

pub(crate) enum Outcome {
    Reply(Reply),
    Approval(Approval),
    Enrollment(Enrollment),
}

impl Outcome {
    pub(super) fn reject(status: &'static str) -> Self {
        Self::Reply(Reply::new(status))
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TrustedDevice {
    pub(super) fingerprint: String,
    pub(super) cert_fingerprint: String,
    pub(super) name: String,
}
