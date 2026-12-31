use piulink_windows_player::{BitrateSample, Codec, VideoProfile};

#[derive(Clone, Copy, Default)]
pub struct Performance {
    pub profile: Option<VideoProfile>,
    pub sample: Option<BitrateSample>,
    pub decoder_backend: Option<&'static str>,
}

impl Performance {
    pub fn lines(self, width: u32, height: u32) -> [String; 4] {
        let heading = match self.profile {
            Some(profile) => {
                let codec = match profile.codec() {
                    Codec::H264 => "H.264",
                    Codec::Hevc => "HEVC",
                    Codec::Av1 => "AV1",
                };
                let range = if profile.bit_depth() == 10 {
                    "HDR"
                } else {
                    "SDR"
                };
                let chroma = if profile.packed_444().is_some() {
                    "  ·  4:4:4"
                } else {
                    ""
                };
                format!("{width} × {height}  ·  {codec}  ·  {range}{chroma}")
            }
            None => format!("{width} × {height}"),
        };
        let Some(sample) = self.sample else {
            return [
                heading,
                "正在采集串流数据…".into(),
                String::new(),
                String::new(),
            ];
        };
        let display = number(sample.rendered_fps, "");
        let loss = number(sample.network_loss_percent, "%");
        let rtt = sample
            .rtt_ms
            .map_or_else(|| "—".into(), |ms| format!("{ms} ms"));
        let host = number(sample.host_ms, " ms");
        let decode = number(sample.decode_ms, " ms");
        let render = number(sample.render_ms, " ms");
        let decode_stall = sample.received_fps >= 25.0
            && sample
                .rendered_fps
                .is_some_and(|rfps| rfps < sample.received_fps * 0.55);
        let qos_alert =
            sample.idr_storm_count >= 3 || sample.wan_relief_kbps > 0 || decode_stall;
        let line4 = if qos_alert {
            format!("主机 {host}  ·  解码 {decode}  ·  疑似 UDP QoS 丢包(建议切TCP)")
        } else {
            format!("主机 {host}  ·  解码 {decode}  ·  绘制 {render}  ·  日志记录中")
        };
        [
            heading,
            format!("接收 {:.1} / 显示 {display} FPS", sample.received_fps),
            format!(
                "{:.2} Mb/s  ·  帧丢失 {loss}  ·  RTT {rtt}",
                f64::from(sample.received_kbps) / 1000.0
            ),
            line4,
        ]
    }

    pub fn simple_lines(self, width: u32, height: u32) -> [String; 4] {
        let Some(sample) = self.sample else {
            return [
                format!("{width} × {height}  ·  简单 HUD"),
                "正在采集串流数据…".into(),
                String::new(),
                String::new(),
            ];
        };
        let fps = sample.rendered_fps.unwrap_or(sample.received_fps);
        let rtt = sample
            .rtt_ms
            .map_or_else(|| "—".into(), |ms| format!("{ms} ms"));
        let loss = number(sample.network_loss_percent, "%");
        [
            format!("{width} × {height} @ {fps:.0} FPS"),
            format!(
                "{:.1} Mb/s  ·  RTT {rtt}  ·  丢帧 {loss}",
                f64::from(sample.received_kbps) / 1000.0
            ),
            String::new(),
            String::new(),
        ]
    }

    pub fn detailed_log_jsonl(self, width: u32, height: u32) -> String {
        let codec = match self.profile.map(|p| p.codec()) {
            Some(Codec::H264) => "H.264",
            Some(Codec::Hevc) => "HEVC",
            Some(Codec::Av1) => "AV1",
            None => "Auto",
        };
        let s = self.sample.unwrap_or_default();
        let backend = self.decoder_backend.unwrap_or("unknown");
        let snap = piulink_client_app::HudSnapshot {
            width,
            height,
            codec: codec.to_string(),
            decoder_backend: backend.to_string(),
            audio_backend: "WASAPI".to_string(),
            received_fps: s.received_fps,
            decoded_fps: s.rendered_fps.unwrap_or(s.received_fps),
            rendered_fps: s.rendered_fps.unwrap_or(s.received_fps),
            bitrate_mbps: s.received_kbps as f32 / 1000.0,
            target_bitrate_mbps: 0.0,
            rtt_ms: s.rtt_ms.unwrap_or(0),
            rtt_variance_ms: 0,
            host_encode_ms: s.host_ms.unwrap_or(0.0),
            avg_decode_ms: s.decode_ms.unwrap_or(0.0),
            queue_render_ms: s.render_ms.unwrap_or(0.0),
            dropped_frames: 0,
            total_frames: 0,
            route: String::new(),
            extra: String::new(),
            idr_storm_count: s.idr_storm_count,
            wan_relief_kbps: s.wan_relief_kbps,
            udp_qos_suspected: false,
        };
        snap.format_detailed_log_jsonl("windows")
    }
}

fn number(value: Option<f32>, unit: &str) -> String {
    value.map_or_else(|| "—".into(), |value| format!("{value:.1}{unit}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn performance_uses_decoded_dimensions_and_keeps_missing_counters_unknown() {
        let mut info = Performance {
            profile: Some(VideoProfile::Av144410),
            ..Default::default()
        };
        assert_eq!(
            info.lines(1280, 800)[0],
            "1280 × 800  ·  AV1  ·  HDR  ·  4:4:4"
        );
        assert_eq!(info.lines(1280, 800)[1], "正在采集串流数据…");
        info.sample = Some(BitrateSample {
            received_kbps: 14_920,
            received_fps: 59.8,
            rendered_fps: Some(57.2),
            network_loss_percent: Some(2.0),
            host_ms: None,
            decode_ms: Some(2.5),
            render_ms: Some(0.8),
            rtt_ms: Some(21),
            ..Default::default()
        });
        let lines = info.lines(1920, 1080);
        assert_eq!(lines[0], "1920 × 1080  ·  AV1  ·  HDR  ·  4:4:4");
        assert_eq!(lines[1], "接收 59.8 / 显示 57.2 FPS");
        assert_eq!(lines[2], "14.92 Mb/s  ·  帧丢失 2.0%  ·  RTT 21 ms");
        assert_eq!(lines[3], "主机 —  ·  解码 2.5 ms  ·  绘制 0.8 ms  ·  日志记录中");
    }

    #[test]
    fn detailed_log_jsonl_propagates_real_decoder_backend_name() {
        let mut info = Performance {
            profile: Some(VideoProfile::HevcMain),
            decoder_backend: Some("d3d11va"),
            sample: Some(BitrateSample {
                received_kbps: 20_000,
                received_fps: 60.0,
                rendered_fps: Some(60.0),
                decode_ms: Some(0.35),
                render_ms: Some(0.05),
                ..Default::default()
            }),
        };
        let hw_json: serde_json::Value =
            serde_json::from_str(&info.detailed_log_jsonl(1920, 1080)).unwrap();
        assert_eq!(hw_json["decoder"], "d3d11va");

        info.decoder_backend = Some("software");
        let sw_json: serde_json::Value =
            serde_json::from_str(&info.detailed_log_jsonl(1920, 1080)).unwrap();
        assert_eq!(sw_json["decoder"], "software");

        info.decoder_backend = None;
        let unknown_json: serde_json::Value =
            serde_json::from_str(&info.detailed_log_jsonl(1920, 1080)).unwrap();
        assert_eq!(unknown_json["decoder"], "unknown");
    }
}
