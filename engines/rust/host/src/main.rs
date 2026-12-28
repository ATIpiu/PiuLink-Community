#![cfg_attr(not(windows), allow(dead_code))]
#[cfg(any(not(any(windows, target_os = "macos")), all(test, windows)))]
#[cfg_attr(all(test, windows), allow(dead_code))]
mod platform;
#[cfg(any(not(any(windows, target_os = "macos")), all(test, windows)))]
#[cfg_attr(all(test, windows), allow(dead_code))]
mod portable_host;
#[cfg(any(not(any(windows, target_os = "macos")), all(test, windows)))]
mod portable_access_unit;
#[cfg(any(not(any(windows, target_os = "macos")), all(test, windows)))]
mod portable_audio_packet;
#[cfg(any(not(any(windows, target_os = "macos")), all(test, windows)))]
mod portable_stream;
#[cfg(any(not(any(windows, target_os = "macos")), all(test, windows)))]
mod portable_control;
#[cfg(any(not(any(windows, target_os = "macos")), all(test, windows)))]
#[path = "../../integration/wire/macos_video_block.rs"]
mod video_block;
#[cfg(any(not(any(windows, target_os = "macos")), all(test, windows)))]
mod portable_video;
#[cfg(windows)]
mod adapter_mac;
#[cfg(windows)]
mod admin;
#[cfg(windows)]
mod admin_browse;
#[cfg(windows)]
mod admin_credentials;
#[cfg(windows)]
mod admin_password;
#[cfg(windows)]
mod app_catalog;
#[cfg(windows)]
mod app_lifecycle;
#[cfg(windows)]
mod app_process;
#[cfg(windows)]
mod bootstrap;
#[cfg(windows)]
mod process_state;
#[cfg(not(target_os = "macos"))]
#[path = "../../integration/wire/announce.rs"]
mod announce;
#[cfg(windows)]
mod stream_budget;
#[cfg(any(not(any(windows, target_os = "macos")), all(test, windows)))]
#[path = "../../integration/wire/annexb.rs"]
mod annexb;
#[cfg(not(target_os = "macos"))]
#[path = "../../integration/wire/app_id.rs"]
mod app_id;
#[cfg(windows)]
mod audio;
#[cfg(windows)]
mod audio_capture;
#[cfg(windows)]
mod audio_exclude;
#[cfg(windows)]
mod audio_format;
#[cfg(windows)]
mod audio_route;
#[cfg(windows)]
mod auto_unlock;
#[cfg(windows)]
mod colorspace;
#[cfg(windows)]
mod codec;
#[cfg(not(target_os = "macos"))]
mod codec_support;
#[cfg(windows)]
mod control_transport;
#[cfg(windows)]
mod encoder_policy;
#[cfg(not(target_os = "macos"))]
#[path = "../../integration/wire/audio_sender.rs"]
mod audio_sender;
#[cfg(windows)]
mod display;
#[cfg(windows)]
mod display_modes;
#[cfg(windows)]
mod display_release;
#[cfg(windows)]
mod display_power;
#[cfg(windows)]
mod display_persistence;
#[cfg(windows)]
mod diagnostics;
#[cfg(windows)]
mod diagnostics_history;
#[cfg(windows)]
mod engine_config;
#[cfg(windows)]
mod encoded_frame;
#[cfg(windows)]
mod capture_queue;
#[cfg(windows)]
mod capture_topology;
#[cfg(windows)]
mod shared_capture;
#[cfg(windows)]
mod frame_rate;
#[cfg(not(target_os = "macos"))]
#[path = "../../integration/wire/fec.rs"]
mod fec;
#[cfg(windows)]
mod gamepad;
#[cfg(windows)]
mod usb_gamepad;
#[cfg(windows)]
mod gamepad_report;
#[cfg(windows)]
mod gamestream_warning;
#[cfg(not(target_os = "macos"))]
mod identity;
#[cfg(windows)]
mod input;
pub mod input_arbiter;
#[cfg(windows)]
mod unicode_input;
#[cfg(windows)]
mod native_pointer;
#[cfg(windows)]
mod nvprefs;
#[cfg(windows)]
mod pointer_geometry;
#[cfg(windows)]
mod pointer_packet;
#[cfg(not(target_os = "macos"))]
#[path = "../../integration/wire/input_batch.rs"]
mod input_batch;
#[cfg(not(target_os = "macos"))]
#[path = "../../integration/wire/keyboard.rs"]
mod keyboard;
#[cfg(windows)]
mod listener;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "../../integration/wire/host_address.rs"]
mod listener;
#[cfg(windows)]
#[cfg(test)]
#[path = "tests/dual_stack_wire.rs"]
mod dual_stack_wire;
#[cfg(windows)]
#[cfg(test)]
#[path = "tests/connection_limit_wire.rs"]
mod connection_limit_wire;
#[cfg(windows)]
mod mdns;
#[cfg(windows)]
mod media;
#[cfg(not(target_os = "macos"))]
mod media_udp;
#[cfg(windows)]
mod network_send;
#[cfg(windows)]
mod traffic_qos;
#[cfg(windows)]
mod upnp_gateway;
#[cfg(windows)]
mod upnp_policy;
#[cfg(windows)]
mod upnp_worker;
#[cfg(windows)]
mod upnp_v6;
#[cfg(windows)]
mod upnp_v6_http;
#[cfg(windows)]
mod windows_addresses;
#[cfg(windows)]
mod windows_credentials;
#[cfg(windows)]
mod windows_timer;
#[cfg(windows)]
#[path = "windows_udp.rs"]
mod udp;
#[cfg(not(target_os = "macos"))]
#[path = "../../integration/wire/media_crypto.rs"]
mod media_crypto;
#[cfg(not(target_os = "macos"))]
#[path = "../../integration/wire/recovery.rs"]
mod recovery;
#[cfg(not(target_os = "macos"))]
#[path = "../../integration/wire/rtsp_record.rs"]
mod rtsp_record;
#[cfg(not(target_os = "macos"))]
mod rtsp_request;
#[cfg(not(target_os = "macos"))]
#[path = "../../integration/wire/rtsp_setup_target.rs"]
mod rtsp_setup_target;
#[cfg(windows)]
mod session;
#[cfg(windows)]
mod session_timeout;
#[cfg(windows)]
mod teardown_watchdog;
#[cfg(windows)]
mod owned_vdd_client;
#[cfg(not(target_os = "macos"))]
mod peer_limit;
#[cfg(windows)]
mod secure_input_wire;
#[cfg(windows)]
mod secure_input_client;
#[cfg(windows)]
mod secure_capture_wire;
#[cfg(windows)]
mod secure_capture_client;
#[cfg(windows)]
mod stream_mouse_keys;
#[cfg(windows)]
mod stream_platform;
#[cfg(not(target_os = "macos"))]
mod paired_clients;
#[cfg(windows)]
mod video_control;
#[cfg(not(target_os = "macos"))]
#[path = "../../integration/wire/video_fec.rs"]
mod video_fec;
#[cfg(not(target_os = "macos"))]
#[path = "../../integration/wire/video_cipher.rs"]
mod video_cipher;
#[cfg(not(target_os = "macos"))]
#[path = "../../integration/wire/video_header.rs"]
mod video_header;
#[cfg(not(target_os = "macos"))]
#[path = "../../integration/wire/video_sender.rs"]
mod video_sender;
#[cfg(windows)]
mod vigembus_install;
#[cfg(windows)]
mod vigembus_status;
#[cfg(windows)]
mod wasapi;

mod app;

#[cfg(not(target_os = "macos"))]
#[allow(unused_imports)]
use anyhow::{ensure, Context, Result};
#[cfg(windows)]
#[allow(unused_imports)]
use identity::Identity;
#[cfg(windows)]
#[allow(unused_imports)]
use listener::{Bind, HostAddress};
#[cfg(windows)]
#[allow(unused_imports)]
use rustls::{ServerConnection, StreamOwned};
#[cfg(windows)]
#[allow(unused_imports)]
use std::{
    env,
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

#[cfg(not(target_os = "macos"))]
#[allow(unused_imports)]
pub(crate) use app::http::{parse_http_content_length, ConnectionGuard, DeadlineStream, Query};
#[cfg(windows)]
pub(crate) use app::host::Host;
#[cfg(windows)]
#[allow(unused_imports)]
use app::runtime::{listen, MAX_CONNECTIONS, MAX_CONNECTIONS_PER_PEER, PRE_HEADER_IDLE_SECS};

#[cfg(windows)]
const EXIT_ALREADY_RUNNING: u8 = 2;

#[cfg(windows)]
fn is_addr_in_use_error(error: &anyhow::Error) -> bool {
    const WSAEADDRINUSE: i32 = 10048;
    error.chain().any(|cause| {
        cause.downcast_ref::<io::Error>().is_some_and(|io_err| {
            io_err.kind() == io::ErrorKind::AddrInUse
                || io_err.raw_os_error() == Some(WSAEADDRINUSE)
        })
    })
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    match app::runtime::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error:?}");
            if is_addr_in_use_error(&error) {
                std::process::ExitCode::from(EXIT_ALREADY_RUNNING)
            } else {
                std::process::ExitCode::FAILURE
            }
        }
    }
}

#[cfg(all(test, windows))]
#[path = "app/benchmarks.rs"]
mod engine_benchmarks;

#[cfg(not(any(windows, target_os = "macos")))]
fn main() -> anyhow::Result<()> {
    portable_host::run()
}

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    match piulink_macos_capture::run_host() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error:?}");
            piulink_macos_capture::host_exit_status(&error).into()
        }
    }
}
