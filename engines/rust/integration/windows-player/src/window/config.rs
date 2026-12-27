use piulink_windows_player::{
    canonical_socket_addr,
    decode_probe::{self, DecodeProbeReport},
    Codec, SetupRequest, VideoProfile,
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
    #[serde(default)]
    pub(super) host_name: Option<String>,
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
    #[serde(default)]
    pub(super) key_map: Option<String>,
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

    pub(super) fn resolve_key_map_spec(
        &self,
        cli_spec: Option<&str>,
        env_spec: Option<&str>,
    ) -> Option<String> {
        fn clean(o: Option<&str>) -> Option<&str> {
            o.map(str::trim).filter(|s| !s.is_empty())
        }
        clean(cli_spec)
            .or_else(|| clean(env_spec))
            .or_else(|| clean(self.key_map.as_deref()))
            .map(str::to_owned)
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

    pub(super) fn resolve_codec(&self) -> io::Result<Codec> {
        let normalized = self.codec.trim().to_ascii_lowercase();
        let needs_probe = !self.enable_yuv444
            && (normalized == "auto"
                || (normalized == "av1"
                    && self
                        .server_codec_modes
                        .is_some_and(|modes| modes & av1_mode_mask(self.hdr, false) == 0)));
        let probe_report = needs_probe.then(|| {
            decode_probe::load_or_run_decode_probe(
                env!("CARGO_PKG_VERSION"),
                self.width,
                self.height,
                self.fps,
            )
        });
        resolve_video_codec(
            &self.codec,
            self.server_codec_modes,
            self.hdr,
            self.enable_yuv444,
            probe_report.as_ref(),
            self.width,
            self.height,
            self.fps,
        )
    }

    pub(super) fn setup(&self) -> io::Result<SetupRequest<'_>> {
        let codec = self.resolve_codec()?;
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

pub(super) fn parse_key_map_from_args<I, S>(args: I) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let s = arg.as_ref();
        if s == "--key-map" {
            if let Some(value) = iter.next() {
                let trimmed = value.as_ref().trim();
                return Some(if trimmed.is_empty() {
                    "none".to_owned()
                } else {
                    trimmed.to_owned()
                });
            }
        } else if let Some(value) = s.strip_prefix("--key-map=") {
            let trimmed = value.trim();
            return Some(if trimmed.is_empty() {
                "none".to_owned()
            } else {
                trimmed.to_owned()
            });
        }
    }
    None
}

fn av1_mode_mask(hdr: bool, enable_yuv444: bool) -> u32 {
    match (hdr, enable_yuv444) {
        (false, false) => 0x010000,
        (true, false) => 0x020000,
        (false, true) => 0x200000,
        (true, true) => 0x400000,
    }
}

pub(super) fn resolve_video_codec(
    requested: &str,
    server_codec_modes: Option<u32>,
    hdr: bool,
    enable_yuv444: bool,
    probe_report: Option<&DecodeProbeReport>,
    width: u32,
    height: u32,
    fps: u16,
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
        "auto" => {
            if let Some(report) = probe_report {
                if let Some(codec) = decode_probe::recommended_codec_for_host(
                    report,
                    server_codec_modes,
                    hdr,
                    width,
                    height,
                    fps,
                ) {
                    return Ok(codec);
                }
            }
            if hdr {
                if server_codec_modes
                    .is_some_and(|modes| modes & 0x0200 == 0 && modes & 0x020000 != 0)
                {
                    Ok(Codec::Av1)
                } else {
                    Ok(Codec::Hevc)
                }
            } else {
                Ok(Codec::H264)
            }
        }
        "h.264" | "h264" | "avc" => Ok(Codec::H264),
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
            let av1_mask = av1_mode_mask(hdr, enable_yuv444);
            if server_codec_modes.is_some_and(|modes| modes & av1_mask == 0) {
                resolve_video_codec(
                    "auto",
                    server_codec_modes,
                    hdr,
                    enable_yuv444,
                    probe_report,
                    width,
                    height,
                    fps,
                )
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
    use piulink_windows_player::decode_probe::{
        CodecTierResult, ProbeCodec, ProbeResolution, BACKEND_D3D11VA, BACKEND_SOFTWARE,
    };

    fn sample_probe_report(results: Vec<CodecTierResult>) -> DecodeProbeReport {
        DecodeProbeReport::new("0.7.0", "RTX 5090 D", "572.16", 60, results)
    }

    #[test]
    fn auto_and_av1_fallback_use_decode_probe_intersection_with_host_support() {
        let all_fast = sample_probe_report(vec![
            CodecTierResult::new(
                "RTX 5090 D",
                "572.16",
                ProbeCodec::Av1,
                ProbeResolution::P1080,
                60,
                BACKEND_D3D11VA,
                Some(0.4),
            ),
            CodecTierResult::new(
                "RTX 5090 D",
                "572.16",
                ProbeCodec::Hevc,
                ProbeResolution::P1080,
                60,
                BACKEND_D3D11VA,
                Some(0.3),
            ),
            CodecTierResult::new(
                "RTX 5090 D",
                "572.16",
                ProbeCodec::H264,
                ProbeResolution::P1080,
                60,
                BACKEND_D3D11VA,
                Some(0.25),
            ),
        ]);
        let h264_only_fast = sample_probe_report(vec![
            CodecTierResult::new(
                "Legacy GPU",
                "309.08",
                ProbeCodec::Av1,
                ProbeResolution::P1080,
                60,
                BACKEND_SOFTWARE,
                Some(32.0),
            ),
            CodecTierResult::new(
                "Legacy GPU",
                "309.08",
                ProbeCodec::Hevc,
                ProbeResolution::P1080,
                60,
                BACKEND_SOFTWARE,
                Some(24.0),
            ),
            CodecTierResult::new(
                "Legacy GPU",
                "309.08",
                ProbeCodec::H264,
                ProbeResolution::P1080,
                60,
                BACKEND_D3D11VA,
                Some(4.0),
            ),
        ]);

        // Host supporting AV1 + HEVC + H.264 SDR: benchmark-driven auto picks AV1 SDR.
        let full_host_modes = Some(0x010301);
        assert_eq!(
            resolve_video_codec(
                "auto",
                full_host_modes,
                false,
                false,
                Some(&all_fast),
                1920,
                1080,
                60,
            )
            .unwrap(),
            Codec::Av1
        );

        // macOS M4 host: H.264 + HEVC + HEVC Main10 + HEVC 4:4:4, no AV1 bits.
        // Auto intersects probe with host -> selects HEVC; legacy GPU where HEVC is over budget -> selects H.264.
        let mac_m4_modes = Some(0x180301);
        assert_eq!(
            resolve_video_codec(
                "AV1",
                mac_m4_modes,
                false,
                false,
                Some(&all_fast),
                1920,
                1080,
                60,
            )
            .unwrap(),
            Codec::Hevc
        );
        assert_eq!(
            resolve_video_codec(
                "AV1",
                mac_m4_modes,
                false,
                false,
                Some(&h264_only_fast),
                1920,
                1080,
                60,
            )
            .unwrap(),
            Codec::H264
        );
        assert_eq!(
            resolve_video_codec(
                "auto",
                mac_m4_modes,
                false,
                false,
                Some(&all_fast),
                1920,
                1080,
                60,
            )
            .unwrap(),
            Codec::Hevc
        );
        assert_eq!(
            resolve_video_codec(
                "auto",
                mac_m4_modes,
                false,
                false,
                Some(&h264_only_fast),
                1920,
                1080,
                60,
            )
            .unwrap(),
            Codec::H264
        );
        assert_eq!(
            resolve_video_codec(
                "auto",
                mac_m4_modes,
                true,
                false,
                Some(&all_fast),
                1920,
                1080,
                60,
            )
            .unwrap(),
            Codec::Hevc
        );

        // Host supporting AV1 SDR keeps AV1 when explicitly selected.
        assert_eq!(
            resolve_video_codec("AV1", full_host_modes, false, false, None, 1920, 1080, 60)
                .unwrap(),
            Codec::Av1
        );
        // Host supporting only H.264 falls back from auto/HEVC/AV1 to H.264.
        assert_eq!(
            resolve_video_codec(
                "auto",
                Some(0x0001),
                false,
                false,
                Some(&all_fast),
                1920,
                1080,
                60,
            )
            .unwrap(),
            Codec::H264
        );
        assert_eq!(
            resolve_video_codec("HEVC", Some(0x0001), false, false, None, 1920, 1080, 60)
                .unwrap(),
            Codec::H264
        );
        assert_eq!(
            resolve_video_codec(
                "AV1",
                Some(0x0001),
                false,
                false,
                Some(&all_fast),
                1920,
                1080,
                60,
            )
            .unwrap(),
            Codec::H264
        );
        // Safe fallback when probe is absent (e.g. probe failed): SDR -> H.264, HDR -> HEVC/AV1.
        assert_eq!(
            resolve_video_codec("auto", full_host_modes, false, false, None, 1920, 1080, 60)
                .unwrap(),
            Codec::H264
        );
    }

    #[test]
    fn auto_avoids_codec_that_exceeds_frame_budget_even_if_host_supports_it() {
        // AV1 is over the 10ms (0.6 * 16.67ms) 60fps budget; HEVC is well under budget.
        let report = sample_probe_report(vec![
            CodecTierResult::new(
                "Midrange GPU",
                "560.94",
                ProbeCodec::Av1,
                ProbeResolution::Uhd4k,
                60,
                BACKEND_SOFTWARE,
                Some(18.5),
            ),
            CodecTierResult::new(
                "Midrange GPU",
                "560.94",
                ProbeCodec::Hevc,
                ProbeResolution::Uhd4k,
                60,
                BACKEND_D3D11VA,
                Some(2.1),
            ),
            CodecTierResult::new(
                "Midrange GPU",
                "560.94",
                ProbeCodec::H264,
                ProbeResolution::Uhd4k,
                60,
                BACKEND_D3D11VA,
                Some(1.8),
            ),
        ]);
        assert_eq!(
            resolve_video_codec(
                "auto",
                Some(0x030301),
                false,
                false,
                Some(&report),
                3840,
                2160,
                60,
            )
            .unwrap(),
            Codec::Hevc
        );
        assert_eq!(
            resolve_video_codec(
                "auto",
                Some(0x030301),
                true,
                false,
                Some(&report),
                3840,
                2160,
                60,
            )
            .unwrap(),
            Codec::Hevc
        );
    }

    #[test]
    fn resolve_key_map_spec_skips_blank_cli_and_env_overrides() {
        let mut cfg: Config = serde_json::from_str(
            r#"{"endpoint":"127.0.0.1:48010","rtspUrl":"rtsp://127.0.0.1:48010","riKey":[0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15],"riKeyId":1,"width":1920,"height":1080,"fps":60,"codec":"h264","bitrateKbps":10000,"audioChannels":2,"displayMode":"windowed","desktopMouseMode":true,"hdr":false,"keyMap":"  capslock=ctrl  "}"#,
        )
        .unwrap();
        assert_eq!(
            cfg.resolve_key_map_spec(Some("   "), Some("")).as_deref(),
            Some("capslock=ctrl")
        );
        assert_eq!(
            cfg.resolve_key_map_spec(None, Some("  a=b ")).as_deref(),
            Some("a=b")
        );
        assert_eq!(
            cfg.resolve_key_map_spec(Some(" c=d "), Some("a=b")).as_deref(),
            Some("c=d")
        );
        cfg.key_map = Some("   ".to_string());
        assert_eq!(cfg.resolve_key_map_spec(Some(""), Some("  ")), None);
    }
}
