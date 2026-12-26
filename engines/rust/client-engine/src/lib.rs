pub mod audio;
pub mod c_abi;
pub mod control;
pub mod key_mapping;
mod live_bitrate;
pub mod net_utils;
pub mod platform;
pub mod playout_ring;
pub mod receive;
pub mod rtsp;
pub mod session;

pub use piulink_client_core::*;
pub use piulink_tunnel as tunnel;
pub use playout_ring::{AudioPlayoutRing, PlayoutProfile};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}

#[cfg(unix)]
pub fn bind_socket_to_network<S: std::os::fd::AsRawFd>(
    sock: &S,
    network_handle: u64,
) -> std::io::Result<()> {
    if network_handle == 0 {
        return Ok(());
    }
    #[cfg(target_os = "android")]
    {
        piulink_tunnel::android_jni::bind_android_socket(network_handle, sock.as_raw_fd())
    }
    #[cfg(not(target_os = "android"))]
    {
        if let Some(b) = platform::bridge() {
            b.bind_socket_fd(sock.as_raw_fd(), network_handle)
        } else {
            Ok(())
        }
    }
}

#[cfg(not(unix))]
pub fn bind_socket_to_network<S>(_sock: &S, _network_handle: u64) -> std::io::Result<()> {
    Ok(())
}
