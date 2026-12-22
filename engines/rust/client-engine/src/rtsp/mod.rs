mod enet;
mod response;
mod route;
mod sdp;
mod transport;

#[cfg(test)]
mod tests;

use std::{
    io,
    net::SocketAddr,
    sync::atomic::AtomicBool,
    time::Duration,
};

use piulink_wire::client_sdp_offer as sdp_offer;

use crate::Codec;
use enet::LegacyEnet;
use response::{media_channel, server_address};
use route::resolve_rtsp_peer;
use sdp::{parse_opus_layouts, sdp_value, select_video_format};
use transport::RtspClient;

pub(crate) use route::{direct_lan_route, is_local_lan_route, verified_lan_route};

const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(250);
const MAX_MESSAGE: usize = 128 * 1024;
const DATE: (&str, &str) = ("If-Modified-Since", "Thu, 01 Jan 1970 00:00:00 GMT");

pub struct AndroidRtspRequest<'a> {
    pub peer_addr: SocketAddr,
    pub session_url: Option<&'a str>,
    pub key: &'a [u8; 16],
    pub version: [i32; 4],
    pub width: i32,
    pub height: i32,
    pub fps: i32,
    pub bitrate_kbps: i32,
    pub packet_size: i32,
    pub streaming_remotely: i32,
    pub audio_configuration: i32,
    pub supported_video_formats: u32,
    pub server_codec_modes: u32,
    pub client_refresh_rate_x100: i32,
    pub video_capabilities: i32,
    pub color_space: i32,
    pub color_range: i32,
    pub client_encryption_flags: u32,
    pub network_handle: u64,
}

#[derive(Debug, Clone)]
pub struct Channel {
    pub peer: SocketAddr,
    pub ping: Option<[u8; 16]>,
}

#[derive(Debug, Clone)]
pub struct NegotiatedOpus {
    pub sample_rate: u32,
    pub channels: usize,
    pub streams: usize,
    pub coupled: usize,
    pub samples_per_frame: usize,
    pub mapping: [u8; 8],
}

#[derive(Debug)]
pub struct AndroidMediaSetup {
    pub video: Channel,
    pub audio: Channel,
    pub control: SocketAddr,
    pub control_data: u32,
    pub packet_size: u32,
    pub audio_duration_ms: u32,
    pub encryption_enabled: u32,
    pub sunshine_feature_flags: u32,
    pub negotiated_video_format: i32,
    pub codec: Codec,
    pub opus: NegotiatedOpus,
}

pub fn negotiate(
    req: &AndroidRtspRequest<'_>,
    stopped: &AtomicBool,
) -> io::Result<AndroidMediaSetup> {
    let [major, minor, patch, _] = req.version;
    if major < 5 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "GameStream versions before generation 5 are unsupported",
        ));
    }
    let legacy_enet = (major, minor, patch) < (7, 1, 404);
    let channels = ((req.audio_configuration >> 8) & 0xFF) as usize;
    let channel_mask = (req.audio_configuration >> 16) & 0xFFFF;
    if !matches!(channels, 2 | 6 | 8) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid audio channel count",
        ));
    }

    let local_route = is_local_lan_route(req.streaming_remotely, req.peer_addr.ip());

    let (rtsp_peer, encrypted_rtsp) = resolve_rtsp_peer(req.peer_addr, req.session_url, legacy_enet)?;
    let authority = rtsp_peer.to_string();
    let base_target = if legacy_enet {
        if req.bitrate_kbps >= 15_000 && (local_route || channels == 2) {
            format!("rtspru://{authority}")
        } else {
            format!("rtspru://0.0.0.0:{}", rtsp_peer.port())
        }
    } else {
        format!(
            "{}://{authority}",
            if encrypted_rtsp { "rtspenc" } else { "rtsp" }
        )
    };
    let client_version = match major {
        5 => 12,
        6 => 13,
        _ => 14,
    };

    let mut rtsp = RtspClient {
        peer: rtsp_peer,
        authority: &authority,
        enet: if legacy_enet {
            Some(LegacyEnet::connect(rtsp_peer, req.network_handle, stopped)?)
        } else {
            None
        },
        tcp_stream: None,
        key: encrypted_rtsp.then_some(req.key),
        client_version,
        major,
        network_handle: req.network_handle,
        stopped,
        request_seq: 0,
        server_seq: 0,
    };

    rtsp.exchange("OPTIONS", &base_target, &[], &[])?;
    let desc_resp = rtsp.exchange(
        "DESCRIBE",
        &base_target,
        &[("Accept", "application/sdp"), DATE],
        &[],
    )?;
    let desc_str = std::str::from_utf8(&desc_resp.body)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid SDP response"))?;

    let negotiated_format = select_video_format(
        desc_str,
        req.supported_video_formats,
        req.server_codec_modes,
    );
    let codec = if negotiated_format & 0xF000 != 0 {
        Codec::Av1
    } else if negotiated_format & 0x0F00 != 0 {
        Codec::Hevc
    } else {
        Codec::H264
    };

    let enc_supported = sdp_value(desc_str, "x-ss-general.encryptionSupported").unwrap_or(0);
    let enc_requested = sdp_value(desc_str, "x-ss-general.encryptionRequested").unwrap_or(0);
    let feature_flags = sdp_value(desc_str, "x-ss-general.featureFlags").unwrap_or(0);
    let host_rfi = sdp_value(desc_str, "x-nv-video[0].refPicInvalidation") == Some(1);
    let decoder_rfi = host_rfi
        && match codec {
            Codec::H264 => (req.video_capabilities & 0x2) != 0,
            Codec::Hevc => (req.video_capabilities & 0x4) != 0,
            Codec::Av1 => (req.video_capabilities & 0x40) != 0,
        };

    let modern = (major, minor, patch) >= (7, 1, 431);
    let control_target = if modern {
        "streamid=control/13/0"
    } else {
        "streamid=control/1/0"
    };

    let audio_resp = rtsp.setup("streamid=audio/0/0", None)?;
    let session_id = audio_resp
        .get("session")
        .and_then(|f| f.split(';').next())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128 && s.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Missing RTSP Session ID"))?;
    let video_resp = rtsp.setup("streamid=video/0/0", Some(session_id))?;
    let control_resp = rtsp.setup(control_target, Some(session_id))?;

    let video_channel = media_channel(rtsp_peer, &video_resp, legacy_enet.then_some(47998))?;
    let audio_channel = media_channel(rtsp_peer, &audio_resp, legacy_enet.then_some(48000))?;
    let control_addr = server_address(rtsp_peer, &control_resp, legacy_enet.then_some(47999))?;
    let control_data = control_resp
        .get("x-ss-connect-data")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(0);

    let (hq_surround, normal_opus, hq_opus) = parse_opus_layouts(desc_str, channels)?;
    let use_hq_surround = hq_surround && req.bitrate_kbps >= 15_000 && local_route;

    // Pass Limelight ENCFLG_AUDIO (1) | ENCFLG_VIDEO (2) to Android SDP builder
    let client_wire_enc = req.client_encryption_flags & 0x03;
    let video_encrypted = req.version[3] < 0
        && ((client_wire_enc & 0x02 != 0 && enc_supported & 0x02 != 0)
            || (client_wire_enc & 0x02 == 0 && enc_requested & 0x02 != 0));
    let packet_size = clamp_packet_size(req.packet_size, local_route, video_encrypted);

    let offer_cfg = sdp_offer::Configuration {
        version: req.version,
        client_version,
        width: req.width,
        height: req.height,
        fps: req.fps,
        bitrate: req.bitrate_kbps,
        packet_size,
        encryption_header: 32,
        refresh_rate: if req.client_refresh_rate_x100 > 0 {
            req.client_refresh_rate_x100
        } else {
            req.fps.max(0).saturating_mul(100)
        },
        color_space: req.color_space,
        color_range: req.color_range,
        channels: channels as i32,
        channel_mask,
        rtsp_port: rtsp_peer.port(),
        video_port: video_channel.peer.port(),
        video_format: negotiated_format as u32,
        video_capabilities: req.video_capabilities as u32,
        audio_capabilities: 0x10, // CAPABILITY_SUPPORTS_ARBITRARY_AUDIO_DURATION
        encryption_supported: enc_supported,
        encryption_requested: enc_requested,
        encryption_enabled: 0,
        client_encryption: client_wire_enc,
        ipv4: rtsp_peer.is_ipv4(),
        local: local_route,
        high_quality_surround: use_hq_surround,
        decoder_invalidation: decoder_rfi,
    };
    let (offer_bytes, effects) = sdp_offer::android_offer(&offer_cfg, &rtsp_peer.ip().to_string())?;

    let announce_target = if modern {
        control_target
    } else {
        "streamid=video"
    };
    rtsp.exchange(
        "ANNOUNCE",
        announce_target,
        &[("Session", session_id), ("Content-Type", "application/sdp")],
        &offer_bytes,
    )?;

    for play_target in if modern {
        &["/"][..]
    } else {
        &["streamid=video", "streamid=audio"][..]
    } {
        rtsp.exchange("PLAY", play_target, &[("Session", session_id)], &[])?;
    }

    let audio_duration_ms = (effects.audio_duration as u32).max(5);
    let samples_per_frame = (48 * audio_duration_ms) as usize;
    let chosen_opus = if effects.high_quality_surround {
        hq_opus
    } else {
        normal_opus
    };
    let encryption_enabled =
        effects.encryption_enabled | if effects.audio_encryption { 4 } else { 0 };

    Ok(AndroidMediaSetup {
        video: video_channel,
        audio: audio_channel,
        control: control_addr,
        control_data,
        packet_size: effects.packet_size as u32,
        audio_duration_ms,
        encryption_enabled,
        sunshine_feature_flags: feature_flags,
        negotiated_video_format: negotiated_format,
        codec,
        opus: NegotiatedOpus {
            samples_per_frame,
            ..chosen_opus
        },
    })
}

fn clamp_packet_size(requested_packet_size: i32, local_route: bool, video_encrypted: bool) -> i32 {
    // Keep LAN UDP packets safely under Ethernet (1500B) and PPPoE (1492B) MTU
    // even with IPv6 (40B) + UDP (8B) headers: 1408 + 48 = 1456 <= 1492.
    let max_packet_size = if !local_route {
        1024
    } else if video_encrypted {
        1408 + 32
    } else {
        1408
    };
    (requested_packet_size & !15).clamp(512, max_packet_size)
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    #[test]
    fn clamp_packet_size_enforces_host_bounds_and_alignment() {
        // Encrypted LAN allows up to 1440 so packetSize after 32B header subtraction is <= 1408,
        // fitting safely inside PPPoE (1492B) and Ethernet (1500B) MTU even over IPv6.
        assert_eq!(clamp_packet_size(9000, true, true), 1440);
        assert_eq!(clamp_packet_size(1440, true, true), 1440);
        assert_eq!(clamp_packet_size(1392, true, true), 1392);
        // Unencrypted LAN caps directly at 1408.
        assert_eq!(clamp_packet_size(9000, true, false), 1408);
        assert_eq!(clamp_packet_size(1440, true, false), 1408);
        // Non-LAN / overlay routes cap at 1024.
        assert_eq!(clamp_packet_size(1392, false, true), 1024);
        assert_eq!(clamp_packet_size(9000, false, false), 1024);
        // Lower bound is 512 and 16-byte aligned.
        assert_eq!(clamp_packet_size(100, true, true), 512);
        assert_eq!(clamp_packet_size(-1, false, false), 512);
        assert_eq!(clamp_packet_size(1399, true, true), 1392);
    }

    #[test]
    fn virtual_overlay_ips_are_non_local_for_rtsp_policy() {
        let tailscale = IpAddr::V4(Ipv4Addr::new(100, 64, 1, 2));
        let easytier = IpAddr::V4(Ipv4Addr::new(10, 126, 126, 5));
        let zerotier = IpAddr::V4(Ipv4Addr::new(10, 144, 0, 10));
        let openvpn = IpAddr::V4(Ipv4Addr::new(10, 8, 0, 6));
        let wireguard = IpAddr::V4(Ipv4Addr::new(10, 66, 66, 2));
        let clash_tun = IpAddr::V4(Ipv4Addr::new(198, 18, 0, 10));
        let public_ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10));
        let lan = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50));
        for ip in [tailscale, easytier, zerotier, openvpn, wireguard, clash_tun, public_ip] {
            assert!(!is_local_lan_route(0, ip));
            assert!(!is_local_lan_route(-1, ip));
        }
        assert!(is_local_lan_route(0, lan));
        assert!(is_local_lan_route(-1, lan));
        assert!(!is_local_lan_route(1, lan));
    }
}
