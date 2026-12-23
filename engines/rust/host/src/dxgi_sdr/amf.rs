#![allow(non_camel_case_types, non_snake_case, dead_code)]

use super::nvenc::Settings;
use anyhow::{bail, ensure, Context, Result};
use piulink_stream_rate::RateChange;
use std::{
    ffi::c_void,
    ptr::null_mut,
    slice,
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::{s, w, Interface},
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        Graphics::{
            Direct3D11::{ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D},
            Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_FORMAT_P010},
        },
        System::LibraryLoader::{
            GetProcAddress, LoadLibraryExW, LoadLibraryW, LOAD_LIBRARY_SEARCH_SYSTEM32,
        },
    },
};

type AmfResult = i32;
const AMF_OK: AmfResult = 0;
const AMF_REPEAT: AmfResult = 24;
const AMF_INPUT_FULL: AmfResult = 25;

const AMF_DX11_0: i32 = 110;
const AMF_SURFACE_NV12: i32 = 1;
const AMF_SURFACE_P010: i32 = 10;
const AMF_COLOR_BIT_DEPTH_10: i64 = 10;
const AMF_QUERY_TIMEOUT_MS: i64 = 50;

const AMF_H264_PROFILE_HIGH: i64 = 100;
const AMF_H264_PROFILE_CONSTRAINED_BASELINE: i64 = 256;
const AMF_HEVC_PROFILE_MAIN: i64 = 1;
const AMF_HEVC_PROFILE_MAIN_10: i64 = 2;
const AMF_HEVC_LEVEL_5_1: i64 = 153;
const AMF_HEVC_LEVEL_5_2: i64 = 156;
const AMF_AV1_PROFILE_MAIN: i64 = 0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tuning {
    pub usage: String,
    pub quality: String,
    pub rate: String,
    pub coder: String,
    pub preanalysis: bool,
    pub vbaq: bool,
    pub enforce_hrd: bool,
    pub max_au_size: Option<i32>,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            // 1:1 with LizardByte/Sunshine config.cpp defaults.
            usage: "ultralowlatency".to_owned(),
            quality: "balanced".to_owned(),
            rate: "vbr_latency".to_owned(),
            coder: "auto".to_owned(),
            preanalysis: false,
            // Default VBAQ off: under vbr_latency + low/moderate desktop bitrates on AMD
            // GPUs (e.g. RX 6800 XT), VBAQ causes periodic 16x16/32x32 block pumping and
            // flicker on static UI text. Opt in via PIULINK_CAPTURE_AMF_VBAQ=1 if desired.
            vbaq: false,
            enforce_hrd: false,
            max_au_size: None,
        }
    }
}

impl Tuning {
    pub fn from_env() -> Self {
        let mut tuning = Self::default();
        if let Ok(v) = std::env::var("PIULINK_CAPTURE_AMF_USAGE") {
            if !v.is_empty() {
                tuning.usage = v;
            }
        }
        if let Ok(v) = std::env::var("PIULINK_CAPTURE_AMF_QUALITY") {
            if !v.is_empty() {
                tuning.quality = v;
            }
        }
        if let Ok(v) = std::env::var("PIULINK_CAPTURE_AMF_RATE") {
            if !v.is_empty() {
                tuning.rate = v;
            }
        }
        if let Ok(v) = std::env::var("PIULINK_CAPTURE_AMF_CODER") {
            if !v.is_empty() {
                tuning.coder = v;
            }
        }
        if let Ok(v) = std::env::var("PIULINK_CAPTURE_AMF_PREANALYSIS") {
            tuning.preanalysis = v == "1" || v.eq_ignore_ascii_case("true");
        }
        if let Ok(v) = std::env::var("PIULINK_CAPTURE_AMF_VBAQ") {
            tuning.vbaq = v == "1" || v.eq_ignore_ascii_case("true");
        }
        if let Ok(v) = std::env::var("PIULINK_CAPTURE_AMF_ENFORCE_HRD") {
            tuning.enforce_hrd = v == "1" || v.eq_ignore_ascii_case("true");
        }
        if let Ok(v) = std::env::var("PIULINK_CAPTURE_AMF_MAX_AU_SIZE") {
            if let Ok(parsed) = v.parse::<i32>() {
                if parsed >= -1 {
                    tuning.max_au_size = Some(parsed);
                }
            }
        }
        tuning
    }
}

fn amf_usage_value(codec: u32, usage: &str) -> i64 {
    match codec {
        // AV1 swaps lowlatency(1) and ultralowlatency(2) vs H.264/HEVC.
        2 => match usage {
            "transcoding" => 0,
            "lowlatency" => 1,
            "webcam" => 3,
            "lowlatency_high_quality" => 5,
            _ => 2, // ultralowlatency
        },
        _ => match usage {
            "transcoding" => 0,
            "lowlatency" => 2,
            "webcam" => 3,
            "lowlatency_high_quality" => 5,
            _ => 1, // ultralowlatency
        },
    }
}

fn amf_quality_value(codec: u32, quality: &str) -> i64 {
    match codec {
        0 => match quality {
            "speed" => 1,
            "quality" => 2,
            _ => 0, // balanced
        },
        1 => match quality {
            "quality" => 0,
            "speed" => 10,
            _ => 5, // balanced
        },
        _ => match quality {
            "quality" => 30,
            "speed" => 100,
            _ => 70, // balanced
        },
    }
}

fn amf_rc_value(codec: u32, rate: &str) -> i64 {
    match codec {
        0 => match rate {
            "cqp" => 0,
            "cbr" => 1,
            "vbr_peak" => 2,
            _ => 3, // vbr_latency
        },
        _ => match rate {
            "cqp" => 0,
            "vbr_peak" => 2,
            "cbr" => 3,
            _ => 1, // vbr_latency
        },
    }
}

fn amf_coder_value(coder: &str) -> i64 {
    match coder {
        "cabac" => 1,
        "cavlc" => 2,
        _ => 0, // auto / undefined
    }
}

/// Sunshine HEVC level clamp (src/video.cpp:1184-1194): keep 4K and below within
/// Level 5.1 / 5.2 so hardware decoders do not reject auto-bumped high levels.
fn hevc_profile_level(width: u32, height: u32, numerator: u32, denominator: u32) -> Option<i64> {
    let pixels = u64::from(width) * u64::from(height);
    if pixels > 8_912_896 {
        return None;
    }
    let fps = u64::from(numerator) / u64::from(denominator.max(1));
    let sample_rate = pixels.saturating_mul(fps.max(1));
    if sample_rate <= 534_773_760 {
        Some(AMF_HEVC_LEVEL_5_1)
    } else if sample_rate <= 1_069_547_520 {
        Some(AMF_HEVC_LEVEL_5_2)
    } else {
        None
    }
}

fn vbv_buffer_size(kbps: u32, numerator: u32, denominator: u32) -> i64 {
    let bps = i64::from(kbps) * 1000;
    let num = i64::from(numerator.max(1));
    let den = i64::from(denominator.max(1));
    let frame_budget = (bps.saturating_mul(den) / num).max(1);
    let refresh_budget = (frame_budget.saturating_mul(4)).min((bps / 20).max(1));
    frame_budget.max(refresh_budget)
}

const AMF_VARIANT_EMPTY: i32 = 0;

const AMF_VARIANT_BOOL: i32 = 1;
const AMF_VARIANT_INT64: i32 = 2;
const AMF_VARIANT_SIZE: i32 = 5;
const AMF_VARIANT_RATE: i32 = 7;

#[repr(C)]
#[derive(Clone, Copy)]
struct AmfGuid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const IID_AMF_BUFFER: AmfGuid = AmfGuid {
    data1: 0xb04b7248,
    data2: 0xb6f0,
    data3: 0x4321,
    data4: [0xb6, 0x91, 0xba, 0xa4, 0x74, 0x0f, 0x9f, 0xcb],
};

#[repr(C)]
#[derive(Clone, Copy)]
struct AmfSize {
    width: i32,
    height: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AmfRate {
    num: u32,
    den: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
union AmfVariantUnion {
    bool_value: u8,
    int64_value: i64,
    size_value: AmfSize,
    rate_value: AmfRate,
    raw: [u8; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AmfVariant {
    variant_type: i32,
    _pad: u32,
    value: AmfVariantUnion,
}

impl AmfVariant {
    fn empty() -> Self {
        Self {
            variant_type: AMF_VARIANT_EMPTY,
            _pad: 0,
            value: AmfVariantUnion { raw: [0; 16] },
        }
    }

    fn bool(v: bool) -> Self {
        let mut value = AmfVariantUnion { raw: [0; 16] };
        value.bool_value = u8::from(v);
        Self {
            variant_type: AMF_VARIANT_BOOL,
            _pad: 0,
            value,
        }
    }

    fn int64(v: i64) -> Self {
        let mut value = AmfVariantUnion { raw: [0; 16] };
        value.int64_value = v;
        Self {
            variant_type: AMF_VARIANT_INT64,
            _pad: 0,
            value,
        }
    }

    fn size(width: u32, height: u32) -> Self {
        let mut value = AmfVariantUnion { raw: [0; 16] };
        value.size_value = AmfSize {
            width: width as i32,
            height: height as i32,
        };
        Self {
            variant_type: AMF_VARIANT_SIZE,
            _pad: 0,
            value,
        }
    }

    fn rate(num: u32, den: u32) -> Self {
        let mut value = AmfVariantUnion { raw: [0; 16] };
        value.rate_value = AmfRate { num, den };
        Self {
            variant_type: AMF_VARIANT_RATE,
            _pad: 0,
            value,
        }
    }
}

#[repr(C)]
struct AmfObject {
    vtbl: *const *const c_void,
}

unsafe fn slot<T: Copy>(obj: *mut AmfObject, index: usize) -> T {
    let f = *(*obj).vtbl.add(index);
    std::mem::transmute_copy(&f)
}

unsafe fn release(obj: *mut AmfObject) {
    if !obj.is_null() {
        let func: unsafe extern "system" fn(*mut AmfObject) -> i32 = slot(obj, 1);
        func(obj);
    }
}

unsafe fn set_prop(obj: *mut AmfObject, name: &[u16], value: AmfVariant) -> AmfResult {
    let func: unsafe extern "system" fn(*mut AmfObject, *const u16, AmfVariant) -> AmfResult =
        slot(obj, 3);
    func(obj, name.as_ptr(), value)
}

unsafe fn get_prop(obj: *mut AmfObject, name: &[u16]) -> Option<AmfVariant> {
    let func: unsafe extern "system" fn(*mut AmfObject, *const u16, *mut AmfVariant) -> AmfResult =
        slot(obj, 4);
    let mut out = AmfVariant::empty();
    (func(obj, name.as_ptr(), &mut out) == AMF_OK).then_some(out)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct ComPtr(*mut AmfObject);

impl Drop for ComPtr {
    fn drop(&mut self) {
        unsafe { release(self.0) };
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReconfigureParams {
    frame_size_key: &'static str,
    target_bitrate_key: &'static str,
    peak_bitrate_key: &'static str,
    vbv_key: &'static str,
    bps: i64,
    vbv: i64,
    hevc_level: Option<i64>,
}

fn validate_reconfigure_dimensions(codec: u32, width: u32, height: u32) -> Result<()> {
    ensure!(codec <= 2, "unsupported AMF codec {codec}");
    let alignment = if codec == 2 { 8 } else { 2 };
    ensure!(
        (64..=8192).contains(&width)
            && (64..=8192).contains(&height)
            && width % alignment == 0
            && height % alignment == 0,
        "invalid AMF reconfigure dimensions {width}x{height} for codec {codec} (alignment {alignment}, bounds 64..=8192)"
    );
    Ok(())
}

fn reconfigure_params(
    codec: u32,
    width: u32,
    height: u32,
    kbps: u32,
    numerator: u32,
    denominator: u32,
) -> Result<ReconfigureParams> {
    validate_reconfigure_dimensions(codec, width, height)?;
    let (frame_size_key, target_bitrate_key, peak_bitrate_key, vbv_key) = match codec {
        0 => ("FrameSize", "TargetBitrate", "PeakBitrate", "VBVBufferSize"),
        1 => (
            "HevcFrameSize",
            "HevcTargetBitrate",
            "HevcPeakBitrate",
            "HevcVBVBufferSize",
        ),
        2 => (
            "Av1FrameSize",
            "Av1TargetBitrate",
            "Av1PeakBitrate",
            "Av1VBVBufferSize",
        ),
        other => bail!("unsupported AMF codec {other}"),
    };
    let bps = i64::from(kbps) * 1000;
    let vbv = vbv_buffer_size(kbps, numerator, denominator);
    let hevc_level = if codec == 1 {
        hevc_profile_level(width, height, numerator, denominator)
    } else {
        None
    };
    Ok(ReconfigureParams {
        frame_size_key,
        target_bitrate_key,
        peak_bitrate_key,
        vbv_key,
        bps,
        vbv,
        hevc_level,
    })
}

pub struct Encoder {
    library: HMODULE,
    context: *mut AmfObject,
    component: *mut AmfObject,
    texture: ID3D11Texture2D,
    context_d3d: ID3D11DeviceContext,
    codec: u32,
    width: u32,
    height: u32,
    kbps: u32,
    numerator: u32,
    denominator: u32,
    last_idr_frame: u64,
    has_idr: bool,
    force_next_idr: bool,
    wait_timer: super::windows_timer::Timer,
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            if !self.component.is_null() {
                // AMFComponentVtbl: AMFInterface(0..=2) + AMFPropertyStorage(3..=12) +
                // AMFPropertyStorageEx(13..=16), so Init=17, ReInit=18, Terminate=19.
                let term: unsafe extern "system" fn(*mut AmfObject) -> AmfResult =
                    slot(self.component, 19);
                let _ = term(self.component);
                release(self.component);
            }
            if !self.context.is_null() {
                let term: unsafe extern "system" fn(*mut AmfObject) -> AmfResult =
                    slot(self.context, 13);
                let _ = term(self.context);
                release(self.context);
            }
            if !self.library.is_invalid() {
                let _ = FreeLibrary(self.library);
            }
        }
    }
}

impl Encoder {
    pub fn open(texture: &ID3D11Texture2D, settings: &Settings) -> Result<Self> {
        let mut desc = Default::default();
        unsafe { texture.GetDesc(&mut desc) };
        let amf_format = match desc.Format {
            DXGI_FORMAT_NV12 => AMF_SURFACE_NV12,
            DXGI_FORMAT_P010 => AMF_SURFACE_P010,
            other => bail!("AMF native encoder does not support DXGI format {}", other.0),
        };
        let ten_bit = desc.Format == DXGI_FORMAT_P010;
        let device = unsafe { texture.GetDevice()? };
        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            unsafe {
                let _ = mt.SetMultithreadProtected(true);
            }
        }
        let context_d3d = unsafe { device.GetImmediateContext()? };

        let library = unsafe {
            LoadLibraryExW(w!("amfrt64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                .or_else(|_| LoadLibraryW(w!("amfrt64.dll")))
        }
        .context("loading amfrt64.dll")?;
        let mut encoder = Self {
            library,
            context: null_mut(),
            component: null_mut(),
            texture: texture.clone(),
            context_d3d,
            codec: settings.codec,
            width: settings.width,
            height: settings.height,
            kbps: settings.kbps,
            numerator: settings.numerator.max(1),
            denominator: settings.denominator.max(1),
            last_idr_frame: 0,
            has_idr: false,
            force_next_idr: false,
            wait_timer: super::windows_timer::Timer::open()
                .context("creating AMF retry timer")?,
        };
        let query_ver: unsafe extern "C" fn(*mut u64) -> AmfResult = unsafe {
            let sym = GetProcAddress(encoder.library, s!("AMFQueryVersion"))
                .context("missing AMFQueryVersion")?;
            std::mem::transmute(sym)
        };
        let init_fn: unsafe extern "C" fn(u64, *mut *mut AmfObject) -> AmfResult = unsafe {
            let sym =
                GetProcAddress(encoder.library, s!("AMFInit")).context("missing AMFInit")?;
            std::mem::transmute(sym)
        };

        let mut version = 0u64;
        let res = unsafe { query_ver(&mut version) };
        ensure!(res == AMF_OK, "AMFQueryVersion failed: {res}");

        // AMFFactory is a non-refcounted runtime singleton owned by amfrt64.dll
        // (vtable slot 0 = CreateContext, slot 1 = CreateComponent; no AMFInterface::Release).
        let mut factory: *mut AmfObject = null_mut();
        let res = unsafe { init_fn(version, &mut factory) };
        ensure!(
            res == AMF_OK && !factory.is_null(),
            "AMFInit failed: {res}"
        );

        let create_ctx: unsafe extern "system" fn(*mut AmfObject, *mut *mut AmfObject) -> AmfResult =
            unsafe { slot(factory, 0) };
        let res = unsafe { create_ctx(factory, &mut encoder.context) };
        ensure!(
            res == AMF_OK && !encoder.context.is_null(),
            "AMF CreateContext failed: {res}"
        );

        let init_dx11: unsafe extern "system" fn(*mut AmfObject, *mut c_void, i32) -> AmfResult =
            unsafe { slot(encoder.context, 18) };
        let res = unsafe { init_dx11(encoder.context, device.as_raw(), AMF_DX11_0) };
        ensure!(res == AMF_OK, "AMF InitDX11 failed: {res}");

        let comp_id = match settings.codec {
            0 => "AMFVideoEncoderVCE_AVC",
            1 => "AMFVideoEncoderHW_HEVC",
            2 => "AMFVideoEncoderHW_AV1",
            other => bail!("unsupported AMF codec {other}"),
        };
        let create_comp: unsafe extern "system" fn(
            *mut AmfObject,
            *mut AmfObject,
            *const u16,
            *mut *mut AmfObject,
        ) -> AmfResult = unsafe { slot(factory, 1) };
        let res = unsafe {
            create_comp(
                factory,
                encoder.context,
                wide(comp_id).as_ptr(),
                &mut encoder.component,
            )
        };
        ensure!(
            res == AMF_OK && !encoder.component.is_null(),
            "AMF CreateComponent({comp_id}) failed: {res}"
        );

        let mut tuning = Tuning::from_env();
        encoder.configure_initial(settings, ten_bit, &tuning)?;

        // AMFComponentVtbl: AMFPropertyStorageEx has 4 methods (slots 13..=16),
        // so AMFComponent::Init is slot 17.
        let init_comp: unsafe extern "system" fn(*mut AmfObject, i32, i32, i32) -> AmfResult =
            unsafe { slot(encoder.component, 17) };
        let mut res = unsafe {
            init_comp(
                encoder.component,
                amf_format,
                settings.width as i32,
                settings.height as i32,
            )
        };
        // Workaround for https://github.com/GPUOpen-LibrariesAndSDKs/AMF/issues/410
        // (1:1 with Sunshine src/video.cpp fallback_options): if ultralowlatency fails
        // to initialize, fall back to lowlatency and retry once.
        if res != AMF_OK && tuning.usage == "ultralowlatency" {
            eprintln!(
                "AMF: Init failed ({res}) with usage=ultralowlatency for codec={}; retrying with usage=lowlatency",
                settings.codec
            );
            tuning.usage = "lowlatency".to_owned();
            encoder.configure_initial(settings, ten_bit, &tuning)?;
            res = unsafe {
                init_comp(
                    encoder.component,
                    amf_format,
                    settings.width as i32,
                    settings.height as i32,
                )
            };
        }
        ensure!(res == AMF_OK, "AMF encoder Init failed: {res}");
        eprintln!(
            "AMF: created encoder codec={} {}x{} {}kbps usage={} rc={} quality={} vbaq={}",
            settings.codec,
            settings.width,
            settings.height,
            settings.kbps,
            tuning.usage,
            tuning.rate,
            tuning.quality,
            tuning.vbaq
        );
        Ok(encoder)
    }

    fn configure_initial(&self, settings: &Settings, ten_bit: bool, tuning: &Tuning) -> Result<()> {
        let c = self.component;
        let bps = i64::from(settings.kbps) * 1000;
        let vbv = vbv_buffer_size(settings.kbps, settings.numerator, settings.denominator);
        let rate = AmfVariant::rate(settings.numerator.max(1), settings.denominator.max(1));
        let full_range = settings.color.range == 2;
        let color_profile: i64 = match (settings.color.matrix, full_range) {
            (1, false) => 1, // 709 limited (AMF_VIDEO_CONVERTER_COLOR_PROFILE_709)
            (1, true) => 7,  // 709 full (AMF_VIDEO_CONVERTER_COLOR_PROFILE_FULL_709)
            (9, false) => 2, // 2020 limited (AMF_VIDEO_CONVERTER_COLOR_PROFILE_2020)
            (9, true) => 8,  // 2020 full (AMF_VIDEO_CONVERTER_COLOR_PROFILE_FULL_2020)
            (_, true) => 3,  // 601 full (AMF_VIDEO_CONVERTER_COLOR_PROFILE_FULL_601)
            _ => 0,          // 601 limited (AMF_VIDEO_CONVERTER_COLOR_PROFILE_601)
        };
        let usage = amf_usage_value(self.codec, &tuning.usage);
        let quality = amf_quality_value(self.codec, &tuning.quality);
        let rc = amf_rc_value(self.codec, &tuning.rate);
        let is_cqp = tuning.rate == "cqp";

        unsafe {
            match self.codec {
                0 => {
                    // H.264 / AVC (1:1 with Sunshine amdvce h264_amf)
                    let _ = set_prop(c, &wide("Usage"), AmfVariant::int64(usage));
                    let _ = set_prop(c, &wide("LowLatencyInternal"), AmfVariant::bool(true));
                    let _ = set_prop(c, &wide("QualityPreset"), AmfVariant::int64(quality));
                    let profile = if tuning.coder == "cavlc" {
                        AMF_H264_PROFILE_CONSTRAINED_BASELINE
                    } else {
                        AMF_H264_PROFILE_HIGH
                    };
                    let _ = set_prop(c, &wide("Profile"), AmfVariant::int64(profile));
                    let _ = set_prop(
                        c,
                        &wide("CABACEnable"),
                        AmfVariant::int64(amf_coder_value(&tuning.coder)),
                    );
                    let _ = set_prop(c, &wide("BPicturesPattern"), AmfVariant::int64(0));
                    let _ = set_prop(c, &wide("EnablePreAnalysis"), AmfVariant::bool(false));
                    let _ = set_prop(
                        c,
                        &wide("RateControlPreanalysisEnable"),
                        AmfVariant::int64(i64::from(tuning.preanalysis)),
                    );
                    let _ = set_prop(c, &wide("RateControlMethod"), AmfVariant::int64(rc));
                    if !is_cqp {
                        let _ = set_prop(c, &wide("EnableVBAQ"), AmfVariant::bool(tuning.vbaq));
                    }
                    let _ = set_prop(c, &wide("RateControlSkipFrameEnable"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("EnforceHRD"), AmfVariant::bool(tuning.enforce_hrd));
                    let _ = set_prop(c, &wide("FillerDataEnable"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("QueryTimeout"), AmfVariant::int64(AMF_QUERY_TIMEOUT_MS));
                    let _ = set_prop(c, &wide("FrameRate"), rate);
                    let _ = set_prop(c, &wide("TargetBitrate"), AmfVariant::int64(bps));
                    let _ = set_prop(c, &wide("PeakBitrate"), AmfVariant::int64(bps));
                    let _ = set_prop(c, &wide("VBVBufferSize"), AmfVariant::int64(vbv));
                    if let Some(max_au) = tuning.max_au_size.filter(|&v| v >= 0) {
                        let _ = set_prop(c, &wide("MaxAUSize"), AmfVariant::int64(i64::from(max_au)));
                    }
                    // Native stream requests IDRs explicitly on startup/recovery; infinite GOP
                    // (0) avoids periodic 1-second blur flashes on static desktops.
                    let _ = set_prop(c, &wide("IDRPeriod"), AmfVariant::int64(0));
                    let _ = set_prop(c, &wide("HeaderInsertionSpacing"), AmfVariant::int64(0));
                    if settings.refs > 0 {
                        let _ = set_prop(
                            c,
                            &wide("MaxNumRefFrames"),
                            AmfVariant::int64(i64::from(settings.refs)),
                        );
                    }
                    let _ = set_prop(c, &wide("InputFullRangeColor"), AmfVariant::bool(full_range));
                    let _ = set_prop(c, &wide("FullRangeColor"), AmfVariant::bool(full_range));
                    let _ = set_prop(c, &wide("InColorProfile"), AmfVariant::int64(color_profile));
                    let _ = set_prop(c, &wide("OutColorProfile"), AmfVariant::int64(color_profile));
                    let _ = set_prop(
                        c,
                        &wide("OutColorTransferChar"),
                        AmfVariant::int64(i64::from(settings.color.transfer)),
                    );
                    let _ = set_prop(
                        c,
                        &wide("OutColorPrimaries"),
                        AmfVariant::int64(i64::from(settings.color.primaries)),
                    );
                }
                1 => {
                    // HEVC (1:1 with Sunshine amdvce hevc_amf)
                    let _ = set_prop(c, &wide("HevcUsage"), AmfVariant::int64(usage));
                    let _ = set_prop(c, &wide("LowLatencyInternal"), AmfVariant::bool(true));
                    let _ = set_prop(c, &wide("HevcQualityPreset"), AmfVariant::int64(quality));
                    let _ = set_prop(c, &wide("HevcBPicturesPattern"), AmfVariant::int64(0));
                    let _ = set_prop(c, &wide("HevcEnablePreAnalysis"), AmfVariant::bool(false));
                    let _ = set_prop(
                        c,
                        &wide("HevcRateControlPreAnalysisEnable"),
                        AmfVariant::bool(tuning.preanalysis),
                    );
                    let _ = set_prop(c, &wide("HevcRateControlMethod"), AmfVariant::int64(rc));
                    if !is_cqp {
                        let _ = set_prop(c, &wide("HevcEnableVBAQ"), AmfVariant::bool(tuning.vbaq));
                    }
                    let _ = set_prop(c, &wide("HevcRateControlSkipFrameEnable"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("HevcEnforceHRD"), AmfVariant::bool(tuning.enforce_hrd));
                    let _ = set_prop(c, &wide("HevcFillerDataEnable"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("HevcQueryTimeout"), AmfVariant::int64(AMF_QUERY_TIMEOUT_MS));
                    let _ = set_prop(c, &wide("HevcFrameRate"), rate);
                    let _ = set_prop(c, &wide("HevcTargetBitrate"), AmfVariant::int64(bps));
                    let _ = set_prop(c, &wide("HevcPeakBitrate"), AmfVariant::int64(bps));
                    let _ = set_prop(c, &wide("HevcVBVBufferSize"), AmfVariant::int64(vbv));
                    if let Some(max_au) = tuning.max_au_size.filter(|&v| v >= 0) {
                        let _ = set_prop(c, &wide("HevcMaxAUSize"), AmfVariant::int64(i64::from(max_au)));
                    }
                    // Native stream requests IDRs explicitly on startup/recovery; infinite GOP
                    // (0) + GOPSPerIDR=0 avoids periodic blur flashes on static desktops.
                    let _ = set_prop(c, &wide("HevcGOPSize"), AmfVariant::int64(0));
                    let _ = set_prop(c, &wide("HevcGOPSPerIDR"), AmfVariant::int64(0));
                    let _ = set_prop(c, &wide("HevcHeaderInsertionMode"), AmfVariant::int64(2)); // IDR_ALIGNED
                    if ten_bit {
                        let _ = set_prop(c, &wide("HevcProfile"), AmfVariant::int64(AMF_HEVC_PROFILE_MAIN_10));
                        let _ = set_prop(c, &wide("HevcColorBitDepth"), AmfVariant::int64(AMF_COLOR_BIT_DEPTH_10));
                    } else {
                        let _ = set_prop(c, &wide("HevcProfile"), AmfVariant::int64(AMF_HEVC_PROFILE_MAIN));
                    }
                    if let Some(level) = hevc_profile_level(
                        settings.width,
                        settings.height,
                        settings.numerator,
                        settings.denominator,
                    ) {
                        let _ = set_prop(c, &wide("HevcProfileLevel"), AmfVariant::int64(level));
                    }
                    if settings.refs > 0 {
                        let _ = set_prop(
                            c,
                            &wide("HevcMaxNumRefFrames"),
                            AmfVariant::int64(i64::from(settings.refs)),
                        );
                    }
                    let _ = set_prop(
                        c,
                        &wide("HevcInputFullRangeColor"),
                        AmfVariant::bool(full_range),
                    );
                    let _ = set_prop(c, &wide("HevcNominalRange"), AmfVariant::bool(full_range));
                    let _ = set_prop(c, &wide("HevcInColorProfile"), AmfVariant::int64(color_profile));
                    let _ = set_prop(c, &wide("HevcOutColorProfile"), AmfVariant::int64(color_profile));
                    let _ = set_prop(
                        c,
                        &wide("HevcOutColorTransferChar"),
                        AmfVariant::int64(i64::from(settings.color.transfer)),
                    );
                    let _ = set_prop(
                        c,
                        &wide("HevcOutColorPrimaries"),
                        AmfVariant::int64(i64::from(settings.color.primaries)),
                    );
                }
                2 => {
                    // AV1 (1:1 with Sunshine amdvce av1_amf)
                    let _ = set_prop(c, &wide("Av1Usage"), AmfVariant::int64(usage));
                    let _ = set_prop(c, &wide("Av1EncodingLatencyMode"), AmfVariant::int64(3)); // LOWEST_LATENCY
                    let _ = set_prop(c, &wide("Av1QualityPreset"), AmfVariant::int64(quality));
                    let _ = set_prop(c, &wide("Av1Profile"), AmfVariant::int64(AMF_AV1_PROFILE_MAIN));
                    let _ = set_prop(c, &wide("Av1BPicturesPattern"), AmfVariant::int64(0));
                    let _ = set_prop(c, &wide("Av1EnablePreAnalysis"), AmfVariant::bool(false));
                    let _ = set_prop(
                        c,
                        &wide("Av1RateControlPreEncode"),
                        AmfVariant::bool(tuning.preanalysis),
                    );
                    let _ = set_prop(c, &wide("Av1RateControlMethod"), AmfVariant::int64(rc));
                    let _ = set_prop(c, &wide("Av1RateControlSkipFrameEnable"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("Av1EnforceHRD"), AmfVariant::bool(tuning.enforce_hrd));
                    let _ = set_prop(c, &wide("Av1FillerData"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("Av1QueryTimeout"), AmfVariant::int64(AMF_QUERY_TIMEOUT_MS));
                    let _ = set_prop(c, &wide("Av1FrameRate"), rate);
                    let _ = set_prop(c, &wide("Av1TargetBitrate"), AmfVariant::int64(bps));
                    let _ = set_prop(c, &wide("Av1PeakBitrate"), AmfVariant::int64(bps));
                    let _ = set_prop(c, &wide("Av1VBVBufferSize"), AmfVariant::int64(vbv));
                    let _ = set_prop(c, &wide("Av1GOPSize"), AmfVariant::int64(0));
                    let _ = set_prop(c, &wide("Av1HeaderInsertionMode"), AmfVariant::int64(2)); // KEY_FRAME_ALIGNED
                    if ten_bit {
                        let _ = set_prop(c, &wide("Av1ColorBitDepth"), AmfVariant::int64(AMF_COLOR_BIT_DEPTH_10));
                    }
                    if settings.refs > 0 {
                        let _ = set_prop(
                            c,
                            &wide("Av1MaxNumRefFrames"),
                            AmfVariant::int64(i64::from(settings.refs)),
                        );
                    }
                    let _ = set_prop(
                        c,
                        &wide("Av1InputFullRangeColor"),
                        AmfVariant::bool(full_range),
                    );
                    let _ = set_prop(c, &wide("Av1NominalRange"), AmfVariant::bool(full_range));
                    let _ = set_prop(
                        c,
                        &wide("Av1InputColorProfile"),
                        AmfVariant::int64(color_profile),
                    );
                    let _ = set_prop(
                        c,
                        &wide("Av1OutputColorProfile"),
                        AmfVariant::int64(color_profile),
                    );
                    let _ = set_prop(
                        c,
                        &wide("Av1OutputColorTransferChar"),
                        AmfVariant::int64(i64::from(settings.color.transfer)),
                    );
                    let _ = set_prop(
                        c,
                        &wide("Av1OutputColorPrimaries"),
                        AmfVariant::int64(i64::from(settings.color.primaries)),
                    );
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn set_rate(&mut self, change: RateChange) -> bool {
        let RateChange::Manual(kbps) = change else {
            return false;
        };
        let bps = i64::from(kbps) * 1000;
        let vbv = vbv_buffer_size(kbps, self.numerator, self.denominator);
        let (target_key, peak_key, vbv_key) = match self.codec {
            0 => ("TargetBitrate", "PeakBitrate", "VBVBufferSize"),
            1 => ("HevcTargetBitrate", "HevcPeakBitrate", "HevcVBVBufferSize"),
            _ => ("Av1TargetBitrate", "Av1PeakBitrate", "Av1VBVBufferSize"),
        };
        let ok = unsafe {
            let target_ok = set_prop(self.component, &wide(target_key), AmfVariant::int64(bps)) == AMF_OK;
            let peak_ok = set_prop(self.component, &wide(peak_key), AmfVariant::int64(bps)) == AMF_OK;
            let _ = set_prop(self.component, &wide(vbv_key), AmfVariant::int64(vbv));
            target_ok && peak_ok
        };
        if ok {
            self.kbps = kbps;
        }
        ok
    }

    pub fn reconfigure_resolution(&mut self, width: u32, height: u32) -> Result<()> {
        let params = reconfigure_params(
            self.codec,
            width,
            height,
            self.kbps,
            self.numerator,
            self.denominator,
        )?;
        ensure!(!self.component.is_null(), "AMF component is not initialized");
        if (width, height) == (self.width, self.height) {
            self.force_next_idr = true;
            return Ok(());
        }
        unsafe {
            // AMFComponentVtbl: Init=17, ReInit=18, Terminate=19, Drain=20, Flush=21.
            let flush: unsafe extern "system" fn(*mut AmfObject) -> AmfResult =
                slot(self.component, 21);
            let flush_res = flush(self.component);
            if flush_res != AMF_OK {
                eprintln!("AMF: Flush before reconfigure({width}x{height}) returned {flush_res}");
            }

            let size_res = set_prop(
                self.component,
                &wide(params.frame_size_key),
                AmfVariant::size(width, height),
            );
            ensure!(
                size_res == AMF_OK,
                "AMF encoder SetProperty({}={width}x{height}) failed: {size_res}",
                params.frame_size_key
            );
            let target_res = set_prop(
                self.component,
                &wide(params.target_bitrate_key),
                AmfVariant::int64(params.bps),
            );
            if target_res != AMF_OK {
                eprintln!(
                    "AMF: warning SetProperty({}) failed during reconfigure({width}x{height}): {target_res}",
                    params.target_bitrate_key
                );
            }
            let peak_res = set_prop(
                self.component,
                &wide(params.peak_bitrate_key),
                AmfVariant::int64(params.bps),
            );
            if peak_res != AMF_OK {
                eprintln!(
                    "AMF: warning SetProperty({}) failed during reconfigure({width}x{height}): {peak_res}",
                    params.peak_bitrate_key
                );
            }
            let vbv_res = set_prop(
                self.component,
                &wide(params.vbv_key),
                AmfVariant::int64(params.vbv),
            );
            if vbv_res != AMF_OK {
                eprintln!(
                    "AMF: warning SetProperty({}) failed during reconfigure({width}x{height}): {vbv_res}",
                    params.vbv_key
                );
            }
            if let Some(level) = params.hevc_level {
                let level_res = set_prop(
                    self.component,
                    &wide("HevcProfileLevel"),
                    AmfVariant::int64(level),
                );
                if level_res != AMF_OK {
                    eprintln!(
                        "AMF: warning SetProperty(HevcProfileLevel) failed during reconfigure({width}x{height}): {level_res}"
                    );
                }
            }

            let reinit: unsafe extern "system" fn(*mut AmfObject, i32, i32) -> AmfResult =
                slot(self.component, 18);
            let res = reinit(self.component, width as i32, height as i32);
            ensure!(
                res == AMF_OK,
                "AMF encoder ReInit({width}x{height}) failed: {res}"
            );
        }
        self.width = width;
        self.height = height;
        self.force_next_idr = true;
        eprintln!(
            "AMF: hot-reconfigured codec={} to {}x{} ({}kbps)",
            self.codec, width, height, self.kbps
        );
        Ok(())
    }

    pub fn reconfigure_resolution_with_texture(
        &mut self,
        width: u32,
        height: u32,
        new_texture: &ID3D11Texture2D,
    ) -> Result<()> {
        validate_reconfigure_dimensions(self.codec, width, height)?;
        let mut cur_desc = Default::default();
        let mut new_desc = Default::default();
        unsafe {
            self.texture.GetDesc(&mut cur_desc);
            new_texture.GetDesc(&mut new_desc);
        }
        ensure!(
            new_desc.Format == cur_desc.Format,
            "AMF resized surface format mismatch: got {}, expected {}",
            new_desc.Format.0,
            cur_desc.Format.0
        );
        let expected_rows = if self.height > 0 && cur_desc.Height % self.height == 0 {
            (cur_desc.Height / self.height).max(1)
        } else {
            1
        };
        let expected_h = height.saturating_mul(expected_rows);
        ensure!(
            (new_desc.Width, new_desc.Height) == (width, expected_h),
            "AMF resized surface dimensions mismatch: got {}x{}, expected {}x{} (rows={expected_rows})",
            new_desc.Width,
            new_desc.Height,
            width,
            expected_h
        );
        self.reconfigure_resolution(width, height)?;
        self.texture = new_texture.clone();
        Ok(())
    }

    pub fn target_kbps(&self) -> u32 {
        self.kbps
    }

    pub fn can_force_idr(&self, frame: u64, minimum_gap: u64) -> bool {
        !self.has_idr || frame.saturating_sub(self.last_idr_frame) >= minimum_gap
    }

    pub fn supports_invalidation(&self) -> bool {
        false
    }

    pub fn invalidate(&mut self, _first: u64, _last: u64) -> Option<bool> {
        None
    }

    pub fn observe(&mut self, _bytes: usize, _qp: u32, _idr: bool) -> Option<u32> {
        None
    }

    pub fn encode(&mut self, frame: u64, idr: bool) -> Result<(Vec<u8>, bool, u32)> {
        unsafe { self.context_d3d.Flush() };
        let create_surface: unsafe extern "system" fn(
            *mut AmfObject,
            *mut c_void,
            *mut *mut AmfObject,
            *mut c_void,
        ) -> AmfResult = unsafe { slot(self.context, 49) };
        let mut surface: *mut AmfObject = null_mut();
        let res = unsafe {
            create_surface(self.context, self.texture.as_raw(), &mut surface, null_mut())
        };
        ensure!(
            res == AMF_OK && !surface.is_null(),
            "AMF CreateSurfaceFromDX11Native failed: {res}"
        );
        let _surface_guard = ComPtr(surface);

        let force_idr_props = |surf: *mut AmfObject, codec: u32| unsafe {
            match codec {
                0 => {
                    let _ = set_prop(surf, &wide("ForcePictureType"), AmfVariant::int64(2));
                    let _ = set_prop(surf, &wide("InsertSPS"), AmfVariant::bool(true));
                    let _ = set_prop(surf, &wide("InsertPPS"), AmfVariant::bool(true));
                }
                1 => {
                    let _ = set_prop(surf, &wide("HevcForcePictureType"), AmfVariant::int64(2));
                    let _ = set_prop(surf, &wide("HevcInsertHeader"), AmfVariant::bool(true));
                }
                _ => {
                    let _ = set_prop(surf, &wide("Av1ForceFrameType"), AmfVariant::int64(1));
                    let _ = set_prop(
                        surf,
                        &wide("Av1ForceInsertSequenceHeader"),
                        AmfVariant::bool(true),
                    );
                }
            }
        };

        if idr || self.force_next_idr {
            force_idr_props(surface, self.codec);
        }

        // AMFComponentVtbl: Init=17, ReInit=18, Terminate=19, Drain=20, Flush=21,
        // SubmitInput=22, QueryOutput=23, GetContext=24.
        let submit: unsafe extern "system" fn(*mut AmfObject, *mut AmfObject) -> AmfResult =
            unsafe { slot(self.component, 22) };
        let query: unsafe extern "system" fn(*mut AmfObject, *mut *mut AmfObject) -> AmfResult =
            unsafe { slot(self.component, 23) };

        let mut submitted = false;
        let mut drained_stale = false;
        let deadline = Instant::now() + Duration::from_millis(500);
        while !submitted {
            let res = unsafe { submit(self.component, surface) };
            match res {
                AMF_OK => submitted = true,
                AMF_INPUT_FULL if Instant::now() < deadline => {
                    let mut stale: *mut AmfObject = null_mut();
                    let _ = unsafe { query(self.component, &mut stale) };
                    if !stale.is_null() {
                        unsafe { release(stale) };
                        // Dropping a queued encoded frame can break the decoder DPB;
                        // force this submitted frame to be an IDR so decoding recovers cleanly.
                        if !drained_stale {
                            drained_stale = true;
                            force_idr_props(surface, self.codec);
                        }
                    } else {
                        self.wait_timer
                            .wait_until(Instant::now() + Duration::from_micros(200))
                            .context("waiting for AMF input slot")?;
                    }
                }
                other => bail!("AMF SubmitInput failed: {other}"),
            }
        }

        let mut output_data: *mut AmfObject = null_mut();
        loop {
            let poll_start = Instant::now();
            let res = unsafe { query(self.component, &mut output_data) };
            if res == AMF_OK && !output_data.is_null() {
                break;
            }
            if res != AMF_REPEAT && res != AMF_OK {
                bail!("AMF QueryOutput failed: {res}");
            }
            ensure!(Instant::now() < deadline, "AMF QueryOutput timed out");
            // When QueryTimeout is honored by AMF, QueryOutput blocks on the GPU fence
            // and wakes immediately; only yield/spin lightly if AMF returned immediately.
            if poll_start.elapsed() < Duration::from_millis(1) {
                thread::yield_now();
            }
        }
        let _data_guard = ComPtr(output_data);

        let qi: unsafe extern "system" fn(
            *mut AmfObject,
            *const AmfGuid,
            *mut *mut AmfObject,
        ) -> AmfResult = unsafe { slot(output_data, 2) };
        let mut buffer: *mut AmfObject = null_mut();
        let res = unsafe { qi(output_data, &IID_AMF_BUFFER, &mut buffer) };
        ensure!(
            res == AMF_OK && !buffer.is_null(),
            "AMF QueryInterface(AMFBuffer) failed: {res}"
        );
        let _buf_guard = ComPtr(buffer);

        let get_size: unsafe extern "system" fn(*mut AmfObject) -> usize =
            unsafe { slot(buffer, 24) };
        let get_native: unsafe extern "system" fn(*mut AmfObject) -> *mut c_void =
            unsafe { slot(buffer, 25) };
        let size = unsafe { get_size(buffer) };
        let ptr = unsafe { get_native(buffer) };
        ensure!(size > 0 && !ptr.is_null(), "AMF returned empty buffer");

        let bytes = unsafe { slice::from_raw_parts(ptr.cast::<u8>(), size) }.to_vec();
        let out_type_key = match self.codec {
            0 => "OutputDataType",
            1 => "HevcOutputDataType",
            _ => "Av1OutputFrameType",
        };
        let is_key = unsafe { get_prop(output_data, &wide(out_type_key)) }
            .is_some_and(|v| v.variant_type == AMF_VARIANT_INT64 && unsafe { v.value.int64_value } == 0);
        if is_key {
            self.last_idr_frame = frame;
            self.has_idr = true;
            self.force_next_idr = false;
        }
        Ok((bytes, is_key, 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amf_enums_match_sunshine_and_sdk_per_codec() {
        assert_eq!(amf_usage_value(0, "ultralowlatency"), 1);
        assert_eq!(amf_usage_value(0, "lowlatency"), 2);
        assert_eq!(amf_usage_value(1, "ultralowlatency"), 1);
        assert_eq!(amf_usage_value(1, "lowlatency"), 2);
        // AV1 swaps lowlatency(1) and ultralowlatency(2)
        assert_eq!(amf_usage_value(2, "lowlatency"), 1);
        assert_eq!(amf_usage_value(2, "ultralowlatency"), 2);

        assert_eq!(amf_quality_value(0, "balanced"), 0);
        assert_eq!(amf_quality_value(1, "balanced"), 5);
        assert_eq!(amf_quality_value(2, "balanced"), 70);

        assert_eq!(amf_rc_value(0, "vbr_latency"), 3);
        assert_eq!(amf_rc_value(0, "cbr"), 1);
        assert_eq!(amf_rc_value(1, "vbr_latency"), 1);
        assert_eq!(amf_rc_value(1, "cbr"), 3);
        assert_eq!(amf_rc_value(2, "vbr_latency"), 1);
        assert_eq!(amf_rc_value(2, "cbr"), 3);
    }

    #[test]
    fn hevc_level_clamps_4k_streams_like_sunshine() {
        assert_eq!(hevc_profile_level(1920, 1080, 60, 1), Some(AMF_HEVC_LEVEL_5_1));
        assert_eq!(hevc_profile_level(3840, 2160, 60, 1), Some(AMF_HEVC_LEVEL_5_1));
        assert_eq!(hevc_profile_level(3840, 2160, 120, 1), Some(AMF_HEVC_LEVEL_5_2));
        assert_eq!(hevc_profile_level(3840, 2160, 240, 1), None);
        assert_eq!(hevc_profile_level(7680, 4320, 60, 1), None);
    }

    #[test]
    fn vbv_buffer_size_allows_headroom_without_starving_high_fps_streams() {
        // 60 Mbps @ 60 fps: 1 frame = 1 Mb, capped at 50 ms = 3 Mb.
        assert_eq!(vbv_buffer_size(60_000, 60, 1), 3_000_000);
        // 120 Mbps @ 120 fps: 1 frame = 1 Mb, 4 frames = 4 Mb (<= 50 ms = 6 Mb).
        assert_eq!(vbv_buffer_size(120_000, 120, 1), 4_000_000);
        // 8 Mbps @ 160 fps: 1 frame = 50 kb, 4 frames = 200 kb (<= 50 ms = 400 kb).
        assert_eq!(vbv_buffer_size(8_000, 160, 1), 200_000);
    }

    #[test]
    fn amf_reconfigure_dimension_validation_enforces_bounds_and_codec_alignment() {
        // Valid H.264 / HEVC even dimensions.
        assert!(validate_reconfigure_dimensions(0, 1920, 1080).is_ok());
        assert!(validate_reconfigure_dimensions(1, 2560, 1440).is_ok());
        assert!(validate_reconfigure_dimensions(0, 1366, 768).is_ok());
        assert!(validate_reconfigure_dimensions(1, 64, 64).is_ok());
        assert!(validate_reconfigure_dimensions(1, 8192, 4320).is_ok());

        // Odd dimensions rejected for H.264 / HEVC.
        assert!(validate_reconfigure_dimensions(0, 1921, 1080).is_err());
        assert!(validate_reconfigure_dimensions(1, 1920, 1079).is_err());

        // AV1 requires 8-pixel alignment.
        assert!(validate_reconfigure_dimensions(2, 1920, 1080).is_ok());
        assert!(validate_reconfigure_dimensions(2, 2560, 1440).is_ok());
        assert!(validate_reconfigure_dimensions(2, 1366, 768).is_err());
        assert!(validate_reconfigure_dimensions(2, 1920, 1082).is_err());

        // Out-of-bounds dimensions and unsupported codecs rejected.
        assert!(validate_reconfigure_dimensions(0, 62, 1080).is_err());
        assert!(validate_reconfigure_dimensions(0, 1920, 62).is_err());
        assert!(validate_reconfigure_dimensions(1, 8194, 1080).is_err());
        assert!(validate_reconfigure_dimensions(3, 1920, 1080).is_err());
    }

    #[test]
    fn amf_reconfigure_params_calculates_keys_bitrate_vbv_and_hevc_level() {
        let avc = reconfigure_params(0, 1920, 1080, 20_000, 60, 1).unwrap();
        assert_eq!(avc.frame_size_key, "FrameSize");
        assert_eq!(avc.target_bitrate_key, "TargetBitrate");
        assert_eq!(avc.peak_bitrate_key, "PeakBitrate");
        assert_eq!(avc.vbv_key, "VBVBufferSize");
        assert_eq!(avc.bps, 20_000_000);
        assert_eq!(avc.vbv, vbv_buffer_size(20_000, 60, 1));
        assert_eq!(avc.hevc_level, None);

        let hevc_4k120 = reconfigure_params(1, 3840, 2160, 80_000, 120, 1).unwrap();
        assert_eq!(hevc_4k120.frame_size_key, "HevcFrameSize");
        assert_eq!(hevc_4k120.target_bitrate_key, "HevcTargetBitrate");
        assert_eq!(hevc_4k120.peak_bitrate_key, "HevcPeakBitrate");
        assert_eq!(hevc_4k120.vbv_key, "HevcVBVBufferSize");
        assert_eq!(hevc_4k120.bps, 80_000_000);
        assert_eq!(hevc_4k120.vbv, vbv_buffer_size(80_000, 120, 1));
        assert_eq!(hevc_4k120.hevc_level, Some(AMF_HEVC_LEVEL_5_2));

        let av1 = reconfigure_params(2, 2560, 1440, 40_000, 60, 1).unwrap();
        assert_eq!(av1.frame_size_key, "Av1FrameSize");
        assert_eq!(av1.target_bitrate_key, "Av1TargetBitrate");
        assert_eq!(av1.peak_bitrate_key, "Av1PeakBitrate");
        assert_eq!(av1.vbv_key, "Av1VBVBufferSize");
        assert_eq!(av1.bps, 40_000_000);
        assert_eq!(av1.hevc_level, None);

        // Verify AmfVariant::size encodes AMF_VARIANT_SIZE = 5 and width/height.
        let size_var = AmfVariant::size(2560, 1440);
        assert_eq!(size_var.variant_type, AMF_VARIANT_SIZE);
        unsafe {
            assert_eq!(size_var.value.size_value.width, 2560);
            assert_eq!(size_var.value.size_value.height, 1440);
        }
    }
}
