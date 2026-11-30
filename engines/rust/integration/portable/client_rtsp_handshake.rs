use std::ffi::{c_char, c_void};
use std::ptr;

pub(crate) const OPTIONS: i32 = 0;
pub(crate) const DESCRIBE: i32 = 1;
pub(crate) const AUDIO: i32 = 2;
pub(crate) const VIDEO: i32 = 3;
pub(crate) const CONTROL: i32 = 4;
pub(crate) const ANNOUNCE: i32 = 5;
pub(crate) const PLAY_ALL: i32 = 6;
pub(crate) const PLAY_VIDEO: i32 = 7;
pub(crate) const PLAY_AUDIO: i32 = 8;

#[repr(C)]
pub struct Configuration {
    pub major: i32,
    pub minor: i32,
    pub patch: i32,
    pub bitrate: i32,
    pub channels: i32,
    pub slow_opus: bool,
    pub remote: bool,
}

#[repr(C)]
pub struct Operations {
    pub prepare: unsafe extern "C" fn(*mut c_void, bool, i32, bool),
    pub open_enet: unsafe extern "C" fn() -> i32,
    pub exchange: unsafe extern "C" fn(*mut c_void, i32, *const c_char) -> i32,
    pub cleanup: unsafe extern "C" fn(),
}

/// The context and callbacks belong to the current native RTSP session.
/// Targets are NUL terminated and live for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn pl_client_rtsp_handshake(
    context: *mut c_void,
    config: &Configuration,
    ops: &Operations,
) -> i32 {
    let use_enet = (5..=7).contains(&config.major) && config.patch < 404;
    let modern = (config.major, config.minor, config.patch) >= (7, 1, 431);
    let version = match config.major {
        3 => 10,
        4 => 11,
        5 => 12,
        6 => 13,
        _ => 14,
    };
    let prefer_session_url =
        config.bitrate >= 15_000 && !config.slow_opus && (!config.remote || config.channels <= 2);
    (ops.prepare)(context, use_enet, version, prefer_session_url);
    let run = || {
        if use_enet {
            let status = (ops.open_enet)();
            if status != 0 {
                return status;
            }
        }
        let stream_ids = config.major >= 5;
        let audio = if stream_ids {
            c"streamid=audio/0/0"
        } else {
            c"streamid=audio"
        };
        let video = if stream_ids {
            c"streamid=video/0/0"
        } else {
            c"streamid=video"
        };
        let control = if modern {
            c"streamid=control/13/0"
        } else {
            c"streamid=control/1/0"
        };
        let announce = if modern { control } else { c"streamid=video" };
        let steps = [
            (OPTIONS, ptr::null(), true),
            (DESCRIBE, ptr::null(), true),
            (AUDIO, audio.as_ptr(), true),
            (VIDEO, video.as_ptr(), true),
            (CONTROL, control.as_ptr(), stream_ids),
            (ANNOUNCE, announce.as_ptr(), true),
            (PLAY_ALL, c"/".as_ptr(), modern),
            (PLAY_VIDEO, c"streamid=video".as_ptr(), !modern),
            (PLAY_AUDIO, c"streamid=audio".as_ptr(), !modern),
        ];
        for (step, target, enabled) in steps {
            if enabled {
                let status = (ops.exchange)(context, step, target);
                if status != 0 {
                    return status;
                }
            }
        }
        0
    };
    let status = run();
    (ops.cleanup)();
    status
}

#[no_mangle]
pub extern "C" fn pl_client_rtsp_video_format(
    client: u32,
    server: u32,
    av1_in_sdp: bool,
    hevc_in_sdp: bool,
) -> u32 {
    let (profiles, default): (&[(u32, u32)], u32) = if av1_in_sdp && client & 0xf000 != 0 {
        (
            &[(0x400000, 0x8000), (0x020000, 0x2000), (0x200000, 0x4000)],
            0x1000,
        )
    } else if hevc_in_sdp && client & 0x0f00 != 0 {
        (
            &[(0x100000, 0x0800), (0x000200, 0x0200), (0x080000, 0x0400)],
            0x0100,
        )
    } else {
        (&[(0x040000, 0x0004)], 0x0001)
    };
    profiles
        .iter()
        .find_map(|&(capability, format)| {
            (server & capability != 0 && client & format != 0).then_some(format)
        })
        .unwrap_or(default)
}
