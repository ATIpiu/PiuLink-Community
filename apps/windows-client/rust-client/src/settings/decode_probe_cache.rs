use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(crate) const DECODE_PROBE_SCHEMA_VERSION: u32 = 2;

const CACHE_VENDOR_DIR: &str = "ATIPiu Labs";
const CACHE_APP_DIR: &str = "PiuLink Client";
const CACHE_FILE_NAME: &str = "decode-probe-cache.json";

const BACKEND_D3D11VA: &str = "d3d11va";
const BACKEND_SOFTWARE: &str = "software";
const BACKEND_UNAVAILABLE: &str = "unavailable";

pub(crate) const DEFAULT_AUTO_DECODE_HINT: &str =
    "首次使用自动编码连接时自动测速并缓存最佳解码策略";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Deserialize)]
pub(crate) enum ProbeCodec {
    #[serde(rename = "h264")]
    H264,
    #[serde(rename = "hevc")]
    Hevc,
    #[serde(rename = "av1")]
    Av1,
}

impl ProbeCodec {
    pub(crate) fn display_name(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "HEVC",
            Self::Av1 => "AV1",
        }
    }

    fn preference_rank(self) -> u8 {
        match self {
            Self::H264 => 1,
            Self::Hevc => 2,
            Self::Av1 => 3,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Deserialize)]
pub(crate) enum ProbeResolution {
    #[serde(rename = "720p")]
    P720,
    #[serde(rename = "1080p")]
    P1080,
    #[serde(rename = "4K")]
    Uhd4k,
}

impl ProbeResolution {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::P720 => "720p",
            Self::P1080 => "1080p",
            Self::Uhd4k => "4K",
        }
    }

    fn preference_rank(self) -> u8 {
        match self {
            Self::P720 => 1,
            Self::P1080 => 2,
            Self::Uhd4k => 3,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(crate) struct CodecTierResult {
    pub gpu_name: String,
    pub driver_version: String,
    pub codec: ProbeCodec,
    pub resolution: ProbeResolution,
    pub target_fps: u16,
    pub backend: String,
    pub attempted_samples: usize,
    pub succeeded_samples: usize,
    pub median_decode_ms: Option<f64>,
    pub max_decode_ms: Option<f64>,
    pub unstable: bool,
    pub recommended: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(crate) struct DecodeProbeReport {
    pub schema_version: u32,
    pub app_version: String,
    pub gpu_name: String,
    pub driver_version: String,
    pub target_fps: u16,
    pub results: Vec<CodecTierResult>,
}

impl DecodeProbeReport {
    /// Picks the highest recommended tier matching `windows-player/src/decode_probe.rs`:
    /// 1. Resolution (`4K` > `1080p` > `720p`)
    /// 2. Codec (`AV1` > `HEVC` > `H.264`)
    /// 3. Backend (`d3d11va` > `software`)
    /// 4. Lower `median_decode_ms`
    pub(crate) fn recommended_tier(&self) -> Option<&CodecTierResult> {
        self.results
            .iter()
            .filter(|tier| {
                tier.recommended && !tier.unstable && tier.backend != BACKEND_UNAVAILABLE
            })
            .max_by(|a, b| {
                let backend_rank = |backend: &str| match backend {
                    BACKEND_D3D11VA => 2u8,
                    BACKEND_SOFTWARE => 1u8,
                    _ => 0u8,
                };
                let a_ms = a.median_decode_ms.unwrap_or(f64::INFINITY);
                let b_ms = b.median_decode_ms.unwrap_or(f64::INFINITY);
                a.resolution
                    .preference_rank()
                    .cmp(&b.resolution.preference_rank())
                    .then_with(|| a.codec.preference_rank().cmp(&b.codec.preference_rank()))
                    .then_with(|| backend_rank(&a.backend).cmp(&backend_rank(&b.backend)))
                    .then_with(|| b_ms.total_cmp(&a_ms))
            })
    }
}

/// Returns `%LOCALAPPDATA%\ATIPiu Labs\PiuLink Client\decode-probe-cache.json`.
pub(crate) fn default_cache_path() -> Option<PathBuf> {
    let local_app_data = std::env::var_os("LOCALAPPDATA")?;
    if local_app_data.is_empty() {
        return None;
    }
    Some(
        PathBuf::from(local_app_data)
            .join(CACHE_VENDOR_DIR)
            .join(CACHE_APP_DIR)
            .join(CACHE_FILE_NAME),
    )
}

pub(crate) fn parse_cached_report(raw: &str) -> Option<DecodeProbeReport> {
    let report: DecodeProbeReport = serde_json::from_str(raw).ok()?;
    if report.schema_version != DECODE_PROBE_SCHEMA_VERSION {
        return None;
    }
    Some(report)
}

pub(crate) fn load_cached_report_from(path: &Path) -> Option<DecodeProbeReport> {
    let raw = fs::read_to_string(path).ok()?;
    parse_cached_report(&raw)
}

pub(crate) fn load_cached_report() -> Option<DecodeProbeReport> {
    let path = default_cache_path()?;
    load_cached_report_from(&path)
}

pub(crate) fn format_auto_decode_hint(report: Option<&DecodeProbeReport>) -> String {
    let Some(report) = report else {
        return DEFAULT_AUTO_DECODE_HINT.to_owned();
    };
    let gpu = report.gpu_name.trim();
    let gpu_label = if gpu.is_empty() || gpu.eq_ignore_ascii_case("unknown") {
        "本机显卡"
    } else {
        gpu
    };
    if let Some(tier) = report.recommended_tier() {
        let backend_label = match tier.backend.as_str() {
            BACKEND_D3D11VA => "硬件解码",
            BACKEND_SOFTWARE => "软件解码",
            other => other,
        };
        let latency = tier
            .median_decode_ms
            .filter(|ms| ms.is_finite() && *ms >= 0.0)
            .map(|ms| format!(" · 中位 {ms:.1} ms"))
            .unwrap_or_default();
        format!(
            "自动解码已就绪（{gpu_label}）：推荐 {} {} @ {}fps（{backend_label}{latency}）",
            tier.codec.display_name(),
            tier.resolution.as_str(),
            tier.target_fps,
        )
    } else {
        format!("已检测显卡（{gpu_label}），未命中高速档位，连接时将回退兼容解码")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_path(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "piulink-client-decode-probe-cache-{label}-{}-{nanos}.json",
            std::process::id()
        ))
    }

    fn sample_cache_json() -> &'static str {
        r#"{
  "schema_version": 2,
  "app_version": "0.6.5",
  "gpu_name": "NVIDIA GeForce RTX 5090 D",
  "driver_version": "32.0.15.7216",
  "target_fps": 60,
  "results": [
    {
      "gpu_name": "NVIDIA GeForce RTX 5090 D",
      "driver_version": "32.0.15.7216",
      "codec": "h264",
      "resolution": "1080p",
      "target_fps": 60,
      "backend": "d3d11va",
      "attempted_samples": 7,
      "succeeded_samples": 7,
      "median_decode_ms": 0.4,
      "max_decode_ms": 0.7,
      "unstable": false,
      "recommended": true
    },
    {
      "gpu_name": "NVIDIA GeForce RTX 5090 D",
      "driver_version": "32.0.15.7216",
      "codec": "hevc",
      "resolution": "4K",
      "target_fps": 60,
      "backend": "d3d11va",
      "attempted_samples": 7,
      "succeeded_samples": 7,
      "median_decode_ms": 0.9,
      "max_decode_ms": 1.3,
      "unstable": false,
      "recommended": true
    },
    {
      "gpu_name": "NVIDIA GeForce RTX 5090 D",
      "driver_version": "32.0.15.7216",
      "codec": "av1",
      "resolution": "4K",
      "target_fps": 60,
      "backend": "d3d11va",
      "attempted_samples": 7,
      "succeeded_samples": 7,
      "median_decode_ms": 1.2,
      "max_decode_ms": 1.8,
      "unstable": false,
      "recommended": true
    }
  ]
}"#
    }

    #[test]
    fn parses_decode_probe_cache_and_selects_highest_recommended_tier() {
        let report = parse_cached_report(sample_cache_json()).expect("valid schema v2 cache");
        assert_eq!(report.schema_version, DECODE_PROBE_SCHEMA_VERSION);
        assert_eq!(report.gpu_name, "NVIDIA GeForce RTX 5090 D");
        assert_eq!(report.target_fps, 60);
        assert_eq!(report.results.len(), 3);

        let best = report.recommended_tier().expect("recommended tier");
        assert_eq!(best.codec, ProbeCodec::Av1);
        assert_eq!(best.resolution, ProbeResolution::Uhd4k);
        assert_eq!(best.backend, BACKEND_D3D11VA);

        let hint = format_auto_decode_hint(Some(&report));
        assert!(hint.contains("NVIDIA GeForce RTX 5090 D"));
        assert!(hint.contains("AV1"));
        assert!(hint.contains("4K"));
        assert!(hint.contains("60fps"));
        assert!(hint.contains("硬件解码"));
        assert!(hint.contains("1.2 ms"));
    }

    #[test]
    fn rejects_mismatched_schema_version_and_malformed_json() {
        let wrong_version = sample_cache_json().replace("\"schema_version\": 2", "\"schema_version\": 1");
        assert!(parse_cached_report(&wrong_version).is_none());
        assert!(parse_cached_report("{not valid json").is_none());
    }

    #[test]
    fn format_auto_decode_hint_handles_missing_cache_and_no_recommended_tier() {
        assert_eq!(format_auto_decode_hint(None), DEFAULT_AUTO_DECODE_HINT);

        let no_rec = r#"{
  "schema_version": 2,
  "app_version": "0.6.5",
  "gpu_name": "Intel HD Graphics 4000",
  "driver_version": "10.18.10.5161",
  "target_fps": 60,
  "results": [
    {
      "gpu_name": "Intel HD Graphics 4000",
      "driver_version": "10.18.10.5161",
      "codec": "h264",
      "resolution": "1080p",
      "target_fps": 60,
      "backend": "software",
      "attempted_samples": 7,
      "succeeded_samples": 7,
      "median_decode_ms": 22.5,
      "max_decode_ms": 29.0,
      "unstable": false,
      "recommended": false
    }
  ]
}"#;
        let report = parse_cached_report(no_rec).expect("valid report");
        assert!(report.recommended_tier().is_none());
        let hint = format_auto_decode_hint(Some(&report));
        assert!(hint.contains("Intel HD Graphics 4000"));
        assert!(hint.contains("回退兼容解码"));
    }

    #[test]
    fn load_cached_report_from_reads_disk_and_returns_none_when_missing() {
        let path = unique_temp_path("disk");
        assert!(load_cached_report_from(&path).is_none());

        fs::write(&path, sample_cache_json()).expect("write temp cache");
        let loaded = load_cached_report_from(&path).expect("load temp cache");
        assert_eq!(loaded.gpu_name, "NVIDIA GeForce RTX 5090 D");
        assert_eq!(
            loaded.recommended_tier().map(|t| (t.codec, t.resolution)),
            Some((ProbeCodec::Av1, ProbeResolution::Uhd4k))
        );

        let _ = fs::remove_file(&path);
    }
}
