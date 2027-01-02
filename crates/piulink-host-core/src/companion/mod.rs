//! Display Companion & Device Access TCP server (port 48011).
//!
//! Protocol markers:
//! - `0x02`: Returns the 64-byte uppercase ASCII SHA-256 host fingerprint
//!   (matches `apps/windows-client/rust-client/src/stream/access.rs:175`).
//! - `0x03` (inside paired mTLS only): Returns a 4-byte big-endian length-prefixed JSON `DisplayInventoryResponse`.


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
pub use http::{
    build_host_diagnostics_upload_payload, collect_host_log_tail_events,
    collect_host_log_tail_events_for_config, parse_diagnostics_receipt, redact_diag_description,
    redact_diag_line, upload_diagnostics_payload, upload_diagnostics_payload_to_endpoints,
    DEFAULT_DIAGNOSTICS_ENDPOINTS,
};
pub use server::DisplayCompanionServer;
pub(crate) use server::bind_companion_listener;
#[allow(unused_imports)]
pub(crate) use types::{PeerConnectionLimiter, PeerSlotGuard};
pub use types::{
    ApprovalDecision, ClipboardReadOutcome, CompanionBounds, CompanionDisplay,
    CompanionDisplayMode, CompanionResolution, DisplayInventoryResponse,
    ManagedVirtualDisplayInfo, TerminalHttpRequest, TerminalHttpStream, TerminalRouteHandler,
    MAX_CONCURRENT_CONNECTIONS, MAX_CONNECTIONS_PER_PEER,
};
