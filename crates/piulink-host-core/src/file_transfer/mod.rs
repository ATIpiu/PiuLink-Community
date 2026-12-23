//! Pure-Rust file transfer receive directory configuration, token rotation,
//! and staged file listing.

mod client;
pub mod drop_target;
mod manager;
mod server;
#[cfg(test)]
mod tests;

pub const FILE_TRANSFER_TRANSPORT_PROTOCOL: &str = "tls-v2";

pub(super) const TRANSFER_MAGIC_FILE: &[u8; 8] = b"PIULINK1";
pub(super) const TRANSFER_MAGIC_DIR: &[u8; 8] = b"PIUDIR01";
pub(super) const TRANSFER_MAGIC_FILE_V2: &[u8; 8] = drop_target::TRANSFER_MAGIC_FILE_V2;
pub(super) const TRANSFER_MAGIC_DIR_V2: &[u8; 8] = drop_target::TRANSFER_MAGIC_DIR_V2;
pub(super) const TRANSFER_ARCHIVE_MAGIC_DIR: &[u8; 8] = b"PIUTREE1";

pub use client::{send_file_to_paired_peers, send_text_to_paired_peers, FileTransferTlsClient};
pub use drop_target::{
    DropExtensionV2, DropTargetKind, ResolvedDropTarget, TransferAckMetaV2,
    DROP_FLAG_AUTO_RENAME, DROP_FLAG_CLIPBOARD_FALLBACK, DROP_FLAG_RESOLVE_CURSOR_DIR,
    V2_EXTENSION_BYTES,
};
pub use manager::{
    FileTransferConfig, FileTransferManager, FileTransferPairResponse, FileTransferPeer,
    StagedFileEntry,
};
pub use server::FileTransferTlsServer;
