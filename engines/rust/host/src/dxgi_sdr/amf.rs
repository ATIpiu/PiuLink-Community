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
        System::LibraryLoader::{GetProcAddress, LoadLibraryW},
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

const AMF_VARIANT_EMPTY: i32 = 0;

const AMF_VARIANT_BOOL: i32 = 1;
const AMF_VARIANT_INT64: i32 = 2;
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
struct AmfRate {
    num: u32,
    den: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
union AmfVariantUnion {
    bool_value: u8,
    int64_value: i64,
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

pub struct Encoder {
    library: HMODULE,
    context: *mut AmfObject,
    component: *mut AmfObject,
    texture: ID3D11Texture2D,
    context_d3d: ID3D11DeviceContext,
    codec: u32,
    kbps: u32,
    last_idr_frame: u64,
    has_idr: bool,
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            if !self.component.is_null() {
                // AMFComponentVtbl: Terminate is slot 21 (after AMFPropertyStorageEx slots 13..=18, Init=19, ReInit=20).
                let term: unsafe extern "system" fn(*mut AmfObject) -> AmfResult =
                    slot(self.component, 21);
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

        let library = unsafe { LoadLibraryW(w!("amfrt64.dll")) }.context("loading amfrt64.dll")?;
        let query_ver: unsafe extern "C" fn(*mut u64) -> AmfResult = unsafe {
            let sym = GetProcAddress(library, s!("AMFQueryVersion"))
                .context("missing AMFQueryVersion")?;
            std::mem::transmute(sym)
        };
        let init_fn: unsafe extern "C" fn(u64, *mut *mut AmfObject) -> AmfResult = unsafe {
            let sym = GetProcAddress(library, s!("AMFInit")).context("missing AMFInit")?;
            std::mem::transmute(sym)
        };

        let mut version = 0u64;
        let res = unsafe { query_ver(&mut version) };
        ensure!(res == AMF_OK, "AMFQueryVersion failed: {res}");

        let mut factory: *mut AmfObject = null_mut();
        let res = unsafe { init_fn(version, &mut factory) };
        ensure!(
            res == AMF_OK && !factory.is_null(),
            "AMFInit failed: {res}"
        );

        let create_ctx: unsafe extern "system" fn(*mut AmfObject, *mut *mut AmfObject) -> AmfResult =
            unsafe { slot(factory, 0) };
        let mut context: *mut AmfObject = null_mut();
        let res = unsafe { create_ctx(factory, &mut context) };
        ensure!(
            res == AMF_OK && !context.is_null(),
            "AMF CreateContext failed: {res}"
        );

        let init_dx11: unsafe extern "system" fn(*mut AmfObject, *mut c_void, i32) -> AmfResult =
            unsafe { slot(context, 18) };
        let res = unsafe { init_dx11(context, device.as_raw(), AMF_DX11_0) };
        if res != AMF_OK {
            unsafe { release(context) };
            bail!("AMF InitDX11 failed: {res}");
        }

        let comp_id = match settings.codec {
            0 => "AMFVideoEncoderVCE_AVC",
            1 => "AMFVideoEncoderHW_HEVC",
            2 => "AMFVideoEncoderHW_AV1",
            other => {
                unsafe { release(context) };
                bail!("unsupported AMF codec {other}");
            }
        };
        let create_comp: unsafe extern "system" fn(
            *mut AmfObject,
            *mut AmfObject,
            *const u16,
            *mut *mut AmfObject,
        ) -> AmfResult = unsafe { slot(factory, 1) };
        let mut component: *mut AmfObject = null_mut();
        let res = unsafe { create_comp(factory, context, wide(comp_id).as_ptr(), &mut component) };
        if res != AMF_OK || component.is_null() {
            unsafe { release(context) };
            bail!("AMF CreateComponent({comp_id}) failed: {res}");
        }

        let encoder = Self {
            library,
            context,
            component,
            texture: texture.clone(),
            context_d3d,
            codec: settings.codec,
            kbps: settings.kbps,
            last_idr_frame: 0,
            has_idr: false,
        };
        encoder.configure_initial(settings, ten_bit)?;

        // AMFComponentVtbl: Init is slot 19 (AMFPropertyStorageEx has 6 methods: slots 13..=18).
        let init_comp: unsafe extern "system" fn(*mut AmfObject, i32, i32, i32) -> AmfResult =
            unsafe { slot(encoder.component, 19) };
        let res = unsafe {
            init_comp(
                encoder.component,
                amf_format,
                settings.width as i32,
                settings.height as i32,
            )
        };
        ensure!(res == AMF_OK, "AMF encoder Init failed: {res}");
        eprintln!(
            "AMF: created encoder codec={} {}x{} {}kbps",
            settings.codec, settings.width, settings.height, settings.kbps
        );
        Ok(encoder)
    }

    fn configure_initial(&self, settings: &Settings, ten_bit: bool) -> Result<()> {
        let c = self.component;
        let bps = i64::from(settings.kbps) * 1000;
        let den = u64::from(settings.denominator.max(1));
        let fps = ((u64::from(settings.numerator) + den / 2) / den).max(1) as i64;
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

        unsafe {
            match self.codec {
                0 => {
                    // H.264 / AVC
                    let _ = set_prop(c, &wide("Usage"), AmfVariant::int64(1)); // ULTRA_LOW_LATENCY
                    let _ = set_prop(c, &wide("LowLatencyInternal"), AmfVariant::bool(true));
                    let _ = set_prop(c, &wide("BPicturesPattern"), AmfVariant::int64(0));
                    let _ = set_prop(c, &wide("EnablePreAnalysis"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("RateControlPreanalysisEnable"), AmfVariant::int64(0));
                    let _ = set_prop(c, &wide("RateControlMethod"), AmfVariant::int64(1)); // CBR
                    let _ = set_prop(c, &wide("RateControlSkipFrameEnable"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("EnforceHRD"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("FillerDataEnable"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("QueryTimeout"), AmfVariant::int64(AMF_QUERY_TIMEOUT_MS));
                    let _ = set_prop(c, &wide("FrameRate"), rate);
                    let _ = set_prop(c, &wide("TargetBitrate"), AmfVariant::int64(bps));
                    let _ = set_prop(c, &wide("PeakBitrate"), AmfVariant::int64(bps));
                    let _ = set_prop(c, &wide("IDRPeriod"), AmfVariant::int64(fps));
                    let _ = set_prop(
                        c,
                        &wide("HeaderInsertionSpacing"),
                        AmfVariant::int64(fps.min(1000)),
                    );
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
                    // HEVC
                    let _ = set_prop(c, &wide("HevcUsage"), AmfVariant::int64(1)); // ULTRA_LOW_LATENCY
                    let _ = set_prop(c, &wide("LowLatencyInternal"), AmfVariant::bool(true));
                    let _ = set_prop(c, &wide("HevcEnablePreAnalysis"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("HevcRateControlPreAnalysisEnable"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("HevcRateControlMethod"), AmfVariant::int64(3)); // CBR
                    let _ = set_prop(c, &wide("HevcRateControlSkipFrameEnable"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("HevcEnforceHRD"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("HevcFillerDataEnable"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("HevcQueryTimeout"), AmfVariant::int64(AMF_QUERY_TIMEOUT_MS));
                    let _ = set_prop(c, &wide("HevcFrameRate"), rate);
                    let _ = set_prop(c, &wide("HevcTargetBitrate"), AmfVariant::int64(bps));
                    let _ = set_prop(c, &wide("HevcPeakBitrate"), AmfVariant::int64(bps));
                    let _ = set_prop(c, &wide("HevcGOPSize"), AmfVariant::int64(fps));
                    let _ = set_prop(c, &wide("HevcHeaderInsertionMode"), AmfVariant::int64(2)); // IDR_ALIGNED
                    if ten_bit {
                        let _ = set_prop(c, &wide("HevcProfile"), AmfVariant::int64(2)); // MAIN_10
                        let _ = set_prop(c, &wide("HevcColorBitDepth"), AmfVariant::int64(AMF_COLOR_BIT_DEPTH_10));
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
                    // AV1
                    let _ = set_prop(c, &wide("Av1Usage"), AmfVariant::int64(2)); // ULTRA_LOW_LATENCY
                    let _ = set_prop(c, &wide("Av1EncodingLatencyMode"), AmfVariant::int64(3)); // LOWEST_LATENCY
                    let _ = set_prop(c, &wide("Av1BPicturesPattern"), AmfVariant::int64(0));
                    let _ = set_prop(c, &wide("Av1EnablePreAnalysis"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("Av1RateControlPreEncode"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("Av1RateControlMethod"), AmfVariant::int64(3)); // CBR
                    let _ = set_prop(c, &wide("Av1RateControlSkipFrameEnable"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("Av1EnforceHRD"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("Av1FillerData"), AmfVariant::bool(false));
                    let _ = set_prop(c, &wide("Av1QueryTimeout"), AmfVariant::int64(AMF_QUERY_TIMEOUT_MS));
                    let _ = set_prop(c, &wide("Av1FrameRate"), rate);
                    let _ = set_prop(c, &wide("Av1TargetBitrate"), AmfVariant::int64(bps));
                    let _ = set_prop(c, &wide("Av1PeakBitrate"), AmfVariant::int64(bps));
                    let _ = set_prop(c, &wide("Av1GOPSize"), AmfVariant::int64(fps));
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
        let (target_key, peak_key) = match self.codec {
            0 => ("TargetBitrate", "PeakBitrate"),
            1 => ("HevcTargetBitrate", "HevcPeakBitrate"),
            _ => ("Av1TargetBitrate", "Av1PeakBitrate"),
        };
        let ok = unsafe {
            set_prop(self.component, &wide(target_key), AmfVariant::int64(bps)) == AMF_OK
                && set_prop(self.component, &wide(peak_key), AmfVariant::int64(bps)) == AMF_OK
        };
        if ok {
            self.kbps = kbps;
        }
        ok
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

        if idr {
            force_idr_props(surface, self.codec);
        }

        // AMFComponentVtbl: SubmitInput is slot 24, QueryOutput is slot 25.
        let submit: unsafe extern "system" fn(*mut AmfObject, *mut AmfObject) -> AmfResult =
            unsafe { slot(self.component, 24) };
        let query: unsafe extern "system" fn(*mut AmfObject, *mut *mut AmfObject) -> AmfResult =
            unsafe { slot(self.component, 25) };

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
                        thread::sleep(Duration::from_micros(200));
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
        }
        Ok((bytes, is_key, 0))
    }
}
