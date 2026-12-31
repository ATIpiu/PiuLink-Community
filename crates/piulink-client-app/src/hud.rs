//! Unified 3-state Performance HUD (`off` / `simple` / `detailed`) and fixed-size
//! rolling-overwrite global log writer shared across all 6 PiuLink clients.
//!
//! Policy:
//! - `HudMode::Off`: HUD hidden, detailed stream logging OFF.
//! - `HudMode::Simple`: compact key metrics only (resolution, FPS, bitrate, RTT, drop %),
//!   detailed stream logging OFF.
//! - `HudMode::Detailed`: full stream diagnostics (resolution, codec/decoder, recv/dec/ren FPS,
//!   actual/target bitrate, RTT/jitter, decode latency, dropped/total frames, route, audio, input)
//!   AND automatically records detailed stream telemetry lines into the platform's global log.
//! - Turning off `Detailed` (switching to `Simple` or `Off`, or ending stream) immediately
//!   stops detailed stream logging.
//! - Global log files NEVER exceed `max_bytes` (default 4 MiB); when appending would exceed
//!   the cap, oldest lines are discarded cleanly at UTF-8 line boundaries and overwritten.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

static BOUNDED_LOG_LOCK: Mutex<()> = Mutex::new(());
static BOUNDED_LOG_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

use serde::{Deserialize, Serialize};

/// Default hard cap for a single global log file (4 MiB).
pub const DEFAULT_GLOBAL_LOG_MAX_BYTES: u64 = 4 * 1024 * 1024;

/// Companion mTLS endpoint for joint (client + host) diagnostic log upload.
pub const JOINT_DIAGNOSTICS_UPLOAD_PATH: &str = "/v1/diagnostics/upload";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JointUploadSignal {
    pub correlation_id: String,
    pub client_platform: String,
    #[serde(default)]
    pub client_report_id: String,
    #[serde(default)]
    pub reason: String,
}

impl JointUploadSignal {
    pub fn to_json_string(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HudMode {
    #[default]
    Off,
    Simple,
    Detailed,
}

impl HudMode {
    /// Cycle `Off -> Simple -> Detailed -> Off`.
    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::Simple,
            Self::Simple => Self::Detailed,
            Self::Detailed => Self::Off,
        }
    }

    pub const fn is_visible(self) -> bool {
        !matches!(self, Self::Off)
    }

    /// Detailed stream logging runs ONLY while `HudMode::Detailed` is active.
    pub const fn should_log_detailed(self) -> bool {
        matches!(self, Self::Detailed)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Simple => "simple",
            Self::Detailed => "detailed",
        }
    }

    pub fn from_str_loose(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "simple" | "basic" | "compact" | "1" | "true" | "on" => Self::Simple,
            "detailed" | "advanced" | "full" | "2" => Self::Detailed,
            _ => Self::Off,
        }
    }

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Off => "已关闭",
            Self::Simple => "简单",
            Self::Detailed => "高级（自动记录日志）",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HudSnapshot {
    pub width: u32,
    pub height: u32,
    pub codec: String,
    pub decoder_backend: String,
    pub audio_backend: String,
    pub received_fps: f32,
    pub decoded_fps: f32,
    pub rendered_fps: f32,
    pub bitrate_mbps: f32,
    pub target_bitrate_mbps: f32,
    pub rtt_ms: u32,
    pub rtt_variance_ms: u32,
    /// Host GPU capture + encode latency in milliseconds (from stream header `host_latency_100us`).
    #[serde(default)]
    pub host_encode_ms: f32,
    /// Client hardware/software decode latency in milliseconds.
    pub avg_decode_ms: f32,
    /// Client receive-to-decode queue / render latency in milliseconds.
    #[serde(default)]
    pub queue_render_ms: f32,
    pub dropped_frames: u64,
    pub total_frames: u64,
    pub route: String,
    pub extra: String,
    /// Host-side WAN IDR recovery storm count (0 when healthy).
    #[serde(default)]
    pub idr_storm_count: u32,
    /// Host-side WAN IDR relief stepped-down bitrate in kbps (0 when inactive).
    #[serde(default)]
    pub wan_relief_kbps: u32,
    /// Explicit or heuristically detected cross-ISP UDP QoS throttling / packet loss.
    #[serde(default)]
    pub udp_qos_suspected: bool,
}

impl HudSnapshot {
    pub fn drop_pct(&self) -> f32 {
        if self.total_frames == 0 {
            0.0
        } else {
            (self.dropped_frames as f32 * 100.0) / (self.total_frames as f32)
        }
    }

    /// Detects likely cross-ISP UDP QoS throttling from either Host IDR storm telemetry
    /// or severe client-side receive-vs-decode FPS divergence (receiving packets but
    /// unable to decode complete GOPs due to lost keyframe shards).
    pub fn is_udp_qos_suspected(&self) -> bool {
        let decode_stall = self.received_fps >= 25.0
            && self.decoded_fps < (self.received_fps * 0.55);
        self.udp_qos_suspected
            || self.idr_storm_count >= 3
            || self.wan_relief_kbps > 0
            || decode_stall
    }

    /// Estimated one-way end-to-end latency (RTT/2 + host encode + client decode + queue/render).
    pub fn estimated_e2e_ms(&self) -> f32 {
        (self.rtt_ms as f32 * 0.5)
            + self.host_encode_ms.max(0.0)
            + self.avg_decode_ms.max(0.0)
            + self.queue_render_ms.max(0.0)
    }

    /// Compact 1-2 line summary for Simple HUD mode.
    pub fn format_simple(&self) -> String {
        let fps = if self.rendered_fps > 0.0 {
            self.rendered_fps
        } else if self.decoded_fps > 0.0 {
            self.decoded_fps
        } else {
            self.received_fps
        };
        let mut line = format!(
            "{}×{} @ {:.0} fps · {:.1} Mbps · {} ms",
            self.width, self.height, fps, self.bitrate_mbps, self.rtt_ms
        );
        let drop = self.drop_pct();
        if drop > 0.05 {
            line.push_str(&format!(" · 丢帧 {:.1}%", drop));
        }
        if self.is_udp_qos_suspected() {
            line.push_str(" · 疑似 UDP QoS");
        }
        line
    }

    /// Rich multi-line telemetry for Detailed (Advanced) HUD mode.
    pub fn format_detailed(&self) -> String {
        let mut lines = Vec::with_capacity(7);
        let codec = if self.codec.is_empty() {
            "Auto"
        } else {
            &self.codec
        };
        let backend = if self.decoder_backend.is_empty() {
            "Native"
        } else {
            &self.decoder_backend
        };
        lines.push(format!(
            "视频: {}×{} · {} ({})",
            self.width, self.height, codec, backend
        ));
        lines.push(format!(
            "帧率: 接收 {:.1} / 解码 {:.1} / 渲染 {:.1} fps",
            self.received_fps, self.decoded_fps, self.rendered_fps
        ));
        if self.target_bitrate_mbps > 0.0 {
            lines.push(format!(
                "码率: {:.2} / {:.1} Mbps · 丢帧 {}/{} ({:.2}%)",
                self.bitrate_mbps,
                self.target_bitrate_mbps,
                self.dropped_frames,
                self.total_frames,
                self.drop_pct()
            ));
        } else {
            lines.push(format!(
                "码率: {:.2} Mbps · 丢帧 {}/{} ({:.2}%)",
                self.bitrate_mbps,
                self.dropped_frames,
                self.total_frames,
                self.drop_pct()
            ));
        }
        let host_enc = if self.host_encode_ms > 0.0 {
            format!("{:.1} ms", self.host_encode_ms)
        } else {
            "—".to_string()
        };
        lines.push(format!(
            "耗时: 主机编码 {} · 客户端解码 {:.2} ms · 排队 {:.1} ms",
            host_enc, self.avg_decode_ms, self.queue_render_ms
        ));
        lines.push(format!(
            "网络: RTT {} ms (±{} ms) · 端到端估算 {:.1} ms",
            self.rtt_ms,
            self.rtt_variance_ms,
            self.estimated_e2e_ms()
        ));
        let mut tail = Vec::new();
        if !self.route.is_empty() {
            tail.push(format!("链路: {}", self.route));
        }
        if !self.audio_backend.is_empty() {
            tail.push(format!("音频: {}", self.audio_backend));
        }
        tail.push("日志: 自动记录中".to_string());
        lines.push(tail.join(" · "));
        if self.is_udp_qos_suspected() {
            let mut qos = String::from("告警: 疑似 UDP QoS 丢包/限速");
            if self.idr_storm_count > 0 {
                qos.push_str(&format!(" (IDR风暴×{})", self.idr_storm_count));
            }
            if self.wan_relief_kbps > 0 {
                qos.push_str(&format!(
                    " · 主机降速至 {:.1} Mbps",
                    self.wan_relief_kbps as f32 / 1000.0
                ));
            }
            qos.push_str(" · 建议切外层 TCP 模式");
            lines.push(qos);
        }
        if !self.extra.trim().is_empty() {
            lines.push(self.extra.trim().to_string());
        }
        lines.join("\n")
    }

    /// Format structured JSONL line for detailed stream logging.
    pub fn format_detailed_log_jsonl(&self, platform: &str) -> String {
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        serde_json::json!({
            "ts_ms": ts_ms,
            "level": "INFO",
            "event": "stream.hud.detailed_stats",
            "module": "stream-hud",
            "platform": platform,
            "width": self.width,
            "height": self.height,
            "codec": self.codec,
            "decoder": self.decoder_backend,
            "audio": self.audio_backend,
            "received_fps": (self.received_fps * 10.0).round() / 10.0,
            "decoded_fps": (self.decoded_fps * 10.0).round() / 10.0,
            "rendered_fps": (self.rendered_fps * 10.0).round() / 10.0,
            "bitrate_mbps": (self.bitrate_mbps * 100.0).round() / 100.0,
            "target_bitrate_mbps": (self.target_bitrate_mbps * 10.0).round() / 10.0,
            "rtt_ms": self.rtt_ms,
            "rtt_variance_ms": self.rtt_variance_ms,
            "host_encode_ms": (self.host_encode_ms * 100.0).round() / 100.0,
            "avg_decode_ms": (self.avg_decode_ms * 100.0).round() / 100.0,
            "queue_render_ms": (self.queue_render_ms * 100.0).round() / 100.0,
            "estimated_e2e_ms": (self.estimated_e2e_ms() * 10.0).round() / 10.0,
            "dropped_frames": self.dropped_frames,
            "total_frames": self.total_frames,
            "drop_pct": (self.drop_pct() * 100.0).round() / 100.0,
            "route": self.route,
            "idr_storm_count": self.idr_storm_count,
            "wan_relief_kbps": self.wan_relief_kbps,
            "udp_qos_suspected": self.is_udp_qos_suspected(),
        })
        .to_string()
    }
}

/// Append a single log line (adding `\n` if missing) to `path`, guaranteeing the file
/// NEVER exceeds `max_bytes`. When appending would exceed `max_bytes`, the oldest leading
/// lines are discarded cleanly at UTF-8 newline boundaries and the file is overwritten
/// in place with the newest ~75% of `max_bytes` plus the new line.
pub fn append_bounded_log_line(path: &Path, line: &str, max_bytes: u64) -> std::io::Result<()> {
    let _guard = BOUNDED_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cap = max_bytes.max(1024) as usize;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }

    let mut sanitized: String = line
        .trim_end_matches(['\r', '\n'])
        .chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect();
    if sanitized.len() >= cap {
        let mut cut = cap - 1;
        while cut > 0 && !sanitized.is_char_boundary(cut) {
            cut -= 1;
        }
        sanitized.truncate(cut);
    }
    sanitized.push('\n');
    let payload = sanitized.into_bytes();

    let current_len = fs::metadata(path).map(|m| m.len() as usize).unwrap_or(0);
    if current_len + payload.len() <= cap {
        let mut f = OpenOptions::new().create(true).append(true).open(path)?;
        f.write_all(&payload)?;
        return Ok(());
    }

    // Overwrite oldest log lines cleanly on a newline boundary so total size <= ~75% of cap.
    let existing = fs::read(path).unwrap_or_default();
    let keep_budget = ((cap * 3) / 4).saturating_sub(payload.len());
    let tail: &[u8] = if existing.len() <= keep_budget {
        &existing
    } else {
        let raw_start = existing.len() - keep_budget;
        match existing[raw_start..].iter().position(|&b| b == b'\n') {
            Some(offset) => &existing[raw_start + offset + 1..],
            None => &[],
        }
    };

    let mut combined = Vec::with_capacity(tail.len() + payload.len());
    combined.extend_from_slice(tail);
    combined.extend_from_slice(&payload);

    let seq = BOUNDED_LOG_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = path.with_extension(format!("log.tmp-{}-{seq}", std::process::id()));
    let write_res = (|| -> std::io::Result<()> {
        let mut tmp = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        tmp.write_all(&combined)?;
        tmp.sync_all()?;
        drop(tmp);
        for attempt in 0..4 {
            match fs::rename(&tmp_path, path) {
                Ok(()) => return Ok(()),
                Err(_) if attempt < 3 => std::thread::sleep(std::time::Duration::from_millis(5)),
                Err(err) => return Err(err),
            }
        }
        unreachable!()
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hud_mode_cycles_and_gates_detailed_logging() {
        assert_eq!(HudMode::Off.next(), HudMode::Simple);
        assert_eq!(HudMode::Simple.next(), HudMode::Detailed);
        assert_eq!(HudMode::Detailed.next(), HudMode::Off);
        assert!(!HudMode::Off.should_log_detailed());
        assert!(!HudMode::Simple.should_log_detailed());
        assert!(HudMode::Detailed.should_log_detailed());
    }

    #[test]
    fn bounded_log_never_exceeds_cap_and_overwrites_oldest_lines() {
        let path = std::env::temp_dir().join(format!(
            "piulink-bounded-log-test-{}.jsonl",
            std::process::id()
        ));
        let _ = fs::remove_file(&path);
        let cap = 2048u64;
        for i in 0..120 {
            let line = format!("{{\"seq\":{i},\"msg\":\"stream detailed metrics sample payload\"}}");
            append_bounded_log_line(&path, &line, cap).unwrap();
            let size = fs::metadata(&path).unwrap().len();
            assert!(size <= cap, "log size {size} exceeded cap {cap} at seq {i}");
        }
        let content = fs::read_to_string(&path).unwrap();
        assert!(content.contains("\"seq\":119"), "newest line must be kept");
        assert!(!content.contains("\"seq\":0"), "oldest line must be overwritten");
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn bounded_log_sanitizes_newlines_and_truncates_on_utf8_boundary() {
        let path = std::env::temp_dir().join(format!(
            "piulink-bounded-log-utf8-test-{}.jsonl",
            std::process::id()
        ));
        let _ = fs::remove_file(&path);
        let cap = 1024u64;

        // Embedded CR/LF must be flattened to spaces so one call writes exactly one line.
        append_bounded_log_line(&path, "first\r\nsecond\nthird", cap).unwrap();
        let single = fs::read_to_string(&path).unwrap();
        assert_eq!(single, "first  second third\n");

        // Oversized multi-byte UTF-8 input must truncate on a valid char boundary (byte 1023 splits a 3-byte char).
        let _ = fs::remove_file(&path);
        let oversized = format!("a{}", "中".repeat(500));
        append_bounded_log_line(&path, &oversized, cap).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert!(bytes.len() <= cap as usize);
        let text = String::from_utf8(bytes).expect("truncated log line must remain valid UTF-8");
        assert_eq!(text.lines().count(), 1);
        assert!(text.ends_with('\n'));
        let _ = fs::remove_file(&path);
    }
}
