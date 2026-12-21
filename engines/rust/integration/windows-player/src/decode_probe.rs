use crate::decode::{Codec, Decoder};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Instant,
};
use windows::{
    core::Interface,
    Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIAdapter, IDXGIDevice, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
    },
};

pub const DECODE_PROBE_SCHEMA_VERSION: u32 = 1;
pub const BUDGET_UTILIZATION_RATIO: f64 = 0.6;
pub const DEFAULT_PROBE_SAMPLES: usize = 7;

pub const BACKEND_D3D11VA: &str = "d3d11va";
pub const BACKEND_SOFTWARE: &str = "software";
pub const BACKEND_UNAVAILABLE: &str = "unavailable";

const CACHE_VENDOR_DIR: &str = "ATIPiu Labs";
const CACHE_APP_DIR: &str = "PiuLink Client";
const CACHE_FILE_NAME: &str = "decode-probe-cache.json";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub enum ProbeCodec {
    #[serde(rename = "h264")]
    H264,
    #[serde(rename = "hevc")]
    Hevc,
    #[serde(rename = "av1")]
    Av1,
}

impl ProbeCodec {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::Hevc => "hevc",
            Self::Av1 => "av1",
        }
    }

    /// Higher rank is preferred when choosing between codecs at the same resolution.
    pub fn preference_rank(self) -> u8 {
        match self {
            Self::H264 => 1,
            Self::Hevc => 2,
            Self::Av1 => 3,
        }
    }
}

impl From<Codec> for ProbeCodec {
    fn from(codec: Codec) -> Self {
        match codec {
            Codec::H264 => Self::H264,
            Codec::Hevc => Self::Hevc,
            Codec::Av1 => Self::Av1,
        }
    }
}

impl From<ProbeCodec> for Codec {
    fn from(codec: ProbeCodec) -> Self {
        match codec {
            ProbeCodec::H264 => Self::H264,
            ProbeCodec::Hevc => Self::Hevc,
            ProbeCodec::Av1 => Self::Av1,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub enum ProbeResolution {
    #[serde(rename = "720p")]
    P720,
    #[serde(rename = "1080p")]
    P1080,
    #[serde(rename = "4K")]
    Uhd4k,
}

impl ProbeResolution {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::P720 => "720p",
            Self::P1080 => "1080p",
            Self::Uhd4k => "4K",
        }
    }

    pub fn dimensions(self) -> (u32, u32) {
        match self {
            Self::P720 => (1280, 720),
            Self::P1080 => (1920, 1080),
            Self::Uhd4k => (3840, 2160),
        }
    }

    /// Higher rank is preferred when choosing between resolutions.
    pub fn preference_rank(self) -> u8 {
        match self {
            Self::P720 => 1,
            Self::P1080 => 2,
            Self::Uhd4k => 3,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GpuIdentity {
    pub gpu_name: String,
    pub driver_version: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CodecTierResult {
    pub gpu_name: String,
    pub driver_version: String,
    pub codec: ProbeCodec,
    pub resolution: ProbeResolution,
    pub target_fps: u16,
    /// One of `"d3d11va"`, `"software"`, or `"unavailable"`.
    pub backend: String,
    pub median_decode_ms: Option<f64>,
    pub recommended: bool,
}

impl CodecTierResult {
    pub fn new(
        gpu_name: impl Into<String>,
        driver_version: impl Into<String>,
        codec: ProbeCodec,
        resolution: ProbeResolution,
        target_fps: u16,
        backend: impl Into<String>,
        median_decode_ms: Option<f64>,
    ) -> Self {
        let backend = backend.into();
        let recommended = is_within_budget(median_decode_ms, target_fps)
            && backend != BACKEND_UNAVAILABLE;
        Self {
            gpu_name: gpu_name.into(),
            driver_version: driver_version.into(),
            codec,
            resolution,
            target_fps,
            backend,
            median_decode_ms,
            recommended,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecodeProbeReport {
    pub schema_version: u32,
    pub app_version: String,
    pub gpu_name: String,
    pub driver_version: String,
    pub target_fps: u16,
    pub results: Vec<CodecTierResult>,
}

impl DecodeProbeReport {
    pub fn new(
        app_version: impl Into<String>,
        gpu_name: impl Into<String>,
        driver_version: impl Into<String>,
        target_fps: u16,
        results: Vec<CodecTierResult>,
    ) -> Self {
        Self {
            schema_version: DECODE_PROBE_SCHEMA_VERSION,
            app_version: app_version.into(),
            gpu_name: gpu_name.into(),
            driver_version: driver_version.into(),
            target_fps,
            results,
        }
    }

    pub fn matches_context(
        &self,
        expected_app_version: &str,
        expected_gpu_name: &str,
        expected_driver_version: &str,
    ) -> bool {
        self.schema_version == DECODE_PROBE_SCHEMA_VERSION
            && self.app_version == expected_app_version
            && self.gpu_name == expected_gpu_name
            && self.driver_version == expected_driver_version
    }

    pub fn recommended_tier(&self) -> Option<&CodecTierResult> {
        recommended_tier(&self.results, self.target_fps)
    }
}

pub fn frame_budget_ms(target_fps: u16) -> f64 {
    1000.0 / f64::from(target_fps.max(1))
}

pub fn recommended_budget_ms(target_fps: u16) -> f64 {
    frame_budget_ms(target_fps) * BUDGET_UTILIZATION_RATIO
}

pub fn is_within_budget(median_decode_ms: Option<f64>, target_fps: u16) -> bool {
    let Some(ms) = median_decode_ms else {
        return false;
    };
    ms.is_finite() && ms >= 0.0 && ms <= recommended_budget_ms(target_fps)
}

/// Picks the highest tier meeting `median_decode_ms <= frame_budget_ms * 0.6`.
/// Preference order:
/// 1. Resolution: `4K` -> `1080p` -> `720p`
/// 2. Codec: `AV1` -> `HEVC` -> `H.264`
/// 3. Backend: `d3d11va` over `software`
/// 4. Lower `median_decode_ms`
pub fn recommended_tier(
    results: &[CodecTierResult],
    target_fps: u16,
) -> Option<&CodecTierResult> {
    results
        .iter()
        .filter(|tier| {
            tier.backend != BACKEND_UNAVAILABLE && is_within_budget(tier.median_decode_ms, target_fps)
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

/// Returns `%LOCALAPPDATA%\ATIPiu Labs\PiuLink Client\decode-probe-cache.json`.
pub fn default_cache_path() -> Option<PathBuf> {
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

pub fn load_cached_report(
    expected_app_version: &str,
    expected_gpu_name: &str,
    expected_driver_version: &str,
) -> Option<DecodeProbeReport> {
    let path = default_cache_path()?;
    load_cached_report_from(
        &path,
        expected_app_version,
        expected_gpu_name,
        expected_driver_version,
    )
}

pub fn load_cached_report_from(
    path: &Path,
    expected_app_version: &str,
    expected_gpu_name: &str,
    expected_driver_version: &str,
) -> Option<DecodeProbeReport> {
    let raw = fs::read_to_string(path).ok()?;
    let report: DecodeProbeReport = serde_json::from_str(&raw).ok()?;
    if !report.matches_context(
        expected_app_version,
        expected_gpu_name,
        expected_driver_version,
    ) {
        return None;
    }
    Some(report)
}

pub fn save_report(report: &DecodeProbeReport) -> io::Result<()> {
    let path = default_cache_path().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "LOCALAPPDATA is not set for decode probe cache",
        )
    })?;
    save_report_to(&path, report)
}

pub fn save_report_to(path: &Path, report: &DecodeProbeReport) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_vec_pretty(report)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let tmp_path = path.with_extension("json.tmp");
    fs::write(&tmp_path, json)?;
    fs::rename(&tmp_path, path)
}

/// Computes the median of finite non-negative millisecond samples.
pub fn median_ms(mut values: Vec<f64>) -> Option<f64> {
    values.retain(|v| v.is_finite() && *v >= 0.0);
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        Some(values[mid])
    } else {
        Some((values[mid - 1] + values[mid]) * 0.5)
    }
}

/// Runs warmup frame `0` (excluded from timing), then measures `samples` runs
/// (`1..=samples`) and returns the median decode duration in milliseconds.
///
/// Returns `None` if `samples == 0`, warmup frame `0` returns `false`, or no
/// measured run succeeds.
pub fn measure_decode_median_ms<F>(samples: usize, mut decode_fn: F) -> Option<f64>
where
    F: FnMut(usize) -> bool,
{
    if samples == 0 {
        return None;
    }
    // Skip cold warmup frame 0 (shader/decoder pipeline init latency).
    if !decode_fn(0) {
        return None;
    }
    let mut durations_ms = Vec::with_capacity(samples);
    for frame_index in 1..=samples {
        let start = Instant::now();
        if decode_fn(frame_index) {
            durations_ms.push(start.elapsed().as_secs_f64() * 1000.0);
        }
    }
    median_ms(durations_ms)
}

/// Probes whether the current system can open a hardware (`"d3d11va"`), software
/// (`"software"`), or no (`"unavailable"`) Media Foundation decoder for the tier.
pub fn probe_hardware_support(codec: Codec, width: u32, height: u32, fps: u16) -> &'static str {
    if Decoder::supports_hardware(codec, width, height, fps) {
        BACKEND_D3D11VA
    } else if Decoder::open_software(codec, width, height, fps).is_ok() {
        BACKEND_SOFTWARE
    } else {
        BACKEND_UNAVAILABLE
    }
}

/// Detects the primary non-software DXGI adapter name and UMD driver version.
pub fn detect_primary_gpu() -> GpuIdentity {
    unsafe {
        if let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() {
            let mut index = 0;
            while let Ok(adapter1) = factory.EnumAdapters1(index) {
                index += 1;
                let Ok(desc) = adapter1.GetDesc1() else {
                    continue;
                };
                if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                    continue;
                }
                let end = desc
                    .Description
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(desc.Description.len());
                let gpu_name = String::from_utf16_lossy(&desc.Description[..end])
                    .trim()
                    .to_string();
                let driver_version = adapter1
                    .cast::<IDXGIAdapter>()
                    .ok()
                    .and_then(|adapter| adapter.CheckInterfaceSupport(&IDXGIDevice::IID).ok())
                    .map(|raw| {
                        let v = raw as u64;
                        format!(
                            "{}.{}.{}.{}",
                            (v >> 48) & 0xffff,
                            (v >> 32) & 0xffff,
                            (v >> 16) & 0xffff,
                            v & 0xffff,
                        )
                    })
                    .unwrap_or_else(|| "unknown".to_string());
                return GpuIdentity {
                    gpu_name: if gpu_name.is_empty() {
                        "unknown".to_string()
                    } else {
                        gpu_name
                    },
                    driver_version,
                };
            }
        }
    }
    GpuIdentity {
        gpu_name: "unknown".to_string(),
        driver_version: "unknown".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn unique_temp_cache_path(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir()
            .join(format!(
                "piulink-decode-probe-test-{label}-{}-{nanos}",
                std::process::id()
            ))
            .join(CACHE_FILE_NAME)
    }

    #[test]
    fn recommended_tier_dg_style_selects_720p_h264() {
        // 60 fps => 16.67 ms budget => 10.0 ms recommended threshold (0.6x)
        let results = vec![
            CodecTierResult::new(
                "NVIDIA Quadro K1000M",
                "309.08",
                ProbeCodec::H264,
                ProbeResolution::Uhd4k,
                60,
                BACKEND_SOFTWARE,
                Some(38.0),
            ),
            CodecTierResult::new(
                "NVIDIA Quadro K1000M",
                "309.08",
                ProbeCodec::H264,
                ProbeResolution::P1080,
                60,
                BACKEND_SOFTWARE,
                Some(38.0),
            ),
            CodecTierResult::new(
                "NVIDIA Quadro K1000M",
                "309.08",
                ProbeCodec::H264,
                ProbeResolution::P720,
                60,
                BACKEND_D3D11VA,
                Some(8.0),
            ),
        ];

        assert!(!results[0].recommended);
        assert!(!results[1].recommended);
        assert!(results[2].recommended);

        let chosen = recommended_tier(&results, 60).expect("should select 720p H.264");
        assert_eq!(chosen.resolution, ProbeResolution::P720);
        assert_eq!(chosen.codec, ProbeCodec::H264);
        assert_eq!(chosen.backend, BACKEND_D3D11VA);
    }

    #[test]
    fn recommended_tier_prefers_resolution_then_codec_then_backend() {
        let results = vec![
            CodecTierResult::new(
                "GPU",
                "1.0",
                ProbeCodec::Av1,
                ProbeResolution::P720,
                60,
                BACKEND_D3D11VA,
                Some(2.0),
            ),
            CodecTierResult::new(
                "GPU",
                "1.0",
                ProbeCodec::H264,
                ProbeResolution::P1080,
                60,
                BACKEND_SOFTWARE,
                Some(8.0),
            ),
            CodecTierResult::new(
                "GPU",
                "1.0",
                ProbeCodec::Hevc,
                ProbeResolution::P1080,
                60,
                BACKEND_D3D11VA,
                Some(7.0),
            ),
            CodecTierResult::new(
                "GPU",
                "1.0",
                ProbeCodec::Av1,
                ProbeResolution::P1080,
                60,
                BACKEND_UNAVAILABLE,
                Some(1.0),
            ),
        ];

        let chosen = recommended_tier(&results, 60).expect("should pick 1080p HEVC");
        assert_eq!(chosen.resolution, ProbeResolution::P1080);
        assert_eq!(chosen.codec, ProbeCodec::Hevc);
    }

    #[test]
    fn recommended_tier_enforces_exact_budget_threshold() {
        // 60 fps => recommended_budget_ms = 10.0 ms
        let exact = CodecTierResult::new(
            "GPU",
            "1.0",
            ProbeCodec::H264,
            ProbeResolution::P720,
            60,
            BACKEND_D3D11VA,
            Some(10.0),
        );
        let slightly_over = CodecTierResult::new(
            "GPU",
            "1.0",
            ProbeCodec::H264,
            ProbeResolution::P1080,
            60,
            BACKEND_D3D11VA,
            Some(10.1),
        );
        assert!(exact.recommended);
        assert!(!slightly_over.recommended);
        assert_eq!(
            recommended_tier(&[slightly_over, exact.clone()], 60),
            Some(&exact)
        );
    }

    #[test]
    fn median_ms_handles_odd_even_empty_and_invalid_values() {
        assert_eq!(median_ms(vec![]), None);
        assert_eq!(median_ms(vec![f64::NAN, -1.0, f64::INFINITY]), None);
        assert_eq!(median_ms(vec![9.0, 2.0, 5.0]), Some(5.0));
        assert_eq!(median_ms(vec![10.0, 2.0, 6.0, 4.0]), Some(5.0));
    }

    #[test]
    fn measure_decode_median_skips_cold_warmup_frame_0() {
        let mut seen = Vec::new();
        let measured = measure_decode_median_ms(5, |idx| {
            seen.push(idx);
            if idx == 0 {
                // Slow cold init frame that must NOT affect the median.
                std::thread::sleep(Duration::from_millis(25));
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
            true
        })
        .expect("median should be recorded");

        assert_eq!(seen, vec![0, 1, 2, 3, 4, 5]);
        assert!(
            measured < 20.0,
            "expected warmup frame 0 to be skipped, got median {measured:.2}ms"
        );
    }

    #[test]
    fn measure_decode_median_returns_none_on_zero_samples_or_warmup_failure() {
        assert_eq!(measure_decode_median_ms(0, |_| true), None);
        assert_eq!(measure_decode_median_ms(3, |idx| idx != 0), None);
        assert_eq!(measure_decode_median_ms(3, |idx| idx == 0), None);
    }

    #[test]
    fn cache_roundtrip_and_invalidation() {
        let path = unique_temp_cache_path("roundtrip");
        let report = DecodeProbeReport::new(
            "0.6.5",
            "NVIDIA Quadro K1000M",
            "309.08",
            60,
            vec![CodecTierResult::new(
                "NVIDIA Quadro K1000M",
                "309.08",
                ProbeCodec::H264,
                ProbeResolution::P720,
                60,
                BACKEND_D3D11VA,
                Some(8.0),
            )],
        );

        save_report_to(&path, &report).expect("save cache");

        let loaded = load_cached_report_from(&path, "0.6.5", "NVIDIA Quadro K1000M", "309.08")
            .expect("load matching cache");
        assert_eq!(loaded, report);

        assert!(load_cached_report_from(&path, "0.6.6", "NVIDIA Quadro K1000M", "309.08").is_none());
        assert!(load_cached_report_from(&path, "0.6.5", "RTX 5090 D", "309.08").is_none());
        assert!(load_cached_report_from(&path, "0.6.5", "NVIDIA Quadro K1000M", "572.16").is_none());

        fs::write(&path, "{not valid json").expect("write corrupt json");
        assert!(load_cached_report_from(&path, "0.6.5", "NVIDIA Quadro K1000M", "309.08").is_none());

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
