use piulink_windows_player::{
    canonical_socket_addr, Codec, Decoder, SetupRequest, VideoProfile,
};
use serde::Deserialize;
use std::{
    io::{self, BufRead, Read},
    net::{IpAddr, SocketAddr, ToSocketAddrs},
};
use zeroize::{Zeroize, Zeroizing};

const MAX_CONFIG: u64 = 16 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Config {
    pub(super) endpoint: String,
    pub(super) peer_address: Option<String>,
    pub(super) rtsp_url: String,
    pub(super) ri_key: [u8; 16],
    pub(super) ri_key_id: i32,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) fps: u16,
    pub(super) codec: String,
    pub(super) server_codec_modes: Option<u32>,
    pub(super) bitrate_kbps: u32,
    pub(super) bitrate_ceiling_kbps: Option<u32>,
    #[serde(default)]
    pub(super) auto_bitrate: bool,
    #[serde(default)]
    pub(super) auto_bitrate_preference: String,
    #[serde(default)]
    pub(super) hold_quality_on_loss: bool,
    pub(super) audio_channels: u8,
    pub(super) display_mode: String,
    pub(super) enable_vsync: Option<bool>,
    pub(super) desktop_mouse_mode: bool,
    pub(super) app_version: Option<String>,
    #[serde(default)]
    pub(super) gfe_version: Option<String>,
    #[serde(default)]
    pub(super) display_id: Option<String>,
    #[serde(default)]
    pub(super) remote_os: Option<String>,
    pub(super) hdr: bool,
    #[serde(default)]
    pub(super) enable_yuv444: bool,
    #[serde(default)]
    pub(super) show_performance_overlay: bool,
    #[serde(default)]
    pub(super) hud_mode: String,
    #[serde(default)]
    pub(super) last_active_hud_mode: String,
    #[serde(default)]
    pub(super) show_virtual_gamepad: bool,
    #[serde(default)]
    pub(super) capture_system_keys: String,
    #[serde(default)]
    pub(super) frame_pacing: bool,
    #[serde(default)]
    pub(super) color_range: String,
    #[serde(default)]
    pub(super) mute_on_focus_loss: bool,
    #[serde(default)]
    pub(super) background_gamepad: bool,
    #[serde(default)]
    pub(super) swap_gamepad_face_buttons: bool,
    #[serde(default)]
    pub(super) multi_controller: bool,
    #[serde(default)]
    pub(super) gamepad_deadzone_percent: u8,
}

impl Config {
    pub(super) fn read() -> io::Result<Self> {
        let mut line = Zeroizing::new(Vec::new());
        io::stdin()
            .lock()
            .take(MAX_CONFIG + 1)
            .read_until(b'\n', &mut line)?;
        if line.len() > MAX_CONFIG as usize || !line.ends_with(b"\n") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid private player configuration",
            ));
        }
        serde_json::from_slice(&line).map_err(io::Error::other)
    }

    pub(super) fn initial_hud_mode(&self) -> piulink_client_app::HudMode {
        use piulink_client_app::HudMode;
        if self.hud_mode.trim().is_empty() {
            if self.show_performance_overlay {
                HudMode::Simple
            } else {
                HudMode::Off
            }
        } else {
            HudMode::from_str_loose(&self.hud_mode)
        }
    }

    fn target(&self) -> io::Result<SocketAddr> {
        let reject_unscoped_link_local = |addr: SocketAddr| -> io::Result<SocketAddr> {
            let addr = canonical_socket_addr(addr);
            if let SocketAddr::V6(v6) = &addr {
                if v6.ip().is_unicast_link_local() && v6.scope_id() == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrNotAvailable,
                        "Link-local IPv6 media peer is missing an interface zone ID",
                    ));
                }
            }
            Ok(addr)
        };
        if let Some(address) = &self.peer_address {
            let parsed = address
                .parse()
                .or_else(|_| {
                    address
                        .parse::<IpAddr>()
                        .map(|ip| SocketAddr::new(ip.to_canonical(), 47989))
                })
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "Invalid verified media peer")
                })?;
            return reject_unscoped_link_local(parsed);
        }
        if let Ok(endpoint) = self.endpoint.parse::<SocketAddr>() {
            return reject_unscoped_link_local(endpoint);
        }
        let host = self.endpoint.trim_matches(['[', ']']);
        if let Ok(ip) = host.parse::<IpAddr>() {
            return reject_unscoped_link_local(SocketAddr::new(ip.to_canonical(), 47989));
        }
        let mut resolved = (host, 47989)
            .to_socket_addrs()?
            .map(canonical_socket_addr)
            .filter(|addr| {
                !matches!(
                    addr,
                    SocketAddr::V6(v6) if v6.ip().is_unicast_link_local() && v6.scope_id() == 0
                )
            });
        resolved.next().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                "Media peer address was unavailable",
            )
        })
    }

    pub(super) fn setup(&self) -> io::Result<SetupRequest<'_>> {
        let hevc_hw =
            Decoder::supports_hardware(Codec::Hevc, self.width, self.height, self.fps);
        let codec = resolve_video_codec(
            &self.codec,
            self.server_codec_modes,
            self.hdr,
            self.enable_yuv444,
            hevc_hw,
        )?;
        let mut version = [7, 1, 450, -1];
        if let Some(value) = &self.app_version {
            if value.split('.').count() == 3 {
                version[3] = 0;
            }
            for (segment, component) in value.split('.').zip(&mut version) {
                if let Ok(parsed) = segment.parse() {
                    *component = parsed;
                }
            }
        }
        let peer = self.target()?;
        let local = match peer.ip() {
            IpAddr::V4(ip) => ip.is_private() || ip.is_link_local(),
            IpAddr::V6(ip) => ip.is_unique_local() || ip.is_unicast_link_local(),
        };
        Ok(SetupRequest {
            peer,
            session_url: &self.rtsp_url,
            key: &self.ri_key,
            key_id: self.ri_key_id as u32,
            version,
            width: self.width,
            height: self.height,
            fps: self.fps,
            codec,
            bitrate_kbps: self.bitrate_kbps,
            channels: self.audio_channels,
            local,
            full_color_range: self.color_range == "full",
            hdr: self.hdr,
            yuv444: self.enable_yuv444,
            server_codec_modes: self.server_codec_modes,
        })
    }
}

impl Drop for Config {
    fn drop(&mut self) {
        self.ri_key.zeroize();
        self.ri_key_id.zeroize();
        self.rtsp_url.zeroize();
    }
}

pub(super) fn resolve_video_codec(
    requested: &str,
    server_codec_modes: Option<u32>,
    hdr: bool,
    enable_yuv444: bool,
    hevc_hw: bool,
) -> io::Result<Codec> {
    let normalized = requested.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "auto" if enable_yuv444 => server_codec_modes
            .and_then(|modes| VideoProfile::preferred_444_codec(modes, hdr))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "The host did not advertise a compatible 4:4:4 codec",
                )
            }),
        "auto"
            if hdr
                && server_codec_modes
                    .is_some_and(|modes| modes & 0x0200 == 0 && modes & 0x020000 != 0) =>
        {
            Ok(Codec::Av1)
        }
        "auto" if hdr => Ok(Codec::Hevc),
        "auto" if server_codec_modes.is_some_and(|modes| modes & 0x0100 != 0) && hevc_hw => {
            Ok(Codec::Hevc)
        }
        "auto" | "h.264" | "h264" | "avc" => Ok(Codec::H264),
        "hevc" | "h265" | "h.265" => {
            if !hdr
                && !enable_yuv444
                && server_codec_modes.is_some_and(|modes| modes & 0x0100 == 0)
            {
                Ok(Codec::H264)
            } else {
                Ok(Codec::Hevc)
            }
        }
        "av1" => {
            let av1_mask = match (hdr, enable_yuv444) {
                (false, false) => 0x010000,
                (true, false) => 0x020000,
                (false, true) => 0x200000,
                (true, true) => 0x400000,
            };
            if server_codec_modes.is_some_and(|modes| modes & av1_mask == 0) {
                resolve_video_codec("auto", server_codec_modes, hdr, enable_yuv444, hevc_hw)
            } else {
                Ok(Codec::Av1)
            }
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Unsupported video codec",
        )),
    }
}

#[cfg(test)]
mod codec_tests {
    use super::*;

    #[test]
    fn auto_and_av1_fallback_when_host_lacks_av1() {
        // macOS M4 host: H.264 + HEVC + HEVC Main10 + HEVC 4:4:4, no AV1 bits.
        let mac_m4_modes = Some(0x180301);
        assert_eq!(
            resolve_video_codec("AV1", mac_m4_modes, false, false, true).unwrap(),
            Codec::Hevc
        );
        assert_eq!(
            resolve_video_codec("AV1", mac_m4_modes, false, false, false).unwrap(),
            Codec::H264
        );
        assert_eq!(
            resolve_video_codec("auto", mac_m4_modes, false, false, true).unwrap(),
            Codec::Hevc
        );
        assert_eq!(
            resolve_video_codec("auto", mac_m4_modes, true, false, true).unwrap(),
            Codec::Hevc
        );
        // Host supporting AV1 SDR keeps AV1 when explicitly selected.
        assert_eq!(
            resolve_video_codec("AV1", Some(0x010301), false, false, true).unwrap(),
            Codec::Av1
        );
        // Host supporting only H.264 falls back from HEVC/AV1 to H.264.
        assert_eq!(
            resolve_video_codec("HEVC", Some(0x0001), false, false, true).unwrap(),
            Codec::H264
        );
        assert_eq!(
            resolve_video_codec("AV1", Some(0x0001), false, false, true).unwrap(),
            Codec::H264
        );
    }
}
