//! Display Companion & Device Access TCP server (port 48011).
//!
//! Protocol markers:
//! - `0x02`: Returns the 64-byte uppercase ASCII SHA-256 host fingerprint
//!   (matches `apps/windows-client/rust-client/src/stream/access.rs:175`).
//! - `0x03`: Returns a 4-byte big-endian length-prefixed JSON `DisplayInventoryResponse`.


mod auto_fit;
mod context;
mod enumeration;
mod http;
mod http_aux;
mod http_display_session;
mod http_files;
mod inventory;
mod server;
mod tls_access;
mod types;

#[cfg(test)]
mod tests;

pub use context::CompanionContext;
pub use enumeration::{enumerate_displays, has_active_physical_display, is_host_display_ready};
pub use server::DisplayCompanionServer;
#[allow(unused_imports)]
pub(crate) use types::{PeerConnectionLimiter, PeerSlotGuard};
pub use types::{
    ApprovalDecision, ClipboardReadOutcome, CompanionBounds, CompanionDisplay,
    CompanionDisplayMode, CompanionResolution, DisplayInventoryResponse,
    ManagedVirtualDisplayInfo, TerminalHttpRequest, TerminalHttpStream, TerminalRouteHandler,
    MAX_CONCURRENT_CONNECTIONS, MAX_CONNECTIONS_PER_PEER,
};
