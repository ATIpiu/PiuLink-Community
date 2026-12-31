#![allow(non_camel_case_types, non_snake_case, dead_code)]

use super::nvenc::Settings;
use anyhow::{bail, ensure, Context, Result};
use piulink_stream_rate::RateChange;
use std::{
    ffi::{c_void, CString, OsStr},
    os::windows::ffi::OsStrExt,
    path::PathBuf,
    ptr::null_mut,
    slice,
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::{s, Interface, PCWSTR},
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        Graphics::{
            Direct3D11::{
                ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
                D3D11_BIND_DECODER, D3D11_BIND_RENDER_TARGET, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_DEFAULT,
            },
            Dxgi::Common::{
                DXGI_FORMAT, DXGI_FORMAT_NV12, DXGI_FORMAT_P010, DXGI_SAMPLE_DESC,
            },
        },
        System::LibraryLoader::{
            GetProcAddress, LoadLibraryExW, LoadLibraryW, LOAD_WITH_ALTERED_SEARCH_PATH,
        },
    },
};

// ---------------------------------------------------------------------------
// Intel oneVPL 2.17.0 C ABI types & constants (verified against pinned headers)
// ---------------------------------------------------------------------------

type mfxStatus = i32;
type mfxHDL = *mut c_void;
type mfxMemId = *mut c_void;
type mfxSession = *mut c_void;
type mfxLoader = *mut c_void;
type mfxConfig = *mut c_void;
type mfxSyncPoint = *mut c_void;

const MFX_ERR_NONE: mfxStatus = 0;
const MFX_ERR_UNSUPPORTED: mfxStatus = -3;
const MFX_ERR_MORE_DATA: mfxStatus = -10;
const MFX_ERR_MORE_SURFACE: mfxStatus = -11;
const MFX_ERR_DEVICE_LOST: mfxStatus = -13;
const MFX_ERR_INCOMPATIBLE_VIDEO_PARAM: mfxStatus = -14;
const MFX_WRN_IN_EXECUTION: mfxStatus = 1;
const MFX_WRN_DEVICE_BUSY: mfxStatus = 2;

const MFX_VARIANT_VERSION: u16 = 256 + 1; // MFX_STRUCT_VERSION(1, 1)
const MFX_VARIANT_TYPE_U32: u32 = 5;
const MFX_IMPL_TYPE_HARDWARE: u32 = 2;
const MFX_ACCEL_MODE_VIA_D3D11: u32 = 0x300;
const MFX_HANDLE_D3D11_DEVICE: i32 = 3;
const MFX_IOPATTERN_IN_VIDEO_MEMORY: u16 = 1;
const MFX_MEMTYPE_VIDEO_MEMORY_DECODER_TARGET: u16 = 0x10;

const MFX_CODEC_AVC: u32 = 0x2043_5641;
const MFX_CODEC_HEVC: u32 = 0x4356_4548;
const MFX_CODEC_AV1: u32 = 0x2031_5641;
const MFX_FOURCC_NV12: u32 = 0x3231_564e;
const MFX_FOURCC_P010: u32 = 0x3031_3050;
const MFX_CHROMAFORMAT_YUV420: u16 = 1;
const MFX_PICSTRUCT_PROGRESSIVE: u16 = 1;

const MFX_PROFILE_AVC_HIGH: u16 = 100;
const MFX_PROFILE_AVC_CONSTRAINED_BASELINE: u16 = 578;
const MFX_PROFILE_HEVC_MAIN: u16 = 1;
const MFX_PROFILE_HEVC_MAIN10: u16 = 2;
const MFX_PROFILE_AV1_MAIN: u16 = 1;

const MFX_RATECONTROL_CBR: u16 = 1;
const MFX_CODINGOPTION_ON: u16 = 0x10;
const MFX_CODINGOPTION_OFF: u16 = 0x20;
const MFX_TARGETUSAGE_BEST_QUALITY: u16 = 1;
const MFX_TARGETUSAGE_BALANCED: u16 = 4;
const MFX_TARGETUSAGE_BEST_SPEED: u16 = 7;

const MFX_FRAMETYPE_I: u16 = 0x0001;
const MFX_FRAMETYPE_REF: u16 = 0x0040;
const MFX_FRAMETYPE_IDR: u16 = 0x0080;

const MFX_EXTBUFF_CODING_OPTION: u32 = 0x504f_4443;
const MFX_EXTBUFF_CODING_OPTION2: u32 = 0x324f_4443;
const MFX_EXTBUFF_CODING_OPTION3: u32 = 0x334f_4443;
const MFX_EXTBUFF_VIDEO_SIGNAL_INFO: u32 = 0x4e49_5356;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct mfxVariant {
    version: u16,
    _pad0: u16,
    variant_type: u32,
    data: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct mfxExtBuffer {
    buffer_id: u32,
    buffer_sz: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct mfxFrameInfo {
    reserved: [u32; 4],
    reserved4: u16,
    bit_depth_luma: u16,
    bit_depth_chroma: u16,
    shift: u16,
    frame_id: [u16; 4],
    fourcc: u32,
    width: u16,
    height: u16,
    crop_x: u16,
    crop_y: u16,
    crop_w: u16,
    crop_h: u16,
    frame_rate_ext_n: u32,
    frame_rate_ext_d: u32,
    reserved3: u16,
    aspect_ratio_w: u16,
    aspect_ratio_h: u16,
    pic_struct: u16,
    chroma_format: u16,
    reserved2: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct mfxInfoMFX {
    reserved: [u32; 7],
    low_power: u16,
    brc_param_multiplier: u16,
    frame_info: mfxFrameInfo,
    codec_id: u32,
    codec_profile: u16,
    codec_level: u16,
    num_thread: u16,
    target_usage: u16,
    gop_pic_size: u16,
    gop_ref_dist: u16,
    gop_opt_flag: u16,
    idr_interval: u16,
    rate_control_method: u16,
    initial_delay_in_kb: u16,
    buffer_size_in_kb: u16,
    target_kbps: u16,
    max_kbps: u16,
    num_slice: u16,
    num_ref_frame: u16,
    encoded_order: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct mfxVideoParam {
    alloc_id: u32,
    reserved: [u32; 2],
    reserved3: u16,
    async_depth: u16,
    mfx: mfxInfoMFX,
    // mfxInfoMFX is 136 bytes at offset 16 (ends at 152); union mfx/vpp occupies 168 bytes (ends at 184).
    _union_tail: [u8; 32],
    protected: u16,
    io_pattern: u16,
    _pad0: u32,
    ext_param: *mut *mut mfxExtBuffer,
    num_ext_param: u16,
    reserved2: u16,
    _pad1: u32,
}

impl Default for mfxVideoParam {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct mfxFrameData {
    ext_param: *mut *mut mfxExtBuffer,
    num_ext_param: u16,
    reserved: [u16; 9],
    mem_type: u16,
    pitch_high: u16,
    time_stamp: u64,
    frame_order: u32,
    locked: u16,
    pitch_low: u16,
    plane0: *mut u8,
    plane1: *mut u8,
    plane2: *mut u8,
    plane3: *mut u8,
    mem_id: mfxMemId,
    corrupted: u16,
    data_flag: u16,
    _pad0: u32,
}

impl Default for mfxFrameData {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct mfxFrameSurface1 {
    frame_interface: *mut c_void,
    reserved: [u32; 2],
    info: mfxFrameInfo,
    _pad0: u32,
    data: mfxFrameData,
}

impl Default for mfxFrameSurface1 {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct mfxBitstream {
    encrypted_data: *mut c_void,
    ext_param: *mut *mut mfxExtBuffer,
    num_ext_param: u16,
    reserved: [u16; 3],
    decode_time_stamp: i64,
    time_stamp: u64,
    data: *mut u8,
    data_offset: u32,
    data_length: u32,
    max_length: u32,
    pic_struct: u16,
    frame_type: u16,
    data_flag: u16,
    reserved2: u16,
    _pad0: u32,
}

impl Default for mfxBitstream {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct mfxEncodeCtrl {
    header: mfxExtBuffer,
    reserved: [u32; 4],
    reserved1: u16,
    mfx_param: u16,
    skip_frame: u16,
    qp: u16,
    frame_type: u16,
    num_ext_param: u16,
    num_payload: u16,
    reserved2: u16,
    ext_param: *mut *mut mfxExtBuffer,
    payload: *mut *mut c_void,
}

impl Default for mfxEncodeCtrl {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct mfxFrameAllocRequest {
    alloc_id: u32,
    reserved: [u32; 3],
    info: mfxFrameInfo,
    alloc_type: u16,
    num_frame_min: u16,
    num_frame_suggested: u16,
    reserved2: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct mfxFrameAllocResponse {
    alloc_id: u32,
    reserved: [u32; 3],
    mids: *mut mfxMemId,
    num_frame_actual: u16,
    reserved2: [u16; 3],
}

impl Default for mfxFrameAllocResponse {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct mfxHDLPair {
    first: mfxHDL,
    second: mfxHDL,
}

#[repr(C)]
struct mfxFrameAllocator {
    reserved: [u32; 4],
    pthis: mfxHDL,
    alloc: unsafe extern "C" fn(
        mfxHDL,
        *mut mfxFrameAllocRequest,
        *mut mfxFrameAllocResponse,
    ) -> mfxStatus,
    lock: unsafe extern "C" fn(mfxHDL, mfxMemId, *mut mfxFrameData) -> mfxStatus,
    unlock: unsafe extern "C" fn(mfxHDL, mfxMemId, *mut mfxFrameData) -> mfxStatus,
    get_hdl: unsafe extern "C" fn(mfxHDL, mfxMemId, *mut mfxHDL) -> mfxStatus,
    free: unsafe extern "C" fn(mfxHDL, *mut mfxFrameAllocResponse) -> mfxStatus,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct mfxExtCodingOption {
    header: mfxExtBuffer,
    _pad_before_cavlc: [u8; 16],
    cavlc: u16,
    _pad_before_hrd: [u8; 8],
    nal_hrd_conformance: u16,
    _pad_before_aud: [u8; 20],
    au_delimiter: u16,
    _pad_before_sei: u16,
    pic_timing_sei: u16,
    _tail: u16,
}

impl Default for mfxExtCodingOption {
    fn default() -> Self {
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.header = mfxExtBuffer {
            buffer_id: MFX_EXTBUFF_CODING_OPTION,
            buffer_sz: std::mem::size_of::<Self>() as u32,
        };
        s
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct mfxExtCodingOption2 {
    header: mfxExtBuffer,
    _pad_before_la: [u8; 22],
    look_ahead_depth: u16,
    _pad_before_pps: u16,
    repeat_pps: u16,
    b_ref_type: u16,
    _tail: [u8; 30],
}

impl Default for mfxExtCodingOption2 {
    fn default() -> Self {
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.header = mfxExtBuffer {
            buffer_id: MFX_EXTBUFF_CODING_OPTION2,
            buffer_sz: std::mem::size_of::<Self>() as u32,
        };
        s
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct mfxExtCodingOption3 {
    header: mfxExtBuffer,
    _pad_before_low_delay: [u8; 158],
    low_delay_brc: u16,
    _tail: [u8; 344],
}

impl Default for mfxExtCodingOption3 {
    fn default() -> Self {
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.header = mfxExtBuffer {
            buffer_id: MFX_EXTBUFF_CODING_OPTION3,
            buffer_sz: std::mem::size_of::<Self>() as u32,
        };
        s
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct mfxExtVideoSignalInfo {
    header: mfxExtBuffer,
    video_format: u16,
    video_full_range: u16,
    colour_description_present: u16,
    colour_primaries: u16,
    transfer_characteristics: u16,
    matrix_coefficients: u16,
}

impl Default for mfxExtVideoSignalInfo {
    fn default() -> Self {
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.header = mfxExtBuffer {
            buffer_id: MFX_EXTBUFF_VIDEO_SIGNAL_INFO,
            buffer_sz: std::mem::size_of::<Self>() as u32,
        };
        s
    }
}

// ---------------------------------------------------------------------------
// Dynamic libvpl.dll loader
// ---------------------------------------------------------------------------

struct VplApi {
    module: HMODULE,
    load: unsafe extern "C" fn() -> mfxLoader,
    unload: unsafe extern "C" fn(mfxLoader),
    create_config: unsafe extern "C" fn(mfxLoader) -> mfxConfig,
    set_config_filter_property:
        unsafe extern "C" fn(mfxConfig, *const u8, mfxVariant) -> mfxStatus,
    create_session: unsafe extern "C" fn(mfxLoader, u32, *mut mfxSession) -> mfxStatus,
    close: unsafe extern "C" fn(mfxSession) -> mfxStatus,
    core_set_handle: unsafe extern "C" fn(mfxSession, i32, mfxHDL) -> mfxStatus,
    core_set_frame_allocator:
        unsafe extern "C" fn(mfxSession, *mut mfxFrameAllocator) -> mfxStatus,
    core_sync_operation: unsafe extern "C" fn(mfxSession, mfxSyncPoint, u32) -> mfxStatus,
    encode_init: unsafe extern "C" fn(mfxSession, *mut mfxVideoParam) -> mfxStatus,
    encode_reset: unsafe extern "C" fn(mfxSession, *mut mfxVideoParam) -> mfxStatus,
    encode_close: unsafe extern "C" fn(mfxSession) -> mfxStatus,
    encode_frame_async: unsafe extern "C" fn(
        mfxSession,
        *mut mfxEncodeCtrl,
        *mut mfxFrameSurface1,
        *mut mfxBitstream,
        *mut mfxSyncPoint,
    ) -> mfxStatus,
}

impl Drop for VplApi {
    fn drop(&mut self) {
        if !self.module.is_invalid() {
            unsafe {
                let _ = FreeLibrary(self.module);
            }
        }
    }
}

fn wide_os(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

fn load_vpl_module() -> Result<HMODULE> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("vendor").join("libvpl.dll"));
            candidates.push(dir.join("libvpl.dll"));
        }
    }
    for path in &candidates {
        if path.is_file() {
            let wide = wide_os(path.as_os_str());
            if let Ok(module) = unsafe {
                LoadLibraryExW(PCWSTR(wide.as_ptr()), None, LOAD_WITH_ALTERED_SEARCH_PATH)
            } {
                if !module.is_invalid() {
                    return Ok(module);
                }
            }
        }
    }
    let fallback = wide_os(OsStr::new("libvpl.dll"));
    unsafe { LoadLibraryW(PCWSTR(fallback.as_ptr())) }.context("loading libvpl.dll")
}

impl VplApi {
    fn load() -> Result<Self> {
        let module = load_vpl_module()?;
        macro_rules! sym {
            ($name:literal) => {{
                let Some(ptr) = (unsafe { GetProcAddress(module, s!($name)) }) else {
                    unsafe {
                        let _ = FreeLibrary(module);
                    }
                    bail!("libvpl.dll missing symbol {}", $name);
                };
                unsafe { std::mem::transmute(ptr) }
            }};
        }
        Ok(Self {
            module,
            load: sym!("MFXLoad"),
            unload: sym!("MFXUnload"),
            create_config: sym!("MFXCreateConfig"),
            set_config_filter_property: sym!("MFXSetConfigFilterProperty"),
            create_session: sym!("MFXCreateSession"),
            close: sym!("MFXClose"),
            core_set_handle: sym!("MFXVideoCORE_SetHandle"),
            core_set_frame_allocator: sym!("MFXVideoCORE_SetFrameAllocator"),
            core_sync_operation: sym!("MFXVideoCORE_SyncOperation"),
            encode_init: sym!("MFXVideoENCODE_Init"),
            encode_reset: sym!("MFXVideoENCODE_Reset"),
            encode_close: sym!("MFXVideoENCODE_Close"),
            encode_frame_async: sym!("MFXVideoENCODE_EncodeFrameAsync"),
        })
    }
}

// ---------------------------------------------------------------------------
// Custom D3D11 mfxFrameAllocator for zero-copy GPU video memory surfaces
// ---------------------------------------------------------------------------

struct D3d11AllocBatch {
    textures: Vec<ID3D11Texture2D>,
    pairs: Vec<Box<mfxHDLPair>>,
    mids: Vec<mfxMemId>,
}

struct D3d11AllocatorState {
    device: ID3D11Device,
    batches: Vec<D3d11AllocBatch>,
}

fn fourcc_to_dxgi(fourcc: u32) -> Option<DXGI_FORMAT> {
    match fourcc {
        MFX_FOURCC_NV12 => Some(DXGI_FORMAT_NV12),
        MFX_FOURCC_P010 => Some(DXGI_FORMAT_P010),
        _ => None,
    }
}

unsafe extern "C" fn alloc_frames(
    pthis: mfxHDL,
    request: *mut mfxFrameAllocRequest,
    response: *mut mfxFrameAllocResponse,
) -> mfxStatus {
    if pthis.is_null() || request.is_null() || response.is_null() {
        return MFX_ERR_UNSUPPORTED;
    }
    let state = &mut *(pthis as *mut D3d11AllocatorState);
    let req = &*request;
    let Some(format) = fourcc_to_dxgi(req.info.fourcc) else {
        return MFX_ERR_UNSUPPORTED;
    };
    let count = usize::from(req.num_frame_suggested.max(req.num_frame_min).max(1));
    let desc = D3D11_TEXTURE2D_DESC {
        Width: u32::from(req.info.width).max(16),
        Height: u32::from(req.info.height).max(16),
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_DECODER.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut textures = Vec::with_capacity(count);
    let mut pairs = Vec::with_capacity(count);
    let mut mids = Vec::with_capacity(count);
    for _ in 0..count {
        let mut tex: Option<ID3D11Texture2D> = None;
        if state.device.CreateTexture2D(&desc, None, Some(&mut tex)).is_err() {
            return MFX_ERR_UNSUPPORTED;
        }
        let Some(tex) = tex else {
            return MFX_ERR_UNSUPPORTED;
        };
        let pair = Box::new(mfxHDLPair {
            first: tex.as_raw(),
            second: null_mut(),
        });
        let mid = (&*pair as *const mfxHDLPair) as mfxMemId;
        textures.push(tex);
        pairs.push(pair);
        mids.push(mid);
    }
    let mids_ptr = mids.as_mut_ptr();
    state.batches.push(D3d11AllocBatch {
        textures,
        pairs,
        mids,
    });
    (*response).alloc_id = req.alloc_id;
    (*response).mids = mids_ptr;
    (*response).num_frame_actual = count as u16;
    MFX_ERR_NONE
}

unsafe extern "C" fn lock_frame(
    _pthis: mfxHDL,
    _mid: mfxMemId,
    _ptr: *mut mfxFrameData,
) -> mfxStatus {
    MFX_ERR_UNSUPPORTED
}

unsafe extern "C" fn unlock_frame(
    _pthis: mfxHDL,
    _mid: mfxMemId,
    _ptr: *mut mfxFrameData,
) -> mfxStatus {
    MFX_ERR_UNSUPPORTED
}

unsafe extern "C" fn get_hdl_frame(
    _pthis: mfxHDL,
    mid: mfxMemId,
    handle: *mut mfxHDL,
) -> mfxStatus {
    if mid.is_null() || handle.is_null() {
        return MFX_ERR_UNSUPPORTED;
    }
    *(handle as *mut mfxHDLPair) = *(mid as *const mfxHDLPair);
    MFX_ERR_NONE
}

unsafe extern "C" fn free_frames(
    pthis: mfxHDL,
    response: *mut mfxFrameAllocResponse,
) -> mfxStatus {
    if pthis.is_null() || response.is_null() {
        return MFX_ERR_NONE;
    }
    let state = &mut *(pthis as *mut D3d11AllocatorState);
    let mids_ptr = (*response).mids;
    if !mids_ptr.is_null() {
        state
            .batches
            .retain(|batch| batch.mids.as_ptr() as *mut mfxMemId != mids_ptr);
    }
    MFX_ERR_NONE
}

// ---------------------------------------------------------------------------
// QSV tuning & parameter helpers
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tuning {
    pub preset: String,
    pub low_power: bool,
    pub cavlc: Option<bool>,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            preset: "veryfast".to_owned(),
            low_power: true,
            cavlc: None,
        }
    }
}

impl Tuning {
    pub fn from_env() -> Self {
        let mut t = Self::default();
        if let Ok(v) = std::env::var("PIULINK_CAPTURE_QSV_PRESET") {
            if !v.is_empty() {
                t.preset = v;
            }
        }
        if let Ok(v) = std::env::var("PIULINK_CAPTURE_QSV_LOW_POWER") {
            if !v.is_empty() {
                t.low_power = v == "1" || v.eq_ignore_ascii_case("true");
            }
        }
        if let Ok(v) = std::env::var("PIULINK_CAPTURE_QSV_CAVLC") {
            if !v.is_empty() {
                t.cavlc = Some(v == "1" || v.eq_ignore_ascii_case("true"));
            }
        }
        t
    }
}

fn align16(v: u32) -> u16 {
    ((v + 15) & !15) as u16
}

fn target_usage_for_preset(preset: &str) -> u16 {
    match preset {
        "veryslow" => MFX_TARGETUSAGE_BEST_QUALITY,
        "slower" => 2,
        "slow" => 3,
        "medium" | "balanced" => MFX_TARGETUSAGE_BALANCED,
        "fast" => 5,
        "faster" => 6,
        _ => MFX_TARGETUSAGE_BEST_SPEED,
    }
}

fn codec_id_for(codec: u32) -> Result<u32> {
    match codec {
        0 => Ok(MFX_CODEC_AVC),
        1 => Ok(MFX_CODEC_HEVC),
        2 => Ok(MFX_CODEC_AV1),
        _ => bail!("unsupported QSV codec id: {codec}"),
    }
}

fn brc_params(kbps: u32, numerator: u32, denominator: u32) -> (u16, u16, u16, u16) {
    let kbps = kbps.clamp(100, 800_000);
    let fps = (numerator / denominator.max(1)).max(1);
    let one_frame_kb = (kbps / 8 / fps).max(16);
    let fifty_ms_kb = (kbps / 8 / 20).max(one_frame_kb);
    let buf_kb = (one_frame_kb * 4).min(fifty_ms_kb).max(32);
    let max_val = kbps.max(buf_kb);
    let multiplier = max_val.div_ceil(65_535).max(1);
    let scaled_kbps = (kbps / multiplier).clamp(1, 65_535) as u16;
    let scaled_buf = (buf_kb / multiplier).clamp(1, 65_535) as u16;
    let scaled_init = (scaled_buf / 2).max(1);
    (multiplier as u16, scaled_kbps, scaled_buf, scaled_init)
}

fn bitstream_buffer_size(width: u32, height: u32) -> usize {
    usize::try_from(width)
        .unwrap_or(1920)
        .saturating_mul(usize::try_from(height).unwrap_or(1080))
        .clamp(2 * 1024 * 1024, 8 * 1024 * 1024)
}

fn validate_reconfigure_dimensions(codec: u32, width: u32, height: u32) -> Result<()> {
    ensure!(codec <= 2, "unsupported QSV codec: {codec}");
    ensure!(
        (64..=8192).contains(&width) && (64..=8192).contains(&height),
        "QSV dimensions out of range: {width}x{height}"
    );
    let align = if codec == 2 { 8 } else { 2 };
    ensure!(
        width % align == 0 && height % align == 0,
        "QSV dimensions {width}x{height} not aligned to {align}"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Native zero-copy D3D11 Intel QSV Encoder
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct ColorSignal {
    range: u16,
    primaries: u16,
    transfer: u16,
    matrix: u16,
}

impl ColorSignal {
    fn from_codec(color: &super::colorspace::CodecColor) -> Self {
        Self {
            range: u16::from(color.range == 2),
            primaries: color.primaries as u16,
            transfer: color.transfer as u16,
            matrix: color.matrix as u16,
        }
    }
}

pub struct Encoder {
    api: VplApi,
    loader: mfxLoader,
    session: mfxSession,
    _alloc_state: Box<D3d11AllocatorState>,
    _allocator: Box<mfxFrameAllocator>,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    source_texture: ID3D11Texture2D,
    aligned_texture: Option<ID3D11Texture2D>,
    input_hdl: Box<mfxHDLPair>,
    codec: u32,
    width: u32,
    height: u32,
    numerator: u32,
    denominator: u32,
    target_kbps: u32,
    refs: u32,
    color: ColorSignal,
    main10: bool,
    tuning: Tuning,
    low_power_active: bool,
    use_ext_params: bool,
    frame_info: mfxFrameInfo,
    bitstream_buf: Vec<u8>,
    has_idr: bool,
    last_idr_frame: u64,
    force_next_idr: bool,
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            if !self.session.is_null() {
                let _ = (self.api.encode_close)(self.session);
                let _ = (self.api.close)(self.session);
                self.session = null_mut();
            }
            if !self.loader.is_null() {
                (self.api.unload)(self.loader);
                self.loader = null_mut();
            }
        }
    }
}

fn add_u32_filter(api: &VplApi, loader: mfxLoader, name: &str, value: u32) -> Result<()> {
    let cfg = unsafe { (api.create_config)(loader) };
    ensure!(!cfg.is_null(), "MFXCreateConfig returned null for {name}");
    let cname = CString::new(name)?;
    let variant = mfxVariant {
        version: MFX_VARIANT_VERSION,
        _pad0: 0,
        variant_type: MFX_VARIANT_TYPE_U32,
        data: u64::from(value),
    };
    let status = unsafe {
        (api.set_config_filter_property)(cfg, cname.as_ptr().cast::<u8>(), variant)
    };
    ensure!(
        status >= MFX_ERR_NONE,
        "MFXSetConfigFilterProperty({name}={value}) failed: {status}"
    );
    Ok(())
}

fn create_aligned_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
) -> Result<Option<ID3D11Texture2D>> {
    let aw = u32::from(align16(width));
    let ah = u32::from(align16(height));
    if aw == width && ah == height {
        return Ok(None);
    }
    let mut desc = D3D11_TEXTURE2D_DESC {
        Width: aw,
        Height: ah,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_DECODER.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut tex = None;
    let first_attempt = unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex)) };
    if first_attempt.is_err() {
        // Some Intel iGPU drivers (e.g. Iris Xe 32.0.101.7088) return E_INVALIDARG
        // when D3D11_BIND_DECODER is combined with D3D11_BIND_RENDER_TARGET on NV12/P010.
        desc.BindFlags = D3D11_BIND_RENDER_TARGET.0 as u32;
        tex = None;
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut tex))?;
        }
    }
    Ok(Some(tex.context("allocating 16-aligned QSV input texture")?))
}

fn build_video_param(
    codec: u32,
    width: u32,
    height: u32,
    numerator: u32,
    denominator: u32,
    kbps: u32,
    refs: u32,
    main10: bool,
    low_power: bool,
    tuning: &Tuning,
) -> Result<mfxVideoParam> {
    let codec_id = codec_id_for(codec)?;
    let mut param = mfxVideoParam::default();
    param.async_depth = 1;
    param.io_pattern = MFX_IOPATTERN_IN_VIDEO_MEMORY;

    let mfx = &mut param.mfx;
    mfx.low_power = if low_power {
        MFX_CODINGOPTION_ON
    } else {
        MFX_CODINGOPTION_OFF
    };
    mfx.codec_id = codec_id;
    mfx.codec_profile = match (codec, main10) {
        (0, _) if tuning.cavlc == Some(true) => MFX_PROFILE_AVC_CONSTRAINED_BASELINE,
        (0, _) => MFX_PROFILE_AVC_HIGH,
        (1, true) => MFX_PROFILE_HEVC_MAIN10,
        (1, false) => MFX_PROFILE_HEVC_MAIN,
        (2, _) => MFX_PROFILE_AV1_MAIN,
        _ => 0,
    };
    mfx.target_usage = target_usage_for_preset(&tuning.preset);
    mfx.gop_pic_size = 0xffff;
    mfx.gop_ref_dist = 1;
    mfx.idr_interval = 0;
    mfx.num_ref_frame = if refs > 0 {
        refs.min(16) as u16
    } else {
        1
    };
    mfx.rate_control_method = MFX_RATECONTROL_CBR;
    let (mult, target, buf, init_delay) = brc_params(kbps, numerator, denominator);
    mfx.brc_param_multiplier = mult;
    mfx.target_kbps = target;
    mfx.max_kbps = target;
    mfx.buffer_size_in_kb = buf;
    mfx.initial_delay_in_kb = init_delay;

    let fi = &mut mfx.frame_info;
    fi.fourcc = if main10 {
        MFX_FOURCC_P010
    } else {
        MFX_FOURCC_NV12
    };
    fi.chroma_format = MFX_CHROMAFORMAT_YUV420;
    fi.bit_depth_luma = if main10 { 10 } else { 8 };
    fi.bit_depth_chroma = if main10 { 10 } else { 8 };
    fi.shift = u16::from(main10);
    fi.width = align16(width);
    fi.height = align16(height);
    fi.crop_x = 0;
    fi.crop_y = 0;
    fi.crop_w = width as u16;
    fi.crop_h = height as u16;
    fi.frame_rate_ext_n = numerator.max(1);
    fi.frame_rate_ext_d = denominator.max(1);
    fi.aspect_ratio_w = 1;
    fi.aspect_ratio_h = 1;
    fi.pic_struct = MFX_PICSTRUCT_PROGRESSIVE;

    Ok(param)
}

struct EncodeExtParams {
    co: mfxExtCodingOption,
    co2: mfxExtCodingOption2,
    co3: mfxExtCodingOption3,
    vsi: mfxExtVideoSignalInfo,
}

impl EncodeExtParams {
    fn new(codec: u32, color: ColorSignal, tuning: &Tuning) -> Self {
        let mut co = mfxExtCodingOption::default();
        co.nal_hrd_conformance = MFX_CODINGOPTION_OFF;
        co.pic_timing_sei = MFX_CODINGOPTION_OFF;
        if codec != 2 {
            co.au_delimiter = MFX_CODINGOPTION_ON;
        }
        if codec == 0 {
            if let Some(cavlc) = tuning.cavlc {
                co.cavlc = if cavlc {
                    MFX_CODINGOPTION_ON
                } else {
                    MFX_CODINGOPTION_OFF
                };
            }
        }

        let mut co2 = mfxExtCodingOption2::default();
        co2.repeat_pps = MFX_CODINGOPTION_ON;
        co2.look_ahead_depth = 0;

        let mut co3 = mfxExtCodingOption3::default();
        co3.low_delay_brc = MFX_CODINGOPTION_ON;

        let mut vsi = mfxExtVideoSignalInfo::default();
        vsi.video_format = 5; // unspecified
        vsi.video_full_range = color.range;
        vsi.colour_description_present = 1;
        vsi.colour_primaries = color.primaries;
        vsi.transfer_characteristics = color.transfer;
        vsi.matrix_coefficients = color.matrix;

        Self { co, co2, co3, vsi }
    }

    fn attach(
        &mut self,
        codec: u32,
        ext_ptrs: &mut Vec<*mut mfxExtBuffer>,
        param: &mut mfxVideoParam,
    ) {
        ext_ptrs.clear();
        if codec != 2 {
            ext_ptrs.push(&mut self.co.header as *mut mfxExtBuffer);
            ext_ptrs.push(&mut self.co2.header as *mut mfxExtBuffer);
            ext_ptrs.push(&mut self.vsi.header as *mut mfxExtBuffer);
        }
        ext_ptrs.push(&mut self.co3.header as *mut mfxExtBuffer);
        param.ext_param = ext_ptrs.as_mut_ptr();
        param.num_ext_param = ext_ptrs.len() as u16;
    }
}

fn init_encode_session(
    api: &VplApi,
    session: mfxSession,
    codec: u32,
    width: u32,
    height: u32,
    numerator: u32,
    denominator: u32,
    kbps: u32,
    refs: u32,
    color: ColorSignal,
    main10: bool,
    tuning: &Tuning,
) -> Result<(mfxFrameInfo, bool, bool)> {
    let mut ext = EncodeExtParams::new(codec, color, tuning);

    // Try preferred low_power first, then fallback to !low_power (some older GPUs/codecs
    // only support either VDEnc or PAK/EU mode), and finally without optional ExtBuffers.
    let low_power_order = if tuning.low_power {
        [true, false]
    } else {
        [false, true]
    };
    let mut last_err = MFX_ERR_UNSUPPORTED;
    for low_power in low_power_order {
        for use_ext in [true, false] {
            let mut param = build_video_param(
                codec,
                width,
                height,
                numerator,
                denominator,
                kbps,
                refs,
                main10,
                low_power,
                tuning,
            )?;
            let mut ext_ptrs: Vec<*mut mfxExtBuffer> = Vec::new();
            if use_ext {
                ext.attach(codec, &mut ext_ptrs, &mut param);
            }
            let status = unsafe { (api.encode_init)(session, &mut param) };
            if status >= MFX_ERR_NONE {
                return Ok((param.mfx.frame_info, low_power, use_ext));
            }
            last_err = status;
        }
    }
    bail!("MFXVideoENCODE_Init failed: {last_err}")
}

impl Encoder {
    pub fn open(texture: &ID3D11Texture2D, settings: &Settings) -> Result<Self> {
        let mut tex_desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut tex_desc) };
        let main10 = match tex_desc.Format {
            DXGI_FORMAT_NV12 => false,
            DXGI_FORMAT_P010 => true,
            other => bail!("QSV native encoder requires NV12 or P010 input (got {other:?})"),
        };
        let device = unsafe { texture.GetDevice()? };
        let context = unsafe { device.GetImmediateContext()? };
        if let Ok(mt) = context.cast::<ID3D11Multithread>() {
            unsafe {
                let _ = mt.SetMultithreadProtected(true);
            }
        }

        let api = VplApi::load()?;
        let loader = unsafe { (api.load)() };
        ensure!(!loader.is_null(), "MFXLoad failed");

        let codec_id = codec_id_for(settings.codec)?;
        let setup_result = (|| -> Result<mfxSession> {
            add_u32_filter(&api, loader, "mfxImplDescription.Impl", MFX_IMPL_TYPE_HARDWARE)?;
            add_u32_filter(
                &api,
                loader,
                "mfxImplDescription.AccelerationMode",
                MFX_ACCEL_MODE_VIA_D3D11,
            )?;
            add_u32_filter(&api, loader, "mfxImplDescription.VendorID", 0x8086)?;
            add_u32_filter(
                &api,
                loader,
                "mfxImplDescription.mfxEncoderDescription.encoder.CodecID",
                codec_id,
            )?;
            let mut session: mfxSession = null_mut();
            let status = unsafe { (api.create_session)(loader, 0, &mut session) };
            ensure!(
                status >= MFX_ERR_NONE && !session.is_null(),
                "MFXCreateSession (QSV D3D11 hardware) failed: {status}"
            );
            Ok(session)
        })();
        let session = match setup_result {
            Ok(s) => s,
            Err(err) => {
                unsafe { (api.unload)(loader) };
                return Err(err);
            }
        };

        let mut alloc_state = Box::new(D3d11AllocatorState {
            device: device.clone(),
            batches: Vec::new(),
        });
        let mut allocator = Box::new(mfxFrameAllocator {
            reserved: [0; 4],
            pthis: (&mut *alloc_state as *mut D3d11AllocatorState).cast::<c_void>(),
            alloc: alloc_frames,
            lock: lock_frame,
            unlock: unlock_frame,
            get_hdl: get_hdl_frame,
            free: free_frames,
        });

        let color_signal = ColorSignal::from_codec(&settings.color);
        let init_result = (|| -> Result<(mfxFrameInfo, bool, bool, Option<ID3D11Texture2D>)> {
            let status = unsafe {
                (api.core_set_handle)(session, MFX_HANDLE_D3D11_DEVICE, device.as_raw())
            };
            ensure!(
                status >= MFX_ERR_NONE,
                "MFXVideoCORE_SetHandle(D3D11_DEVICE) failed: {status}"
            );
            let status = unsafe {
                (api.core_set_frame_allocator)(session, &mut *allocator as *mut mfxFrameAllocator)
            };
            ensure!(
                status >= MFX_ERR_NONE,
                "MFXVideoCORE_SetFrameAllocator failed: {status}"
            );
            let tuning = Tuning::from_env();
            let (frame_info, low_power_active, use_ext_params) = init_encode_session(
                &api,
                session,
                settings.codec,
                settings.width,
                settings.height,
                settings.numerator,
                settings.denominator,
                settings.kbps,
                settings.refs,
                color_signal,
                main10,
                &tuning,
            )?;
            let aligned =
                create_aligned_texture(&device, settings.width, settings.height, tex_desc.Format)?;
            Ok((frame_info, low_power_active, use_ext_params, aligned))
        })();

        let (frame_info, low_power_active, use_ext_params, aligned_texture) = match init_result {
            Ok(v) => v,
            Err(err) => {
                unsafe {
                    let _ = (api.close)(session);
                    (api.unload)(loader);
                }
                return Err(err);
            }
        };

        let active_tex_raw = aligned_texture
            .as_ref()
            .unwrap_or(texture)
            .as_raw();
        let input_hdl = Box::new(mfxHDLPair {
            first: active_tex_raw,
            second: null_mut(),
        });
        let tuning = Tuning::from_env();
        let initial_buf_size = bitstream_buffer_size(settings.width, settings.height);

        Ok(Self {
            api,
            loader,
            session,
            _alloc_state: alloc_state,
            _allocator: allocator,
            device,
            context,
            source_texture: texture.clone(),
            aligned_texture,
            input_hdl,
            codec: settings.codec,
            width: settings.width,
            height: settings.height,
            numerator: settings.numerator,
            denominator: settings.denominator,
            target_kbps: settings.kbps,
            refs: settings.refs,
            color: color_signal,
            main10,
            tuning,
            low_power_active,
            use_ext_params,
            frame_info,
            bitstream_buf: vec![0u8; initial_buf_size],
            has_idr: false,
            last_idr_frame: 0,
            force_next_idr: true,
        })
    }

    pub fn target_kbps(&self) -> u32 {
        self.target_kbps
    }

    pub fn can_force_idr(&self, frame: u64, minimum_gap: u64) -> bool {
        !self.has_idr || frame.saturating_sub(self.last_idr_frame) >= minimum_gap
    }

    pub fn invalidate(&mut self, _first: u64, _last: u64) -> Option<bool> {
        None
    }

    pub fn observe(&mut self, _bytes: usize, _qp: u32, _idr: bool) -> Option<u32> {
        None
    }

    pub fn set_rate(&mut self, change: RateChange) -> bool {
        let RateChange::Manual(kbps) = change else {
            return false;
        };
        let kbps = kbps.clamp(100, 800_000);
        let Ok(base_param) = build_video_param(
            self.codec,
            self.width,
            self.height,
            self.numerator,
            self.denominator,
            kbps,
            self.refs,
            self.main10,
            self.low_power_active,
            &self.tuning,
        ) else {
            return false;
        };
        // Try resetting with the same ExtBuffer setup used during Init; if Intel oneVPL
        // declines immutable ExtBuffers on Reset, retry with pure mfxVideoParam.
        let ext_attempts: &[bool] = if self.use_ext_params {
            &[true, false]
        } else {
            &[false]
        };
        let mut last_status = MFX_ERR_UNSUPPORTED;
        for &with_ext in ext_attempts {
            let mut param = base_param;
            let mut ext = EncodeExtParams::new(self.codec, self.color, &self.tuning);
            let mut ext_ptrs: Vec<*mut mfxExtBuffer> = Vec::new();
            if with_ext {
                ext.attach(self.codec, &mut ext_ptrs, &mut param);
            }
            let status = unsafe { (self.api.encode_reset)(self.session, &mut param) };
            if status >= MFX_ERR_NONE {
                self.target_kbps = kbps;
                return true;
            }
            last_status = status;
        }
        eprintln!("QSV MFXVideoENCODE_Reset({kbps} kbps) declined: status={last_status}");
        false
    }

    pub fn reconfigure_resolution_with_texture(
        &mut self,
        new_w: u32,
        new_h: u32,
        new_texture: &ID3D11Texture2D,
    ) -> Result<()> {
        validate_reconfigure_dimensions(self.codec, new_w, new_h)?;
        let mut tex_desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { new_texture.GetDesc(&mut tex_desc) };
        unsafe {
            let _ = (self.api.encode_close)(self.session);
        }
        let (frame_info, low_power_active, use_ext_params) = init_encode_session(
            &self.api,
            self.session,
            self.codec,
            new_w,
            new_h,
            self.numerator,
            self.denominator,
            self.target_kbps,
            self.refs,
            self.color,
            self.main10,
            &self.tuning,
        )?;
        let aligned = create_aligned_texture(&self.device, new_w, new_h, tex_desc.Format)?;
        let active_tex_raw = aligned.as_ref().unwrap_or(new_texture).as_raw();
        let needed_buf_size = bitstream_buffer_size(new_w, new_h);
        if self.bitstream_buf.len() < needed_buf_size {
            self.bitstream_buf.resize(needed_buf_size, 0);
        }
        self.source_texture = new_texture.clone();
        self.aligned_texture = aligned;
        self.input_hdl.first = active_tex_raw;
        self.width = new_w;
        self.height = new_h;
        self.frame_info = frame_info;
        self.low_power_active = low_power_active;
        self.use_ext_params = use_ext_params;
        self.force_next_idr = true;
        Ok(())
    }

    pub fn encode(&mut self, frame: u64, idr: bool) -> Result<(Vec<u8>, bool, u32)> {
        if let Some(aligned) = &self.aligned_texture {
            unsafe {
                self.context.CopySubresourceRegion(
                    aligned,
                    0,
                    0,
                    0,
                    0,
                    &self.source_texture,
                    0,
                    None,
                );
            }
        }
        let mut surface = mfxFrameSurface1::default();
        surface.info = self.frame_info;
        surface.data.mem_type = MFX_MEMTYPE_VIDEO_MEMORY_DECODER_TARGET;
        surface.data.time_stamp = frame;
        surface.data.mem_id = (&*self.input_hdl as *const mfxHDLPair) as mfxMemId;

        let want_idr = idr || !self.has_idr || self.force_next_idr;
        let mut ctrl = mfxEncodeCtrl::default();
        let ctrl_ptr = if want_idr {
            ctrl.frame_type = MFX_FRAMETYPE_I | MFX_FRAMETYPE_IDR | MFX_FRAMETYPE_REF;
            &mut ctrl as *mut mfxEncodeCtrl
        } else {
            null_mut()
        };

        let mut bs = mfxBitstream::default();
        bs.data = self.bitstream_buf.as_mut_ptr();
        bs.max_length = self.bitstream_buf.len() as u32;

        let mut syncp: mfxSyncPoint = null_mut();
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            let status = unsafe {
                (self.api.encode_frame_async)(
                    self.session,
                    ctrl_ptr,
                    &mut surface,
                    &mut bs,
                    &mut syncp,
                )
            };
            if status == MFX_WRN_DEVICE_BUSY {
                ensure!(Instant::now() < deadline, "QSV EncodeFrameAsync device busy timeout");
                thread::sleep(Duration::from_millis(1));
                continue;
            }
            if status == MFX_ERR_MORE_DATA || status == MFX_ERR_MORE_SURFACE {
                bail!("QSV encoder buffered frame unexpectedly (status {status})");
            }
            if status == MFX_ERR_DEVICE_LOST {
                bail!("QSV D3D11 device lost");
            }
            ensure!(
                status >= MFX_ERR_NONE && !syncp.is_null(),
                "MFXVideoENCODE_EncodeFrameAsync failed: {status}"
            );
            break;
        }

        let sync_deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let sync_status = unsafe { (self.api.core_sync_operation)(self.session, syncp, 1000) };
            if sync_status == MFX_ERR_NONE {
                break;
            }
            if sync_status == MFX_WRN_IN_EXECUTION {
                ensure!(
                    Instant::now() < sync_deadline,
                    "MFXVideoCORE_SyncOperation timed out while still in execution"
                );
                continue;
            }
            bail!("MFXVideoCORE_SyncOperation failed: {sync_status}");
        }
        ensure!(bs.data_length > 0, "QSV returned empty bitstream");

        let start = bs.data_offset as usize;
        let end = start
            .checked_add(bs.data_length as usize)
            .context("QSV bitstream length overflow")?;
        ensure!(end <= self.bitstream_buf.len(), "QSV bitstream out of bounds");
        let bytes = unsafe { slice::from_raw_parts(bs.data.add(start), bs.data_length as usize) }
            .to_vec();
        let is_key = (bs.frame_type & (MFX_FRAMETYPE_IDR | MFX_FRAMETYPE_I)) != 0 || want_idr;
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
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    fn vpl_abi_layouts_match_pinned_2_17_0_headers() {
        assert_eq!((size_of::<mfxVariant>(), align_of::<mfxVariant>()), (16, 8));
        assert_eq!(offset_of!(mfxVariant, version), 0);
        assert_eq!(offset_of!(mfxVariant, variant_type), 4);
        assert_eq!(offset_of!(mfxVariant, data), 8);

        assert_eq!((size_of::<mfxExtBuffer>(), align_of::<mfxExtBuffer>()), (8, 4));
        assert_eq!((size_of::<mfxFrameInfo>(), align_of::<mfxFrameInfo>()), (68, 4));
        assert_eq!(offset_of!(mfxFrameInfo, bit_depth_luma), 18);
        assert_eq!(offset_of!(mfxFrameInfo, bit_depth_chroma), 20);
        assert_eq!(offset_of!(mfxFrameInfo, shift), 22);
        assert_eq!(offset_of!(mfxFrameInfo, fourcc), 32);
        assert_eq!(offset_of!(mfxFrameInfo, width), 36);
        assert_eq!(offset_of!(mfxFrameInfo, height), 38);
        assert_eq!(offset_of!(mfxFrameInfo, crop_w), 44);
        assert_eq!(offset_of!(mfxFrameInfo, crop_h), 46);
        assert_eq!(offset_of!(mfxFrameInfo, frame_rate_ext_n), 48);
        assert_eq!(offset_of!(mfxFrameInfo, frame_rate_ext_d), 52);
        assert_eq!(offset_of!(mfxFrameInfo, aspect_ratio_w), 58);
        assert_eq!(offset_of!(mfxFrameInfo, aspect_ratio_h), 60);
        assert_eq!(offset_of!(mfxFrameInfo, pic_struct), 62);
        assert_eq!(offset_of!(mfxFrameInfo, chroma_format), 64);

        assert_eq!((size_of::<mfxInfoMFX>(), align_of::<mfxInfoMFX>()), (136, 4));
        assert_eq!(offset_of!(mfxInfoMFX, low_power), 28);
        assert_eq!(offset_of!(mfxInfoMFX, brc_param_multiplier), 30);
        assert_eq!(offset_of!(mfxInfoMFX, frame_info), 32);
        assert_eq!(offset_of!(mfxInfoMFX, codec_id), 100);
        assert_eq!(offset_of!(mfxInfoMFX, codec_profile), 104);
        assert_eq!(offset_of!(mfxInfoMFX, target_usage), 110);
        assert_eq!(offset_of!(mfxInfoMFX, gop_pic_size), 112);
        assert_eq!(offset_of!(mfxInfoMFX, gop_ref_dist), 114);
        assert_eq!(offset_of!(mfxInfoMFX, idr_interval), 118);
        assert_eq!(offset_of!(mfxInfoMFX, rate_control_method), 120);
        assert_eq!(offset_of!(mfxInfoMFX, initial_delay_in_kb), 122);
        assert_eq!(offset_of!(mfxInfoMFX, buffer_size_in_kb), 124);
        assert_eq!(offset_of!(mfxInfoMFX, target_kbps), 126);
        assert_eq!(offset_of!(mfxInfoMFX, max_kbps), 128);
        assert_eq!(offset_of!(mfxInfoMFX, num_ref_frame), 132);

        assert_eq!((size_of::<mfxVideoParam>(), align_of::<mfxVideoParam>()), (208, 8));
        assert_eq!(offset_of!(mfxVideoParam, async_depth), 14);
        assert_eq!(offset_of!(mfxVideoParam, mfx), 16);
        assert_eq!(offset_of!(mfxVideoParam, protected), 184);
        assert_eq!(offset_of!(mfxVideoParam, io_pattern), 186);
        assert_eq!(offset_of!(mfxVideoParam, ext_param), 192);
        assert_eq!(offset_of!(mfxVideoParam, num_ext_param), 200);

        assert_eq!((size_of::<mfxFrameData>(), align_of::<mfxFrameData>()), (96, 8));
        assert_eq!(offset_of!(mfxFrameData, mem_type), 28);
        assert_eq!(offset_of!(mfxFrameData, time_stamp), 32);
        assert_eq!(offset_of!(mfxFrameData, locked), 44);
        assert_eq!(offset_of!(mfxFrameData, mem_id), 80);

        assert_eq!((size_of::<mfxFrameSurface1>(), align_of::<mfxFrameSurface1>()), (184, 8));
        assert_eq!(offset_of!(mfxFrameSurface1, info), 16);
        assert_eq!(offset_of!(mfxFrameSurface1, data), 88);

        assert_eq!((size_of::<mfxBitstream>(), align_of::<mfxBitstream>()), (72, 8));
        assert_eq!(offset_of!(mfxBitstream, data), 40);
        assert_eq!(offset_of!(mfxBitstream, data_offset), 48);
        assert_eq!(offset_of!(mfxBitstream, data_length), 52);
        assert_eq!(offset_of!(mfxBitstream, max_length), 56);
        assert_eq!(offset_of!(mfxBitstream, frame_type), 62);

        assert_eq!((size_of::<mfxEncodeCtrl>(), align_of::<mfxEncodeCtrl>()), (56, 8));
        assert_eq!(offset_of!(mfxEncodeCtrl, skip_frame), 28);
        assert_eq!(offset_of!(mfxEncodeCtrl, qp), 30);
        assert_eq!(offset_of!(mfxEncodeCtrl, frame_type), 32);
        assert_eq!(offset_of!(mfxEncodeCtrl, num_ext_param), 34);
        assert_eq!(offset_of!(mfxEncodeCtrl, num_payload), 36);
        assert_eq!(offset_of!(mfxEncodeCtrl, ext_param), 40);
        assert_eq!(offset_of!(mfxEncodeCtrl, payload), 48);

        assert_eq!((size_of::<mfxFrameAllocRequest>(), align_of::<mfxFrameAllocRequest>()), (92, 4));
        assert_eq!(offset_of!(mfxFrameAllocRequest, info), 16);
        assert_eq!(offset_of!(mfxFrameAllocRequest, alloc_type), 84);
        assert_eq!(offset_of!(mfxFrameAllocRequest, num_frame_min), 86);
        assert_eq!(offset_of!(mfxFrameAllocRequest, num_frame_suggested), 88);

        assert_eq!((size_of::<mfxFrameAllocResponse>(), align_of::<mfxFrameAllocResponse>()), (32, 8));
        assert_eq!(offset_of!(mfxFrameAllocResponse, mids), 16);
        assert_eq!(offset_of!(mfxFrameAllocResponse, num_frame_actual), 24);

        assert_eq!((size_of::<mfxFrameAllocator>(), align_of::<mfxFrameAllocator>()), (64, 8));
        assert_eq!(offset_of!(mfxFrameAllocator, pthis), 16);
        assert_eq!(offset_of!(mfxFrameAllocator, alloc), 24);
        assert_eq!(offset_of!(mfxFrameAllocator, lock), 32);
        assert_eq!(offset_of!(mfxFrameAllocator, unlock), 40);
        assert_eq!(offset_of!(mfxFrameAllocator, get_hdl), 48);
        assert_eq!(offset_of!(mfxFrameAllocator, free), 56);

        assert_eq!((size_of::<mfxHDLPair>(), align_of::<mfxHDLPair>()), (16, 8));

        assert_eq!(size_of::<mfxExtCodingOption>(), 64);
        assert_eq!(offset_of!(mfxExtCodingOption, cavlc), 24);
        assert_eq!(offset_of!(mfxExtCodingOption, nal_hrd_conformance), 34);
        assert_eq!(offset_of!(mfxExtCodingOption, au_delimiter), 56);
        assert_eq!(offset_of!(mfxExtCodingOption, pic_timing_sei), 60);

        assert_eq!(size_of::<mfxExtCodingOption2>(), 68);
        assert_eq!(offset_of!(mfxExtCodingOption2, look_ahead_depth), 30);
        assert_eq!(offset_of!(mfxExtCodingOption2, repeat_pps), 34);
        assert_eq!(offset_of!(mfxExtCodingOption2, b_ref_type), 36);

        assert_eq!(size_of::<mfxExtCodingOption3>(), 512);
        assert_eq!(offset_of!(mfxExtCodingOption3, low_delay_brc), 166);

        assert_eq!(size_of::<mfxExtVideoSignalInfo>(), 20);
        assert_eq!(offset_of!(mfxExtVideoSignalInfo, video_format), 8);
        assert_eq!(offset_of!(mfxExtVideoSignalInfo, video_full_range), 10);
        assert_eq!(offset_of!(mfxExtVideoSignalInfo, colour_description_present), 12);
        assert_eq!(offset_of!(mfxExtVideoSignalInfo, colour_primaries), 14);
        assert_eq!(offset_of!(mfxExtVideoSignalInfo, transfer_characteristics), 16);
        assert_eq!(offset_of!(mfxExtVideoSignalInfo, matrix_coefficients), 18);
    }

    #[test]
    fn qsv_brc_and_alignment_helpers_handle_standard_and_high_bitrates() {
        assert_eq!(align16(1920), 1920);
        assert_eq!(align16(1080), 1088);
        assert_eq!(align16(1366), 1376);

        let (mult, target, buf, init) = brc_params(16_000, 60, 1);
        assert_eq!(mult, 1);
        assert_eq!(target, 16_000);
        assert!(buf >= 32 && init >= 1 && init <= buf);

        let (mult_hi, target_hi, _, _) = brc_params(120_000, 60, 1);
        assert_eq!(mult_hi, 2);
        assert_eq!(target_hi, 60_000);

        assert!(validate_reconfigure_dimensions(0, 1920, 1080).is_ok());
        assert!(validate_reconfigure_dimensions(2, 1366, 768).is_err());
        assert!(validate_reconfigure_dimensions(1, 1921, 1080).is_err());

        assert_eq!(bitstream_buffer_size(1280, 720), 2 * 1024 * 1024);
        assert_eq!(bitstream_buffer_size(2560, 1440), 2560 * 1440);
        assert_eq!(bitstream_buffer_size(3840, 2160), 3840 * 2160);
        assert_eq!(bitstream_buffer_size(7680, 4320), 8 * 1024 * 1024);
    }

    #[test]
    fn get_hdl_frame_copies_mfx_hdl_pair_value() {
        let expected_first = 0x1234_5678usize as mfxHDL;
        let expected_second = 0x0000_0007usize as mfxHDL;
        let src_pair = mfxHDLPair {
            first: expected_first,
            second: expected_second,
        };
        let mut dst_pair = mfxHDLPair {
            first: null_mut(),
            second: null_mut(),
        };
        let mid = (&src_pair as *const mfxHDLPair) as mfxMemId;
        let out = (&mut dst_pair as *mut mfxHDLPair).cast::<mfxHDL>();

        let status = unsafe { get_hdl_frame(null_mut(), mid, out) };
        assert_eq!(status, MFX_ERR_NONE);
        assert_eq!(dst_pair.first, expected_first);
        assert_eq!(dst_pair.second, expected_second);

        assert_eq!(
            unsafe { get_hdl_frame(null_mut(), null_mut(), out) },
            MFX_ERR_UNSUPPORTED
        );
        assert_eq!(
            unsafe { get_hdl_frame(null_mut(), mid, null_mut()) },
            MFX_ERR_UNSUPPORTED
        );
    }

    #[test]
    fn encode_ext_params_attaches_expected_buffers_for_init_and_reset() {
        let color = ColorSignal {
            range: 1,
            primaries: 1,
            transfer: 1,
            matrix: 1,
        };
        let tuning = Tuning::default();

        // AVC / HEVC attach CO, CO2, VSI, CO3
        for codec in [0u32, 1u32] {
            let mut ext = EncodeExtParams::new(codec, color, &tuning);
            let mut param = mfxVideoParam::default();
            let mut ptrs = Vec::new();
            ext.attach(codec, &mut ptrs, &mut param);
            assert_eq!(param.num_ext_param, 4);
            assert_eq!(param.ext_param, ptrs.as_mut_ptr());
            let ids: Vec<u32> = ptrs
                .iter()
                .map(|&p| unsafe { (*p).buffer_id })
                .collect();
            assert_eq!(
                ids,
                vec![
                    MFX_EXTBUFF_CODING_OPTION,
                    MFX_EXTBUFF_CODING_OPTION2,
                    MFX_EXTBUFF_VIDEO_SIGNAL_INFO,
                    MFX_EXTBUFF_CODING_OPTION3,
                ]
            );
        }

        // AV1 attaches CO3
        let mut ext = EncodeExtParams::new(2, color, &tuning);
        let mut param = mfxVideoParam::default();
        let mut ptrs = Vec::new();
        ext.attach(2, &mut ptrs, &mut param);
        assert_eq!(param.num_ext_param, 1);
        assert_eq!(unsafe { (**param.ext_param).buffer_id }, MFX_EXTBUFF_CODING_OPTION3);
    }
}
