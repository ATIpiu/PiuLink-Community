//! The paired TLS-v2 file transport shared with the Windows and mobile endpoints.
mod disk;
mod protocol;
mod receiver;
mod sender;
mod tls;

#[cfg(test)]
mod tests;

pub(crate) const PORT: u16 = 48012;

pub(crate) use disk::sweep_stale_temps;
pub(crate) use receiver::{receive_inbox_upload, Receiver};
pub(crate) use sender::{
    send_directory, send_file, FolderPreparationFailed, SendEndpoint, SendTarget,
};
pub(crate) use tls::TransferIdentity;
