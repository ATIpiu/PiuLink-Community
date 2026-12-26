use crate::decode::{Codec, Decoder, P010Decoder};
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

pub const DECODE_PROBE_SCHEMA_VERSION: u32 = 2;
pub const BUDGET_UTILIZATION_RATIO: f64 = 0.6;
pub const DEFAULT_PROBE_SAMPLES: usize = 7;
pub const MIN_RECOMMENDED_SAMPLES: usize = 3;
pub const MIN_RECOMMENDED_SUCCESS_RATE: f64 = 0.85;

pub const BACKEND_D3D11VA: &str = "d3d11va";
pub const BACKEND_SOFTWARE: &str = "software";
pub const BACKEND_UNAVAILABLE: &str = "unavailable";

const CACHE_VENDOR_DIR: &str = "ATIPiu Labs";
const CACHE_APP_DIR: &str = "PiuLink Client";
const CACHE_FILE_NAME: &str = "decode-probe-cache.json";

const PROBE_UNIT_H264: &[u8] = include_bytes!("../test-data/white-640x360.h264");
const PROBE_UNIT_HEVC: &[u8] = include_bytes!("../test-data/white-pq-640x360.hevc");
const PROBE_UNIT_AV1: &[u8] = include_bytes!("../test-data/white-pq-640x360.obu");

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

    pub fn from_dimensions(width: u32, height: u32) -> Self {
        if width >= 3840 || height >= 2160 {
            Self::Uhd4k
        } else if width >= 1920 || height >= 1080 {
            Self::P1080
        } else {
            Self::P720
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GpuIdentity {
    pub gpu_name: String,
    pub driver_version: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecodeProbeSampleStats {
    pub attempted_samples: usize,
    pub succeeded_samples: usize,
    pub median_decode_ms: Option<f64>,
    pub max_decode_ms: Option<f64>,
}

impl DecodeProbeSampleStats {
    pub fn success_rate(&self) -> f64 {
        if self.attempted_samples == 0 {
            0.0
        } else {
            self.succeeded_samples as f64 / self.attempted_samples as f64
        }
    }

    pub fn is_stable(&self) -> bool {
        is_reliable_sample_set(self.attempted_samples, self.succeeded_samples)
    }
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
    pub attempted_samples: usize,
    pub succeeded_samples: usize,
    pub median_decode_ms: Option<f64>,
    pub max_decode_ms: Option<f64>,
    pub unstable: bool,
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
        let succeeded_samples = if median_decode_ms.is_some() {
            DEFAULT_PROBE_SAMPLES
        } else {
            0
        };
        let stats = DecodeProbeSampleStats {
            attempted_samples: DEFAULT_PROBE_SAMPLES,
            succeeded_samples,
            median_decode_ms,
            max_decode_ms: median_decode_ms,
        };
        Self::from_samples(
            gpu_name,
            driver_version,
            codec,
            resolution,
            target_fps,
            backend,
            &stats,
        )
    }

    pub fn from_samples(
        gpu_name: impl Into<String>,
        driver_version: impl Into<String>,
        codec: ProbeCodec,
        resolution: ProbeResolution,
        target_fps: u16,
        backend: impl Into<String>,
        stats: &DecodeProbeSampleStats,
    ) -> Self {
        let backend = backend.into();
        let unstable = stats.succeeded_samples > 0 && !stats.is_stable();
        let mut result = Self {
            gpu_name: gpu_name.into(),
            driver_version: driver_version.into(),
            codec,
            resolution,
            target_fps,
            backend,
            attempted_samples: stats.attempted_samples,
            succeeded_samples: stats.succeeded_samples,
            median_decode_ms: stats.median_decode_ms,
            max_decode_ms: stats.max_decode_ms,
            unstable,
            recommended: false,
        };
        result.recommended = is_tier_recommended(&result, target_fps);
        result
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

pub fn is_reliable_sample_set(attempted_samples: usize, succeeded_samples: usize) -> bool {
    if attempted_samples < MIN_RECOMMENDED_SAMPLES || succeeded_samples < MIN_RECOMMENDED_SAMPLES {
        return false;
    }
    if succeeded_samples > attempted_samples {
        return false;
    }
    (succeeded_samples as f64 / attempted_samples as f64) >= MIN_RECOMMENDED_SUCCESS_RATE
}

pub fn is_tail_within_budget(max_decode_ms: Option<f64>, target_fps: u16) -> bool {
    match max_decode_ms {
        None => true,
        Some(ms) => ms.is_finite() && ms >= 0.0 && ms <= frame_budget_ms(target_fps),
    }
}

pub fn is_tier_recommended(tier: &CodecTierResult, target_fps: u16) -> bool {
    tier.backend != BACKEND_UNAVAILABLE
        && is_reliable_sample_set(tier.attempted_samples, tier.succeeded_samples)
        && is_within_budget(tier.median_decode_ms, target_fps)
        && is_tail_within_budget(tier.max_decode_ms, target_fps)
}

/// Picks the highest reliable tier meeting `median_decode_ms <= frame_budget_ms * 0.6`
/// and `max_decode_ms <= frame_budget_ms`.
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
        .filter(|tier| is_tier_recommended(tier, target_fps))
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
/// (`1..=samples`) and returns sample reliability counts plus median and tail
/// (max) decode latency in milliseconds.
pub fn measure_decode_samples<F>(samples: usize, mut decode_fn: F) -> DecodeProbeSampleStats
where
    F: FnMut(usize) -> bool,
{
    if samples == 0 {
        return DecodeProbeSampleStats {
            attempted_samples: 0,
            succeeded_samples: 0,
            median_decode_ms: None,
            max_decode_ms: None,
        };
    }
    // Skip cold warmup frame 0 (shader/decoder pipeline init latency).
    if !decode_fn(0) {
        return DecodeProbeSampleStats {
            attempted_samples: samples,
            succeeded_samples: 0,
            median_decode_ms: None,
            max_decode_ms: None,
        };
    }
    let mut durations_ms = Vec::with_capacity(samples);
    for frame_index in 1..=samples {
        let start = Instant::now();
        if decode_fn(frame_index) {
            durations_ms.push(start.elapsed().as_secs_f64() * 1000.0);
        }
    }
    let succeeded_samples = durations_ms.len();
    let max_decode_ms = durations_ms
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .max_by(f64::total_cmp);
    let median_decode_ms = median_ms(durations_ms);
    DecodeProbeSampleStats {
        attempted_samples: samples,
        succeeded_samples,
        median_decode_ms,
        max_decode_ms,
    }
}

/// Runs warmup frame `0` (excluded from timing), then measures `samples` runs
/// (`1..=samples`) and returns the median decode duration in milliseconds only
/// when the measured sample set meets the reliability threshold.
///
/// Returns `None` if `samples == 0`, warmup frame `0` returns `false`, or the
/// success rate / sample count is below the reliability threshold.
pub fn measure_decode_median_ms<F>(samples: usize, decode_fn: F) -> Option<f64>
where
    F: FnMut(usize) -> bool,
{
    let stats = measure_decode_samples(samples, decode_fn);
    if !stats.is_stable() {
        return None;
    }
    stats.median_decode_ms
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

/// Benchmarks actual decode latency for a single `(codec, resolution, target_fps)`
/// tier by opening a real Media Foundation decoder (D3D11VA preferred, software
/// fallback) and decoding embedded Annex-B / OBU keyframes.
pub fn benchmark_codec_tier(
    gpu: &GpuIdentity,
    codec: ProbeCodec,
    resolution: ProbeResolution,
    target_fps: u16,
) -> CodecTierResult {
    let (width, height) = resolution.dimensions();
    let fps = target_fps.max(1);
    let frame_step_100ns = (10_000_000i64 / i64::from(fps)).max(1);
    let unavailable = || {
        let stats = DecodeProbeSampleStats {
            attempted_samples: DEFAULT_PROBE_SAMPLES,
            succeeded_samples: 0,
            median_decode_ms: None,
            max_decode_ms: None,
        };
        CodecTierResult::from_samples(
            &gpu.gpu_name,
            &gpu.driver_version,
            codec,
            resolution,
            fps,
            BACKEND_UNAVAILABLE,
            &stats,
        )
    };

    match codec {
        ProbeCodec::H264 => {
            let Ok(mut decoder) = Decoder::open(Codec::H264, width, height, fps) else {
                return unavailable();
            };
            let backend = decoder.backend_name();
            if decoder.uses_d3d11() {
                decoder.set_zero_copy(true);
            }
            let stats = measure_decode_samples(DEFAULT_PROBE_SAMPLES, |idx| {
                let ts = (idx as i64) * frame_step_100ns;
                let mut ok = decoder
                    .push(PROBE_UNIT_H264, ts)
                    .is_ok_and(|frames| !frames.is_empty());
                if idx == 0 && !ok {
                    ok = decoder
                        .push(PROBE_UNIT_H264, ts + (frame_step_100ns / 2).max(1))
                        .is_ok_and(|frames| !frames.is_empty());
                }
                ok
            });
            CodecTierResult::from_samples(
                &gpu.gpu_name,
                &gpu.driver_version,
                codec,
                resolution,
                fps,
                backend,
                &stats,
            )
        }
        ProbeCodec::Hevc | ProbeCodec::Av1 => {
            let unit = match codec {
                ProbeCodec::Hevc => PROBE_UNIT_HEVC,
                ProbeCodec::Av1 => PROBE_UNIT_AV1,
                ProbeCodec::H264 => unreachable!(),
            };
            let Ok(mut decoder) = P010Decoder::open(Codec::from(codec), width, height, fps) else {
                return unavailable();
            };
            let backend = decoder.backend_name();
            if decoder.uses_d3d11() {
                decoder.set_zero_copy(true);
            }
            let stats = measure_decode_samples(DEFAULT_PROBE_SAMPLES, |idx| {
                let ts = (idx as i64) * frame_step_100ns;
                let mut ok = decoder
                    .push(unit, ts)
                    .is_ok_and(|frames| !frames.is_empty());
                if idx == 0 && !ok {
                    ok = decoder
                        .push(unit, ts + (frame_step_100ns / 2).max(1))
                        .is_ok_and(|frames| !frames.is_empty());
                }
                ok
            });
            CodecTierResult::from_samples(
                &gpu.gpu_name,
                &gpu.driver_version,
                codec,
                resolution,
                fps,
                backend,
                &stats,
            )
        }
    }
}

/// Runs real decode benchmarks across H.264, HEVC, and AV1 for the given GPU and tier.
pub fn run_decode_probe_for_gpu(
    app_version: &str,
    gpu: &GpuIdentity,
    resolution: ProbeResolution,
    target_fps: u16,
) -> DecodeProbeReport {
    let fps = target_fps.max(1);
    let results = [ProbeCodec::H264, ProbeCodec::Hevc, ProbeCodec::Av1]
        .into_iter()
        .map(|codec| benchmark_codec_tier(gpu, codec, resolution, fps))
        .collect();
    DecodeProbeReport::new(
        app_version,
        &gpu.gpu_name,
        &gpu.driver_version,
        fps,
        results,
    )
}

/// Runs real decode benchmarks on the primary GPU for the target stream dimensions and FPS.
pub fn run_decode_probe(
    app_version: &str,
    width: u32,
    height: u32,
    target_fps: u16,
) -> DecodeProbeReport {
    let gpu = detect_primary_gpu();
    let resolution = ProbeResolution::from_dimensions(width, height);
    run_decode_probe_for_gpu(app_version, &gpu, resolution, target_fps)
}

/// Loads a cached `DecodeProbeReport` from `path` if it matches `(app_version, gpu, driver)`
/// and covers the requested resolution tier; otherwise runs the supplied benchmark probe
/// function and persists the updated cache best-effort.
pub fn load_or_run_decode_probe_with<F>(
    path: Option<&Path>,
    app_version: &str,
    gpu: &GpuIdentity,
    width: u32,
    height: u32,
    target_fps: u16,
    mut run_probe_tier: F,
) -> DecodeProbeReport
where
    F: FnMut(&GpuIdentity, ProbeResolution, u16) -> Vec<CodecTierResult>,
{
    let target_res = ProbeResolution::from_dimensions(width, height);
    let fps = target_fps.max(1);
    if let Some(cache_path) = path {
        if let Some(mut cached) =
            load_cached_report_from(cache_path, app_version, &gpu.gpu_name, &gpu.driver_version)
        {
            if cached.results.iter().any(|r| r.resolution == target_res) {
                return cached;
            }
            cached
                .results
                .extend(run_probe_tier(gpu, target_res, fps));
            cached.target_fps = fps;
            let _ = save_report_to(cache_path, &cached);
            return cached;
        }
    }
    let results = run_probe_tier(gpu, target_res, fps);
    let report = DecodeProbeReport::new(
        app_version,
        &gpu.gpu_name,
        &gpu.driver_version,
        fps,
        results,
    );
    if let Some(cache_path) = path {
        let _ = save_report_to(cache_path, &report);
    }
    report
}

/// Loads `%LOCALAPPDATA%\ATIPiu Labs\PiuLink Client\decode-probe-cache.json` on cache hit
/// (<1ms), or runs real decode benchmarks and persists the cache on miss / GPU / driver /
/// app-version change.
pub fn load_or_run_decode_probe(
    app_version: &str,
    width: u32,
    height: u32,
    target_fps: u16,
) -> DecodeProbeReport {
    let gpu = detect_primary_gpu();
    let cache_path = default_cache_path();
    load_or_run_decode_probe_with(
        cache_path.as_deref(),
        app_version,
        &gpu,
        width,
        height,
        target_fps,
        |gpu, resolution, fps| {
            [ProbeCodec::H264, ProbeCodec::Hevc, ProbeCodec::Av1]
                .into_iter()
                .map(|codec| benchmark_codec_tier(gpu, codec, resolution, fps))
                .collect()
        },
    )
}

/// Returns whether the host's `ServerCodecModeSupport` bitmask supports `codec`
/// for the requested SDR/HDR mode.
pub fn host_supports_codec(
    codec: ProbeCodec,
    server_codec_modes: Option<u32>,
    hdr: bool,
) -> bool {
    match (codec, hdr) {
        (ProbeCodec::H264, true) => false,
        (ProbeCodec::H264, false) => server_codec_modes.map_or(true, |modes| modes & 0x0001 != 0),
        (ProbeCodec::Hevc, false) => server_codec_modes.is_some_and(|modes| modes & 0x0100 != 0),
        (ProbeCodec::Hevc, true) => server_codec_modes.map_or(true, |modes| modes & 0x0200 != 0),
        (ProbeCodec::Av1, false) => server_codec_modes.is_some_and(|modes| modes & 0x010000 != 0),
        (ProbeCodec::Av1, true) => server_codec_modes.is_some_and(|modes| modes & 0x020000 != 0),
    }
}

/// Selects the optimal codec from a measured `DecodeProbeReport` intersected with
/// the host's `ServerCodecModeSupport` bitmask.
pub fn recommended_codec_for_host(
    report: &DecodeProbeReport,
    server_codec_modes: Option<u32>,
    hdr: bool,
    width: u32,
    height: u32,
    target_fps: u16,
) -> Option<Codec> {
    let target_res = ProbeResolution::from_dimensions(width, height);
    let matching_res: Vec<CodecTierResult> = report
        .results
        .iter()
        .filter(|tier| {
            tier.resolution == target_res
                && host_supports_codec(tier.codec, server_codec_modes, hdr)
        })
        .cloned()
        .collect();
    if let Some(best) = recommended_tier(&matching_res, target_fps) {
        return Some(Codec::from(best.codec));
    }
    let compatible: Vec<CodecTierResult> = report
        .results
        .iter()
        .filter(|tier| host_supports_codec(tier.codec, server_codec_modes, hdr))
        .cloned()
        .collect();
    recommended_tier(&compatible, target_fps).map(|best| Codec::from(best.codec))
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
    fn unstable_tier_with_one_of_seven_success_is_not_recommended() {
        // 60 fps => 10.0 ms recommended median budget, 16.67 ms frame budget.
        let flaky_4k = CodecTierResult::from_samples(
            "GPU",
            "1.0",
            ProbeCodec::Av1,
            ProbeResolution::Uhd4k,
            60,
            BACKEND_D3D11VA,
            &DecodeProbeSampleStats {
                attempted_samples: 7,
                succeeded_samples: 1,
                median_decode_ms: Some(8.0),
                max_decode_ms: Some(8.0),
            },
        );
        let stable_1080p = CodecTierResult::from_samples(
            "GPU",
            "1.0",
            ProbeCodec::Hevc,
            ProbeResolution::P1080,
            60,
            BACKEND_D3D11VA,
            &DecodeProbeSampleStats {
                attempted_samples: 7,
                succeeded_samples: 7,
                median_decode_ms: Some(8.0),
                max_decode_ms: Some(9.5),
            },
        );

        assert!(flaky_4k.unstable);
        assert!(!flaky_4k.recommended);
        assert!(!stable_1080p.unstable);
        assert!(stable_1080p.recommended);
        assert_eq!(
            recommended_tier(&[flaky_4k, stable_1080p.clone()], 60),
            Some(&stable_1080p)
        );
    }

    #[test]
    fn measure_decode_samples_rejects_partial_failure_in_median_wrapper() {
        let stats = measure_decode_samples(7, |idx| idx == 0 || idx == 3);
        assert_eq!(stats.attempted_samples, 7);
        assert_eq!(stats.succeeded_samples, 1);
        assert!(stats.median_decode_ms.is_some());
        assert!(stats.max_decode_ms.is_some());
        assert!(!stats.is_stable());

        assert_eq!(measure_decode_median_ms(7, |idx| idx == 0 || idx == 3), None);
    }

    #[test]
    fn tail_latency_spike_above_frame_budget_blocks_recommendation() {
        let spiky = CodecTierResult::from_samples(
            "GPU",
            "1.0",
            ProbeCodec::Hevc,
            ProbeResolution::Uhd4k,
            60,
            BACKEND_D3D11VA,
            &DecodeProbeSampleStats {
                attempted_samples: 7,
                succeeded_samples: 7,
                median_decode_ms: Some(8.0),
                max_decode_ms: Some(25.0),
            },
        );
        assert!(!spiky.unstable);
        assert!(!spiky.recommended);
        assert_eq!(recommended_tier(&[spiky], 60), None);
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

    #[test]
    fn load_or_run_uses_cached_report_and_reruns_on_context_change() {
        let path = unique_temp_cache_path("load_or_run");
        let gpu_a = GpuIdentity {
            gpu_name: "RTX 5090 D".into(),
            driver_version: "572.16".into(),
        };
        let mut probe_calls = 0usize;

        let first = load_or_run_decode_probe_with(
            Some(&path),
            "0.7.0",
            &gpu_a,
            1920,
            1080,
            60,
            |gpu, res, fps| {
                probe_calls += 1;
                vec![
                    CodecTierResult::new(
                        &gpu.gpu_name,
                        &gpu.driver_version,
                        ProbeCodec::Av1,
                        res,
                        fps,
                        BACKEND_D3D11VA,
                        Some(0.4),
                    ),
                    CodecTierResult::new(
                        &gpu.gpu_name,
                        &gpu.driver_version,
                        ProbeCodec::Hevc,
                        res,
                        fps,
                        BACKEND_D3D11VA,
                        Some(0.3),
                    ),
                ]
            },
        );
        assert_eq!(probe_calls, 1);
        assert_eq!(
            recommended_codec_for_host(&first, Some(0x010301), false, 1920, 1080, 60),
            Some(Codec::Av1)
        );

        // Second call with identical context hits cache without re-running probe.
        let second = load_or_run_decode_probe_with(
            Some(&path),
            "0.7.0",
            &gpu_a,
            1920,
            1080,
            60,
            |_gpu, _res, _fps| {
                probe_calls += 1;
                Vec::new()
            },
        );
        assert_eq!(probe_calls, 1);
        assert_eq!(second, first);

        // Driver update invalidates cache and triggers a fresh benchmark run.
        let gpu_a_new_driver = GpuIdentity {
            gpu_name: "RTX 5090 D".into(),
            driver_version: "576.02".into(),
        };
        let third = load_or_run_decode_probe_with(
            Some(&path),
            "0.7.0",
            &gpu_a_new_driver,
            1920,
            1080,
            60,
            |gpu, res, fps| {
                probe_calls += 1;
                vec![CodecTierResult::new(
                    &gpu.gpu_name,
                    &gpu.driver_version,
                    ProbeCodec::Hevc,
                    res,
                    fps,
                    BACKEND_D3D11VA,
                    Some(0.5),
                )]
            },
        );
        assert_eq!(probe_calls, 2);
        assert_eq!(third.driver_version, "576.02");
        assert_eq!(
            recommended_codec_for_host(&third, Some(0x010301), false, 1920, 1080, 60),
            Some(Codec::Hevc)
        );

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn benchmark_codec_tier_measures_real_h264_decode() {
        let gpu = detect_primary_gpu();
        let tier = benchmark_codec_tier(&gpu, ProbeCodec::H264, ProbeResolution::P720, 60);
        assert_ne!(tier.backend, BACKEND_UNAVAILABLE);
        assert_eq!(tier.attempted_samples, DEFAULT_PROBE_SAMPLES);
        assert!(
            tier.succeeded_samples >= MIN_RECOMMENDED_SAMPLES,
            "expected reliable H.264 decode samples, got {tier:?}"
        );
        assert!(tier.median_decode_ms.is_some());
    }
}
