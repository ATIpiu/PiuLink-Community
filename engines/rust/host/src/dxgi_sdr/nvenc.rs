use crate::colorspace::CodecColor;
use anyhow::{ensure, Context, Result};
use mini_nvcodec::{guids::*, nvenc_sys::*, NvencApiVersion};
use piulink_stream_rate::{Controller, RateChange};
use std::{ffi::c_void, ptr::null_mut};
use windows::core::Interface;
use windows::Win32::Graphics::{Direct3D11::ID3D11Texture2D, Dxgi::Common::*};
#[path = "cuda.rs"]
mod cuda;

const PRESETS: [(GUID, &str); 7] = [
    (NV_ENC_PRESET_P1_GUID, "P1"),
    (NV_ENC_PRESET_P2_GUID, "P2"),
    (NV_ENC_PRESET_P3_GUID, "P3"),
    (NV_ENC_PRESET_P4_GUID, "P4"),
    (NV_ENC_PRESET_P5_GUID, "P5"),
    (NV_ENC_PRESET_P6_GUID, "P6"),
    (NV_ENC_PRESET_P7_GUID, "P7"),
];

fn preset_guid(number: u32) -> GUID {
    PRESETS[(number.clamp(1, PRESETS.len() as u32) - 1) as usize].0
}

fn preset_name(guid: GUID) -> &'static str {
    PRESETS.iter().find_map(|&(value, name)| (guid == value).then_some(name)).unwrap_or("Unknown")
}

// These SDK structs contain only integer, nullable pointer and C-union fields.
// Reserved bytes must start at zero. Each call sets the SDK version explicitly.
fn check(status: NVENCSTATUS, action: &str) -> Result<()> {
    ensure!(
        status == NVENCSTATUS::SUCCESS,
        "{action}: NVENC status {}",
        status.0
    );
    Ok(())
}

pub struct Settings {
    pub codec: u32,
    pub width: u32,
    pub height: u32,
    pub numerator: u32,
    pub denominator: u32,
    pub kbps: u32,
    pub refs: u32,
    pub color: CodecColor,
    pub options: Tuning,
}

#[derive(Default)]
pub struct Tuning {
    preset: Option<u8>,
    multipass: Option<NV_ENC_MULTI_PASS>,
    split: Option<u32>,
}

impl Tuning {
    pub fn read(preset: Option<&str>, multipass: Option<&str>, split: Option<&str>) -> Self {
        Self {
            preset: preset.and_then(|number| number.parse().ok()).filter(|value| (1..=7).contains(value)),
            multipass: multipass.map(|value| match value {
                "disabled" => NV_ENC_MULTI_PASS::DISABLED,
                "full_res" => NV_ENC_MULTI_PASS::TWO_PASS_FULL_RESOLUTION,
                _ => NV_ENC_MULTI_PASS::TWO_PASS_QUARTER_RESOLUTION,
            }),
            split: split.map(|value| match value {
                "disabled" => NV_ENC_SPLIT_DISABLE_MODE,
                "enabled" => NV_ENC_SPLIT_AUTO_FORCED_MODE,
                _ => NV_ENC_SPLIT_AUTO_MODE,
            }),
        }
    }
}
pub struct Encoder {
    api: NV_ENCODE_API_FUNCTION_LIST,
    session: *mut c_void,
    registered: NV_ENC_REGISTERED_PTR,
    output: NV_ENC_OUTPUT_PTR,
    init: NV_ENC_INITIALIZE_PARAMS,
    config: NV_ENC_CONFIG,
    version: NvencApiVersion,
    buffer_format: NV_ENC_BUFFER_FORMAT,
    stacked: bool,
    controller: Controller,
    reference_buffer: u32,
    last_picture: u64,
    last_key: u64,
    invalidated: (u64, u64),
    cuda: Option<cuda::Surface>,
    _texture: ID3D11Texture2D,
}
impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            if !self.registered.is_null() {
                if let Some(unregister) = self.api.nvEncUnregisterResource {
                    unregister(self.session, self.registered);
                }
            }
            if !self.output.is_null() {
                if let Some(destroy_buf) = self.api.nvEncDestroyBitstreamBuffer {
                    destroy_buf(self.session, self.output);
                }
            }
            if let Some(destroy_enc) = self.api.nvEncDestroyEncoder {
                destroy_enc(self.session);
            }
        }
    }
}

const DEFAULT_MAX_ENCODE_WIDTH: u32 = 4096;
const DEFAULT_MAX_ENCODE_HEIGHT: u32 = 2304;
const TIER_8K_MAX_ENCODE_WIDTH: u32 = 7680;
const TIER_8K_MAX_ENCODE_HEIGHT: u32 = 4320;

/// Computes the NVENC `maxEncodeWidth` / `maxEncodeHeight` envelope for
/// zero-drop `nvEncReconfigureEncoder` resolution changes.
///
/// Pre-allocates `4096x2304` by default (or the `7680x4320` 8K tier when
/// requested / needed and supported by the GPU), clamped to reported
/// `NV_ENC_CAPS::WIDTH_MAX` / `HEIGHT_MAX` while never dropping below the
/// active stream dimensions. When the capability query fails (`<= 0`), falls
/// back conservatively to the active `(width, height)` rather than assuming
/// 4K/8K pre-allocation support.
pub(crate) fn resolve_max_encode_dimensions(
    width: u32,
    height: u32,
    cap_max_width: i32,
    cap_max_height: i32,
    request_8k: bool,
) -> (u32, u32) {
    let want_8k =
        request_8k || width > DEFAULT_MAX_ENCODE_WIDTH || height > DEFAULT_MAX_ENCODE_HEIGHT;
    let target_w = if want_8k {
        TIER_8K_MAX_ENCODE_WIDTH
    } else {
        DEFAULT_MAX_ENCODE_WIDTH
    };
    let target_h = if want_8k {
        TIER_8K_MAX_ENCODE_HEIGHT
    } else {
        DEFAULT_MAX_ENCODE_HEIGHT
    };
    let cap_w = if cap_max_width > 0 {
        (cap_max_width as u32) & !1
    } else {
        width
    };
    let cap_h = if cap_max_height > 0 {
        (cap_max_height as u32) & !1
    } else {
        height
    };
    let max_w = target_w.min(cap_w).max(width);
    let max_h = target_h.min(cap_h).max(height);
    (max_w & !1, max_h & !1)
}

const SPATIAL_AQ_STRENGTH: u32 = 8;

fn max_qp_for_codec(codec: u32) -> NV_ENC_QP {
    if codec == 2 {
        // AV1 uses a 0..=255 quantizer scale.
        NV_ENC_QP {
            qpInterP: 190,
            qpInterB: 190,
            qpIntra: 180,
        }
    } else {
        // H.264 / HEVC use a 0..=51 QP scale; cap maxQP so CBR throttling
        // never collapses small desktop text into QP 40-51 blur.
        NV_ENC_QP {
            qpInterP: 38,
            qpInterB: 38,
            qpIntra: 36,
        }
    }
}

fn adaptive_target_kbps(proposed_kbps: u32, ceiling_kbps: u32, width: u32, height: u32) -> u32 {
    if ceiling_kbps == 0 {
        return proposed_kbps;
    }
    if proposed_kbps >= ceiling_kbps {
        return ceiling_kbps;
    }
    let pixels = u64::from(width) * u64::from(height);
    let resolution_floor = if pixels > 2560 * 1440 {
        8_000
    } else if pixels > 1920 * 1080 {
        6_000
    } else {
        4_000
    };
    let floor = (ceiling_kbps.saturating_mul(75) / 100)
        .max(resolution_floor)
        .min(ceiling_kbps);
    proposed_kbps.clamp(floor, ceiling_kbps)
}

fn configure(
    config: &mut NV_ENC_CONFIG,
    settings: &Settings,
    refs: u32,
    ten_bit: bool,
    yuv444: bool,
) {
    let depth = if ten_bit {
        NV_ENC_BIT_DEPTH::DEPTH_10
    } else {
        NV_ENC_BIT_DEPTH::DEPTH_8
    };
    let color = &settings.color;
    let primaries = NV_ENC_VUI_COLOR_PRIMARIES(color.primaries.into());
    let transfer = NV_ENC_VUI_TRANSFER_CHARACTERISTIC(color.transfer.into());
    let matrix = NV_ENC_VUI_MATRIX_COEFFS(color.matrix.into());
    let full = u32::from(color.range == 2);
    let vui = |v: &mut NV_ENC_CONFIG_H264_VUI_PARAMETERS| {
        v.videoSignalTypePresentFlag = 1;
        v.videoFormat = NV_ENC_VUI_VIDEO_FORMAT::UNSPECIFIED;
        v.videoFullRangeFlag = full;
        v.colourDescriptionPresentFlag = 1;
        v.colourPrimaries = primaries;
        v.transferCharacteristics = transfer;
        v.colourMatrix = matrix;
        v.chromaSampleLocationFlag = u32::from(!yuv444);
        v.chromaSampleLocationTop = 0;
        v.chromaSampleLocationBot = 0;
        v.bitstreamRestrictionFlag = 1;
    };
    // The native stream sends IDRs at startup, on recovery, and during bitrate resets.
    // An unsolicited IDR can briefly lose detail even when the desktop is static.
    config.gopLength = NVENC_INFINITE_GOPLENGTH;
    config.frameIntervalP = 1;
    config.rcParams.rateControlMode = NV_ENC_PARAMS_RC_MODE::CBR;
    config.rcParams.averageBitRate = settings.kbps * 1000;
    config.rcParams.maxBitRate = config.rcParams.averageBitRate;
    // A single-frame budget starves IDRs and sudden desktop motion (Alt-Tab / scrolling),
    // spiking QP and blurring fine text. Allow up to four frame budgets capped at 50 ms
    // of bitrate — pure rate-control headroom with zero lookahead or reorder latency.
    let bitrate = u64::from(config.rcParams.averageBitRate);
    let frames_per_second = u64::from(settings.numerator.div_ceil(settings.denominator));
    let frame_budget = bitrate / frames_per_second;
    let refresh_budget = (bitrate * 4 / frames_per_second).min(bitrate / 20);
    config.rcParams.vbvBufferSize = frame_budget.max(refresh_budget) as u32;
    config.rcParams.vbvInitialDelay = config.rcParams.vbvBufferSize;
    config.rcParams.set_zeroReorderDelay(1);
    config.rcParams.set_enableLookahead(0);
    config.rcParams.lookaheadDepth = 0;
    config.rcParams.set_enableTemporalAQ(0);
    // Intra-frame Spatial AQ shifts bits from flat desktop backgrounds to
    // high-contrast small text and UI edges with zero lookahead/latency penalty.
    config.rcParams.set_enableAQ(1);
    config.rcParams.set_aqStrength(SPATIAL_AQ_STRENGTH);
    config.rcParams.set_enableMaxQP(1);
    config.rcParams.maxQP = max_qp_for_codec(settings.codec);
    config.rcParams.multiPass = settings
        .options
        .multipass
        .unwrap_or(NV_ENC_MULTI_PASS::DISABLED);
    unsafe {
        match settings.codec {
            0 => {
                config.profileGUID = if yuv444 {
                    NV_ENC_H264_PROFILE_HIGH_444_GUID
                } else {
                    NV_ENC_H264_PROFILE_HIGH_GUID
                };
                let h = &mut config.encodeCodecConfig.h264Config;
                if yuv444 {
                    h.chromaFormatIDC = 3;
                }
                h.idrPeriod = NVENC_INFINITE_GOPLENGTH;
                h.set_repeatSPSPPS(1);
                h.set_outputAUD(1);
                h.set_enableFillerDataInsertion(0);
                h.maxNumRefFrames = refs;
                h.numRefL0 = NV_ENC_NUM_REF_FRAMES(1);
                vui(&mut h.h264VUIParameters);
            }
            1 => {
                config.profileGUID = if yuv444 {
                    NV_ENC_HEVC_PROFILE_FREXT_GUID
                } else if ten_bit {
                    NV_ENC_HEVC_PROFILE_MAIN10_GUID
                } else {
                    NV_ENC_HEVC_PROFILE_MAIN_GUID
                };
                let h = &mut config.encodeCodecConfig.hevcConfig;
                h.inputBitDepth = depth;
                h.outputBitDepth = depth;
                if yuv444 {
                    h.set_chromaFormatIDC(3);
                }
                h.idrPeriod = NVENC_INFINITE_GOPLENGTH;
                h.set_repeatSPSPPS(1);
                h.set_outputAUD(1);
                h.set_enableFillerDataInsertion(0);
                h.maxNumRefFramesInDPB = refs;
                h.numRefL0 = NV_ENC_NUM_REF_FRAMES(1);
                vui(&mut h.hevcVUIParameters);
            }
            _ => {
                let a = &mut config.encodeCodecConfig.av1Config;
                a.inputBitDepth = depth;
                a.outputBitDepth = depth;
                if yuv444 {
                    a.set_chromaFormatIDC(3);
                }
                a.idrPeriod = NVENC_INFINITE_GOPLENGTH;
                a.set_repeatSeqHdr(1);
                a.set_enableBitstreamPadding(0);
                a.maxNumRefFramesInDPB = refs;
                a.numFwdRefs = NV_ENC_NUM_REF_FRAMES(1);
                a.colorPrimaries = primaries;
                a.transferCharacteristics = transfer;
                a.matrixCoefficients = matrix;
                a.colorRange = full;
            }
        }
    }
}

impl Encoder {
    pub fn open(texture: &ID3D11Texture2D, settings: &Settings) -> Result<Self> {
        let s = settings;
        let mut desc = Default::default();
        unsafe { texture.GetDesc(&mut desc) };
        let (format, ten_bit, yuv444) = match desc.Format {
            DXGI_FORMAT_NV12 => (NV_ENC_BUFFER_FORMAT::NV12, false, false),
            DXGI_FORMAT_P010 => (NV_ENC_BUFFER_FORMAT::YUV420_10BIT, true, false),
            DXGI_FORMAT_AYUV => (NV_ENC_BUFFER_FORMAT::AYUV, false, true),
            DXGI_FORMAT_R16_UINT => (NV_ENC_BUFFER_FORMAT::YUV444_10BIT, true, true),
            _ => anyhow::bail!("unsupported NVENC desktop surface"),
        };
        ensure!(!ten_bit || s.codec != 0, "10-bit AVC is unsupported");
        let stacked = ten_bit && yuv444;
        let rows = s
            .height
            .checked_mul(if stacked { 3 } else { 1 })
            .context("NVENC surface height overflow")?;
        ensure!(
            (desc.Width, desc.Height) == (s.width, rows),
            "NVENC surface size mismatch"
        );
        ensure!(
            s.codec <= 2
                && s.denominator > 0
                && s.numerator >= s.denominator
                && (100..=500_000).contains(&s.kbps),
            "invalid NVENC settings"
        );
        let driver = mini_nvcodec::require_nvenc().context("loading NVIDIA encoder driver")?;
        // Use the same SDK vintage as the modified Sunshine encoder.
        let version = NvencApiVersion::V13_0;
        ensure!(
            version.supported_by(driver.max_supported_version),
            "driver requires the compatibility encoder"
        );
        let api = driver
            .create_function_list(version)
            .map_err(|e| anyhow::anyhow!("opening NVENC function table: {e:?}"))?;
        let codec = [
            NV_ENC_CODEC_H264_GUID,
            NV_ENC_CODEC_HEVC_GUID,
            NV_ENC_CODEC_AV1_GUID,
        ][s.codec as usize];
        // Default to P2 (matches original PiuLink quality with minimal latency overhead) unless overridden.
        let preset = preset_guid(u32::from(settings.options.preset.unwrap_or(2)));
        let tuning = NV_ENC_TUNING_INFO::ULTRA_LOW_LATENCY;
        unsafe {
            let device = texture.GetDevice()?;
            let mut args: NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS = std::mem::zeroed();
            args.version = version.open_encode_session_ex_params_ver();
            args.apiVersion = version.nvencapi_version();
            let cuda = stacked
                .then(|| cuda::Surface::open(texture, s.width, s.height))
                .transpose()?;
            if let Some(cuda) = &cuda {
                args.deviceType = NV_ENC_DEVICE_TYPE::CUDA;
                args.device = cuda.context;
            } else {
                args.deviceType = NV_ENC_DEVICE_TYPE::DIRECTX;
                args.device = device.as_raw();
            }
            let mut session = null_mut();
            check(
                (api.nvEncOpenEncodeSessionEx
                    .context("missing session API")?)(&mut args, &mut session),
                "open D3D11 session",
            )?;
            let mut encoder = Self {
                api,
                session,
                registered: null_mut(),
                output: null_mut(),
                version,
                buffer_format: format,
                stacked,
                init: std::mem::zeroed(),
                config: std::mem::zeroed(),
                cuda,
                _texture: texture.clone(),
                controller: Controller::new(s.kbps, s.numerator.div_ceil(s.denominator)),
                reference_buffer: 0,
                last_picture: 0,
                last_key: 0,
                invalidated: (0, 0),
            };
            let api = &encoder.api;
            let mut p: NV_ENC_PRESET_CONFIG = std::mem::zeroed();
            p.version = version.preset_config_ver();
            p.presetCfg.version = version.config_ver();
            check(
                (api.nvEncGetEncodePresetConfigEx.unwrap())(session, codec, preset, tuning, &mut p),
                "read low-latency preset",
            )?;
            encoder.config = p.presetCfg;
            let capability = |cap| {
                let mut query: NV_ENC_CAPS_PARAM = std::mem::zeroed();
                query.version = version.caps_param_ver();
                query.capsToQuery = cap;
                let mut value = 0;
                match api.nvEncGetEncodeCaps {
                    Some(get)
                        if get(session, codec, &mut query, &mut value) == NVENCSTATUS::SUCCESS =>
                    {
                        value
                    }
                    _ => 0,
                }
            };
            let supported = |cap| capability(cap) != 0;
            let refs = if !supported(NV_ENC_CAPS::SUPPORT_MULTIPLE_REF_FRAMES) {
                1
            } else if s.refs != 0 {
                s.refs
            } else if s.codec == 2 {
                8
            } else {
                5
            };
            if supported(NV_ENC_CAPS::SUPPORT_REF_PIC_INVALIDATION)
                && api.nvEncInvalidateRefFrames.is_some()
            {
                encoder.reference_buffer = refs;
            }
            ensure!(
                !ten_bit || supported(NV_ENC_CAPS::SUPPORT_10BIT_ENCODE),
                "NVENC 10-bit encoding unsupported"
            );
            ensure!(
                !yuv444 || supported(NV_ENC_CAPS::SUPPORT_YUV444_ENCODE),
                "NVENC 4:4:4 encoding unsupported"
            );
            let request_8k = std::env::var("PIULINK_NVENC_8K")
                .ok()
                .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "on" | "ON"));
            let (max_w, max_h) = resolve_max_encode_dimensions(
                s.width,
                s.height,
                capability(NV_ENC_CAPS::WIDTH_MAX),
                capability(NV_ENC_CAPS::HEIGHT_MAX),
                request_8k,
            );
            configure(&mut encoder.config, s, refs, ten_bit, yuv444);
            let init = &mut encoder.init;
            init.version = version.initialize_params_ver();
            init.encodeGUID = codec;
            init.presetGUID = preset;
            init.encodeWidth = s.width;
            init.encodeHeight = s.height;
            init.darWidth = s.width;
            init.darHeight = s.height;
            init.maxEncodeWidth = max_w;
            init.maxEncodeHeight = max_h;
            init.frameRateNum = s.numerator;
            init.frameRateDen = s.denominator;
            init.enablePTD = 1;
            init.tuningInfo = tuning;
            if let Some(split) = split_mode(s.codec, capability, s.options.split) {
                init.set_splitEncodeMode(split);
            }
            init.encodeConfig = &mut encoder.config;
            let mut result = (api.nvEncInitializeEncoder.unwrap())(session, init);
            if result != NVENCSTATUS::SUCCESS && (max_w > s.width || max_h > s.height) {
                eprintln!(
                    "NVENC: initialize with pre-allocated max {}x{} failed ({result:?}); retrying with active {}x{}",
                    max_w, max_h, s.width, s.height
                );
                init.maxEncodeWidth = s.width;
                init.maxEncodeHeight = s.height;
                result = (api.nvEncInitializeEncoder.unwrap())(session, init);
            }
            // Never retain a self-reference when the Rust value moves.
            init.encodeConfig = null_mut();
            check(result, "initialize encoder")?;
            let mut reg: NV_ENC_REGISTER_RESOURCE = std::mem::zeroed();
            reg.version = version.register_resource_ver();
            reg.width = s.width;
            reg.height = s.height;
            if let Some(cuda) = &encoder.cuda {
                reg.resourceType = NV_ENC_INPUT_RESOURCE_TYPE::CUDADEVICEPTR;
                reg.resourceToRegister = cuda.address as usize as *mut c_void;
                reg.pitch = cuda.pitch.try_into()?;
            } else {
                reg.resourceType = NV_ENC_INPUT_RESOURCE_TYPE::DIRECTX;
                reg.resourceToRegister = texture.as_raw();
            }
            reg.bufferFormat = format;
            check(
                (api.nvEncRegisterResource.unwrap())(session, &mut reg),
                "register encoder texture",
            )?;
            encoder.registered = reg.registeredResource;
            let mut buffer: NV_ENC_CREATE_BITSTREAM_BUFFER = std::mem::zeroed();
            buffer.version = version.create_bitstream_buffer_ver();
            check(
                (api.nvEncCreateBitstreamBuffer.unwrap())(session, &mut buffer),
                "create output buffer",
            )?;
            encoder.output = buffer.bitstreamBuffer;
            eprintln!("NVENC: created encoder preset {}", preset_name(encoder.init.presetGUID));
            Ok(encoder)
        }
    }

    fn apply_rate_params(config: &mut NV_ENC_CONFIG, bps: u32, vbv: u32) {
        config.rcParams.averageBitRate = bps;
        config.rcParams.maxBitRate = bps;
        config.rcParams.vbvBufferSize = vbv;
        config.rcParams.vbvInitialDelay = vbv;
        // At low WAN bitrates (< 6 Mbps), relax maxQP so 2K/4K recovery IDRs
        // actually shrink to fit the bitrate budget instead of blasting 150+ KB
        // frames that cannot complete within the client's partial-frame window.
        config.rcParams.set_enableMaxQP(u32::from(bps >= 6_000_000));
    }

    #[allow(dead_code)]
    pub fn max_encode_dimensions(&self) -> (u32, u32) {
        (self.init.maxEncodeWidth, self.init.maxEncodeHeight)
    }

    #[allow(dead_code)]
    pub fn encode_dimensions(&self) -> (u32, u32) {
        (self.init.encodeWidth, self.init.encodeHeight)
    }

    /// Hot-reconfigures the active NVENC session to `(new_w, new_h)` in <2 ms
    /// with `resetEncoder = 1` and `forceIDR = 1`, emitting a fresh SPS/PPS IDR
    /// frame without tearing down the stream.
    pub fn reconfigure_resolution(
        &mut self,
        new_w: u32,
        new_h: u32,
        new_texture: Option<&ID3D11Texture2D>,
    ) -> Result<()> {
        ensure!(
            new_w >= 64
                && new_h >= 64
                && new_w % 2 == 0
                && new_h % 2 == 0
                && new_w <= self.init.maxEncodeWidth
                && new_h <= self.init.maxEncodeHeight,
            "NVENC dynamic resize {new_w}x{new_h} exceeds pre-allocated envelope {}x{}",
            self.init.maxEncodeWidth,
            self.init.maxEncodeHeight
        );
        if (new_w, new_h) == (self.init.encodeWidth, self.init.encodeHeight)
            && new_texture.is_none()
        {
            return Ok(());
        }
        unsafe {
            let mut next_cuda = None;
            let mut next_registered = null_mut();
            if let Some(texture) = new_texture {
                let mut desc = Default::default();
                texture.GetDesc(&mut desc);
                let rows = new_h
                    .checked_mul(if self.stacked { 3 } else { 1 })
                    .context("NVENC resized surface height overflow")?;
                ensure!(
                    (desc.Width, desc.Height) == (new_w, rows),
                    "NVENC resized surface mismatch: got {}x{}, expected {}x{}",
                    desc.Width,
                    desc.Height,
                    new_w,
                    rows
                );
                let cuda_surface = self
                    .stacked
                    .then(|| cuda::Surface::open(texture, new_w, new_h))
                    .transpose()?;
                let mut reg: NV_ENC_REGISTER_RESOURCE = std::mem::zeroed();
                reg.version = self.version.register_resource_ver();
                reg.width = new_w;
                reg.height = new_h;
                if let Some(cuda) = &cuda_surface {
                    reg.resourceType = NV_ENC_INPUT_RESOURCE_TYPE::CUDADEVICEPTR;
                    reg.resourceToRegister = cuda.address as usize as *mut c_void;
                    reg.pitch = cuda.pitch.try_into()?;
                } else {
                    reg.resourceType = NV_ENC_INPUT_RESOURCE_TYPE::DIRECTX;
                    reg.resourceToRegister = texture.as_raw();
                }
                reg.bufferFormat = self.buffer_format;
                check(
                    (self.api.nvEncRegisterResource.unwrap())(self.session, &mut reg),
                    "register resized encoder texture",
                )?;
                next_registered = reg.registeredResource;
                next_cuda = cuda_surface;
            }

            let mut next_init = self.init;
            next_init.encodeWidth = new_w;
            next_init.encodeHeight = new_h;
            next_init.darWidth = new_w;
            next_init.darHeight = new_h;
            let mut next_config = self.config;
            let mut args: NV_ENC_RECONFIGURE_PARAMS = std::mem::zeroed();
            args.version = self.version.reconfigure_params_ver();
            args.reInitEncodeParams = next_init;
            args.reInitEncodeParams.encodeConfig = &mut next_config;
            args.set_resetEncoder(1);
            args.set_forceIDR(1);
            let status = (self.api.nvEncReconfigureEncoder.unwrap())(self.session, &mut args);
            if status != NVENCSTATUS::SUCCESS {
                if !next_registered.is_null() {
                    let _ = (self.api.nvEncUnregisterResource.unwrap())(
                        self.session,
                        next_registered,
                    );
                }
                check(status, "reconfigure encoder resolution")?;
            }

            if let Some(texture) = new_texture {
                if !self.registered.is_null() {
                    let _ = (self.api.nvEncUnregisterResource.unwrap())(
                        self.session,
                        self.registered,
                    );
                }
                self.registered = next_registered;
                self.cuda = next_cuda;
                self._texture = texture.clone();
            }
            next_init.encodeConfig = null_mut();
            self.init = next_init;
            self.config = next_config;
            self.invalidated = (0, 0);
            Ok(())
        }
    }

    pub fn set_rate(&mut self, change: RateChange) -> bool {
        let rc = self.config.rcParams;
        self.controller.change_rate(
            change,
            rc.averageBitRate,
            rc.vbvBufferSize,
            true,
            |bps, vbv| unsafe {
                let mut next = self.config;
                Self::apply_rate_params(&mut next, bps, vbv);
                let mut reconfigure = |reset_idr: bool| {
                    let mut args: NV_ENC_RECONFIGURE_PARAMS = std::mem::zeroed();
                    args.version = self.version.reconfigure_params_ver();
                    args.reInitEncodeParams = self.init;
                    args.reInitEncodeParams.encodeConfig = &mut next;
                    if reset_idr {
                        args.set_resetEncoder(1);
                        args.set_forceIDR(1);
                    }
                    (self.api.nvEncReconfigureEncoder.unwrap())(self.session, &mut args)
                };
                // Apply live bitrate/VBV changes seamlessly without forcing an IDR burst
                // during congestion; fall back to reset+IDR only if the driver declines.
                let mut status = reconfigure(false);
                if status != NVENCSTATUS::SUCCESS {
                    status = reconfigure(true);
                }
                if status != NVENCSTATUS::SUCCESS {
                    eprintln!("NVENC reconfigure declined: {}", status.0);
                    return false;
                }
                self.config = next;
                true
            },
        )
    }

    pub fn target_kbps(&self) -> u32 {
        self.config.rcParams.averageBitRate / 1000
    }

    pub fn can_force_idr(&self, frame: u64, minimum_gap: u64) -> bool {
        self.last_key == 0 || frame.saturating_sub(self.last_key) >= minimum_gap
    }

    pub fn supports_invalidation(&self) -> bool {
        self.reference_buffer > 1
    }

    pub fn invalidate(&mut self, first: u64, last: u64) -> Option<bool> {
        // Only timestamps from this encoder's current reference chain are valid.
        if !self.supports_invalidation() || first <= self.last_key || last > self.last_picture {
            return None;
        }
        let submit = self.api.nvEncInvalidateRefFrames?;
        piulink_stream_rate::invalidate_references(
            first,
            last,
            self.last_picture,
            self.reference_buffer,
            &mut self.invalidated,
            |timestamp| unsafe { submit(self.session, timestamp) == NVENCSTATUS::SUCCESS },
        )
    }

    pub fn observe(&mut self, bytes: usize, qp: u32, idr: bool) -> Option<u32> {
        let target = self.controller.observe(bytes as u64, qp, idr)?;
        let clamped = adaptive_target_kbps(
            target,
            self.controller.ceiling_kbps(),
            self.init.encodeWidth,
            self.init.encodeHeight,
        );
        if clamped == self.target_kbps() {
            return None;
        }
        self.set_rate(RateChange::Adaptive(clamped))
            .then(|| self.target_kbps())
    }

    pub fn encode(&mut self, frame: u64, idr: bool) -> Result<(Vec<u8>, bool, u32)> {
        if let Some(cuda) = &mut self.cuda {
            cuda.synchronize()?;
        }
        unsafe {
            let api = &self.api;
            let mut mapped: NV_ENC_MAP_INPUT_RESOURCE = std::mem::zeroed();
            mapped.version = self.version.map_input_resource_ver();
            mapped.registeredResource = self.registered;
            check(
                (api.nvEncMapInputResource.unwrap())(self.session, &mut mapped),
                "map encoder texture",
            )?;
            let mut pic: NV_ENC_PIC_PARAMS = std::mem::zeroed();
            pic.version = self.version.pic_params_ver();
            pic.inputWidth = self.init.encodeWidth;
            pic.inputHeight = self.init.encodeHeight;
            pic.inputBuffer = mapped.mappedResource;
            pic.outputBitstream = self.output;
            pic.bufferFmt = mapped.mappedBufferFmt;
            pic.pictureStruct = NV_ENC_PIC_STRUCT::FRAME;
            pic.inputTimeStamp = frame;
            pic.frameIdx = frame as u32;
            if idr {
                pic.encodePicFlags = NV_ENC_PIC_FLAG_FORCEIDR | NV_ENC_PIC_FLAG_OUTPUT_SPSPPS;
            }
            let result: Result<_> = (|| {
                check(
                    (api.nvEncEncodePicture.unwrap())(self.session, &mut pic),
                    "encode frame",
                )?;
                let mut lock: NV_ENC_LOCK_BITSTREAM = std::mem::zeroed();
                lock.version = self.version.lock_bitstream_ver();
                lock.outputBitstream = self.output;
                check(
                    (api.nvEncLockBitstream.unwrap())(self.session, &mut lock),
                    "read encoded frame",
                )?;
                let data = if lock.bitstreamBufferPtr.is_null() || lock.bitstreamSizeInBytes == 0 {
                    None
                } else {
                    Some(
                        std::slice::from_raw_parts(
                            lock.bitstreamBufferPtr.cast::<u8>(),
                            lock.bitstreamSizeInBytes as usize,
                        )
                        .to_vec(),
                    )
                };
                check(
                    (api.nvEncUnlockBitstream.unwrap())(self.session, self.output),
                    "release output buffer",
                )?;
                Ok((
                    data.context("empty encoded frame")?,
                    lock.pictureType == NV_ENC_PIC_TYPE::IDR,
                    lock.frameAvgQP,
                ))
            })();
            let unmapped =
                (api.nvEncUnmapInputResource.unwrap())(self.session, mapped.mappedResource);
            let encoded = result?;
            check(unmapped, "unmap encoder texture")?;
            self.last_picture = frame;
            if encoded.1 {
                self.last_key = frame;
                self.invalidated = (0, 0);
            }
            Ok(encoded)
        }
    }
}

fn split_mode(
    codec: u32,
    capability: impl FnOnce(NV_ENC_CAPS) -> i32,
    split: Option<u32>,
) -> Option<u32> {
    if codec == 0 || capability(NV_ENC_CAPS::NUM_ENCODER_ENGINES) <= 1 {
        return None;
    }
    Some(split.unwrap_or(NV_ENC_SPLIT_AUTO_MODE))
}

#[cfg(test)]
mod tuning_tests {
    use super::*;

    #[test]
    fn streaming_codecs_leave_idrs_to_startup_and_recovery() {
        for codec in 0..=2 {
            let settings = Settings {
                codec,
                width: 1920,
                height: 1080,
                numerator: 120,
                denominator: 1,
                kbps: 10_500,
                refs: 5,
                color: CodecColor {
                    primaries: 1,
                    transfer: 1,
                    matrix: 1,
                    range: 1,
                    swscale: 0,
                },
                options: Tuning::default(),
            };
            let mut config: NV_ENC_CONFIG = unsafe { std::mem::zeroed() };
            configure(&mut config, &settings, settings.refs, false, false);
            assert_eq!(config.gopLength, NVENC_INFINITE_GOPLENGTH);
            assert_eq!(config.frameIntervalP, 1);
            let idr_period = unsafe {
                match codec {
                    0 => config.encodeCodecConfig.h264Config.idrPeriod,
                    1 => config.encodeCodecConfig.hevcConfig.idrPeriod,
                    2 => config.encodeCodecConfig.av1Config.idrPeriod,
                    _ => unreachable!(),
                }
            };
            assert_eq!(idr_period, NVENC_INFINITE_GOPLENGTH);
        }
    }

    #[test]
    fn legacy_nvenc_tuning_maps_to_sdk_values_and_respects_encoder_count() {
        for (name, code) in [
            ("disabled", NV_ENC_MULTI_PASS::DISABLED),
            (
                "quarter_res",
                NV_ENC_MULTI_PASS::TWO_PASS_QUARTER_RESOLUTION,
            ),
            ("full_res", NV_ENC_MULTI_PASS::TWO_PASS_FULL_RESOLUTION),
        ] {
            assert_eq!(Tuning::read(None, Some(name), None).multipass, Some(code));
        }
        let split = Tuning::read(None, None, Some("enabled")).split;
        assert_eq!(
            split_mode(0, |_| panic!("AVC has no split capability"), split),
            None
        );
        assert_eq!(split_mode(1, |_| 1, split), None);
        assert_eq!(
            split_mode(
                2,
                |cap| {
                    assert_eq!(cap, NV_ENC_CAPS::NUM_ENCODER_ENGINES);
                    2
                },
                split
            ),
            Some(NV_ENC_SPLIT_AUTO_FORCED_MODE),
        );
    }

    #[test]
    fn rate_reconfigure_keeps_vbv_initial_delay_within_vbv_buffer_size() {
        let mut config: NV_ENC_CONFIG = unsafe { std::mem::zeroed() };
        Encoder::apply_rate_params(&mut config, 60_000_000, 1_500_000);
        assert_eq!(config.rcParams.averageBitRate, 60_000_000);
        assert_eq!(config.rcParams.maxBitRate, 60_000_000);
        assert_eq!(config.rcParams.vbvBufferSize, 1_500_000);
        assert_eq!(config.rcParams.vbvInitialDelay, 1_500_000);

        Encoder::apply_rate_params(&mut config, 10_000_000, 250_000);
        assert_eq!(config.rcParams.averageBitRate, 10_000_000);
        assert_eq!(config.rcParams.maxBitRate, 10_000_000);
        assert_eq!(config.rcParams.vbvBufferSize, 250_000);
        assert_eq!(config.rcParams.vbvInitialDelay, 250_000);
    }

    #[test]
    fn desktop_sharpness_enables_spatial_aq_caps_max_qp_and_keeps_zero_latency() {
        for (codec, expected_i, expected_p) in [(0, 36, 38), (1, 36, 38), (2, 180, 190)] {
            let settings = Settings {
                codec,
                width: 2560,
                height: 1440,
                numerator: 120,
                denominator: 1,
                kbps: 10_188,
                refs: 5,
                color: CodecColor {
                    primaries: 1,
                    transfer: 13,
                    matrix: 1,
                    range: 1,
                    swscale: 0,
                },
                options: Tuning::default(),
            };
            let mut config: NV_ENC_CONFIG = unsafe { std::mem::zeroed() };
            configure(&mut config, &settings, settings.refs, false, false);
            assert_eq!(config.frameIntervalP, 1);
            assert_eq!(config.rcParams.zeroReorderDelay(), 1);
            assert_eq!(config.rcParams.enableLookahead(), 0);
            assert_eq!(config.rcParams.lookaheadDepth, 0);
            assert_eq!(config.rcParams.enableTemporalAQ(), 0);
            assert_eq!(config.rcParams.enableAQ(), 1);
            assert_eq!(config.rcParams.aqStrength(), SPATIAL_AQ_STRENGTH);
            assert_eq!(config.rcParams.enableMaxQP(), 1);
            assert_eq!(config.rcParams.maxQP.qpIntra, expected_i);
            assert_eq!(config.rcParams.maxQP.qpInterP, expected_p);
            assert_eq!(config.rcParams.maxQP.qpInterB, expected_p);
        }
    }

    #[test]
    fn adaptive_bitrate_floor_preserves_desktop_text_readability() {
        // 1080p: 75% of 10_188 = 7_641 (> 4_000 floor)
        assert_eq!(adaptive_target_kbps(6_112, 10_188, 1920, 1080), 7_641);
        // 1440p at 7_000 ceiling: 75% = 5_250, raised to 6_000 resolution floor
        assert_eq!(adaptive_target_kbps(4_200, 7_000, 2560, 1440), 6_000);
        // 4K at 10_188 ceiling: 75% = 7_641, raised to 8_000 resolution floor
        assert_eq!(adaptive_target_kbps(6_112, 10_188, 3840, 2160), 8_000);
        // Never exceeds the configured ceiling
        assert_eq!(adaptive_target_kbps(3_000, 5_000, 3840, 2160), 5_000);
        // Recovery back to ceiling passes through immediately
        assert_eq!(adaptive_target_kbps(10_188, 10_188, 3840, 2160), 10_188);
    }

    #[test]
    fn nvenc_max_encode_envelope_preallocates_4k_and_8k_tiers() {
        // Default 1080p stream pre-allocates 4096x2304 when GPU supports >= 4K.
        assert_eq!(
            resolve_max_encode_dimensions(1920, 1080, 8192, 8192, false),
            (4096, 2304)
        );
        // 8K tier explicitly requested pre-allocates 7680x4320 when GPU supports it.
        assert_eq!(
            resolve_max_encode_dimensions(1920, 1080, 8192, 8192, true),
            (7680, 4320)
        );
        // 8K tier automatically enabled if initial stream exceeds 4096x2304.
        assert_eq!(
            resolve_max_encode_dimensions(5120, 2880, 8192, 8192, false),
            (7680, 4320)
        );
        // Clamps to GPU reported caps without dropping below active stream size.
        assert_eq!(
            resolve_max_encode_dimensions(1920, 1080, 4096, 2160, true),
            (4096, 2160)
        );
        // Unknown GPU caps (<= 0) fall back conservatively to active stream size,
        // even when 8K tier is requested.
        assert_eq!(
            resolve_max_encode_dimensions(2560, 1600, 0, 0, false),
            (2560, 1600)
        );
        assert_eq!(
            resolve_max_encode_dimensions(2560, 1600, 0, -1, true),
            (2560, 1600)
        );
        // Mixed known/unknown caps clamp known axis without exceeding cap and keep active on unknown axis.
        assert_eq!(
            resolve_max_encode_dimensions(1920, 1080, 2560, 0, false),
            (2560, 1080)
        );
    }
}
