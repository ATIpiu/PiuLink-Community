use std::time::Duration;

mod directory;
mod protocol;
mod receiver;
mod session;
mod transport;
pub(crate) mod virtual_drag_bridge;

#[cfg(test)]
mod tests;

pub(crate) use protocol::{
    DropTransferAckV2, RemoteDirectoryListing, RemoteFileEntry, RemoteRootEntry,
};
pub(crate) use receiver::FileReceiver;
pub(crate) use session::{
    download_remote_file_on, list_remote_dir_on, list_remote_roots_on, send_dropped_files_on,
    FileRoute, FileSession,
};
#[allow(unused_imports)]
pub(crate) use session::FileSendProgress;
use transport::check_cancelled;

const STANDARD_PORT: u16 = 48012;
const DESKTOP_PORT: u16 = 48013;
const GAMESTREAM_PORT: u16 = 48989;
const TRANSFER_MODE: &str = "tls-v2";
const MAX_RECEIVERS: usize = 4;
const POLL_INTERVAL: Duration = Duration::from_millis(400);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const AUTHORIZATION_TIMEOUT: Duration = Duration::from_secs(25);
const TRANSFER_IDLE: Duration = Duration::from_secs(120);
const DIRECTORY_COMMIT_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const TRANSFER_LIMIT: Duration = Duration::from_secs(3600);
