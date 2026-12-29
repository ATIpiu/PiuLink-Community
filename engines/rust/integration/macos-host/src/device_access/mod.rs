//! Windows-compatible device authorization for the macOS Host.
//! The transport supplies the certificate and observed route after TLS proof of possession.

pub(crate) mod authority;
mod state;
mod storage;
#[cfg(test)]
mod tests;
mod types;
mod wire;

pub(crate) use authority::Authority;
pub(crate) use types::{
    Approval, Challenge, Channel, ChannelRoute, Decision, Enrollment, Outcome, TrustedDevice,
    INVITATION_LIFETIME,
};
pub(crate) use wire::{read_frame, write_frame, ChallengeResponse, Proof, Reply};
