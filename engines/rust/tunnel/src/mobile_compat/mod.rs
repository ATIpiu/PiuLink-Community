//! Cross-platform device-access, invite discovery, and desktop preparation (replacing Go `mobile/*.go`).

mod access;
mod desktop;
mod display;
mod file_browser;
mod file_send;
mod invite;
mod net;
mod tls;
#[cfg(test)]
mod tests;

pub use access::{
    authorize_device, authorize_device_at, authorize_device_at_cancellable, read_access_pin,
    read_access_pin_at,
};
pub use desktop::{
    abort_desktop, abort_desktop_at, prepare_desktop, prepare_desktop_on_display,
    prepare_desktop_on_display_at,
};
pub use display::{
    mac_session_displays, query_text_input_focus, read_display_inventory,
    read_display_inventory_at, read_pinned_server_info, windows_super_screen, DisplayInventory,
    HostDisplay, MacLiveOutput, WindowsDesktopMode, WindowsDisplayChange, WindowsSuperScreenState,
    WindowsVirtualExtension,
};
pub use file_browser::{
    download_remote_file, list_remote_dir, list_remote_roots, RemoteDirListing, RemoteFileEntry,
    RemoteFileRoot,
};
pub(crate) use file_send::{send as send_file, FileSend, FileSendError};
pub use invite::{
    build_invite_url_from_resolved_code, certificate_pin, derive_remote_code, format_remote_code,
    hex_upper, normalize_remote_code, parse_access_invite, resolve_remote_code, start_invite,
    valid_pin, AccessGrant, AccessInvite, ResolvedRemoteCode,
};
pub use net::DEFAULT_COMPANION_PORT;

use display::desktop_id;
use invite::decode_hex;
use net::{connect_tcp, parse_literal_socket_addr, DeadlineStream};
use tls::{load_pem_identity, pinned_http_call, pinned_tls_config};

#[cfg(test)]
use access::{owner_approval_wait_failure, read_access_msg, AccessReply};
#[cfg(test)]
use desktop::{desktop_prepare_conflict, retry_prepared_desktop, DESKTOP_PREPARE_RETRY_LIMIT};
#[cfg(test)]
use display::{
    decode_display_inventory, decode_windows_super_screen, mac_session_display_operation,
    windows_display_capabilities, windows_super_screen_on_route, MacLiveDisplayState,
    WINDOWS_CAPTURE_UNIDENTIFIED, WINDOWS_MANAGED_DISPLAY,
};
#[cfg(test)]
use net::connect_resolved;
#[cfg(test)]
use tls::decode_desktop_response;
