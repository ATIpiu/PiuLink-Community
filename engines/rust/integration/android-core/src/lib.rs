pub mod audio;
pub mod bridge;
pub mod control;
pub mod jni_exports;
pub mod net_utils;
pub mod receive;
pub mod rtsp;
pub mod session;

#[cfg(target_os = "android")]
pub use piulink_tunnel::android_jni::*;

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
        let _ = sock;
        Ok(())
    }
}

#[cfg(not(unix))]
pub fn bind_socket_to_network<S>(_sock: &S, _network_handle: u64) -> std::io::Result<()> {
    Ok(())
}
