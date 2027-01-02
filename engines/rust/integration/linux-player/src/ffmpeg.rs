use crate::dynlib::DynLib;
use crate::yuv::{
    nv12_to_bgrx, p010le_hdr_to_bgrx, p010le_to_bgrx, yuv420p10le_hdr_to_bgrx,
    yuv420p10le_to_bgrx, yuv420p_to_bgrx, yuv444p10le_to_bgrx, yuv444p_to_bgrx, PixelFormat,
};
use serde::Serialize;
use std::ffi::{c_char, c_int, c_void, CString};
use std::ptr::null_mut;

pub const AVCODEC_CANDIDATES: &[&str] = &[
    "libavcodec.so.62",
    "libavcodec.so.61",
    "libavcodec.so.60",
    "libavcodec.so.59",
    "libavcodec.so.58",
    "libavcodec.so",
];

pub const AVUTIL_CANDIDATES: &[&str] = &[
    "libavutil.so.60",
    "libavutil.so.59",
    "libavutil.so.58",
    "libavutil.so.57",
    "libavutil.so.56",
    "libavutil.so",
];

/// Top header of FFmpeg `AVPacket` (ABI-stable across FFmpeg 4..8 on 64-bit).
#[repr(C)]
struct AvPacketHead {
    buf: *mut c_void,
    pts: i64,
    dts: i64,
    data: *mut u8,
    size: c_int,
    stream_index: c_int,
    flags: c_int,
}

/// Top header of FFmpeg `AVFrame` (ABI-stable across FFmpeg 3..8 on 64-bit).
#[repr(C)]
struct AvFrameHead {
    data: [*mut u8; 8],
    linesize: [c_int; 8],
    extended_data: *mut *mut u8,
    width: c_int,
    height: c_int,
    nb_samples: c_int,
    format: c_int,
}

/// FFmpeg 4.x (`libavutil.so.56`) `AVFrame` layout up to `color_range` on 64-bit.
#[repr(C)]
struct AvFrame56 {
    head: AvFrameHead,
    key_frame: c_int,
    pict_type: c_int,
    sample_aspect_ratio: [c_int; 2],
    pts: i64,
    pkt_pts: i64,
    pkt_dts: i64,
    coded_picture_number: c_int,
    display_picture_number: c_int,
    quality: c_int,
    opaque: *mut c_void,
    error: [u64; 8],
    repeat_pict: c_int,
    interlaced_frame: c_int,
    top_field_first: c_int,
    palette_has_changed: c_int,
    reordered_opaque: i64,
    sample_rate: c_int,
    channel_layout: u64,
    buf: [*mut c_void; 8],
    extended_buf: *mut *mut c_void,
    nb_extended_buf: c_int,
    side_data: *mut *mut c_void,
    nb_side_data: c_int,
    flags: c_int,
    color_range: c_int,
}

/// FFmpeg 5.x / 6.x (`libavutil.so.57` and `libavutil.so.58`) `AVFrame` layout up to `color_range`.
#[repr(C)]
struct AvFrame57_58 {
    head: AvFrameHead,
    key_frame: c_int,
    pict_type: c_int,
    sample_aspect_ratio: [c_int; 2],
    pts: i64,
    pkt_dts: i64,
    time_base: [c_int; 2],
    coded_picture_number: c_int,
    display_picture_number: c_int,
    quality: c_int,
    opaque: *mut c_void,
    repeat_pict: c_int,
    interlaced_frame: c_int,
    top_field_first: c_int,
    palette_has_changed: c_int,
    reordered_opaque: i64,
    sample_rate: c_int,
    channel_layout: u64,
    buf: [*mut c_void; 8],
    extended_buf: *mut *mut c_void,
    nb_extended_buf: c_int,
    side_data: *mut *mut c_void,
    nb_side_data: c_int,
    flags: c_int,
    color_range: c_int,
}

/// FFmpeg 7.x (`libavutil.so.59`) `AVFrame` layout up to `color_range`.
#[repr(C)]
struct AvFrame59 {
    head: AvFrameHead,
    key_frame: c_int,
    pict_type: c_int,
    sample_aspect_ratio: [c_int; 2],
    pts: i64,
    pkt_dts: i64,
    time_base: [c_int; 2],
    quality: c_int,
    opaque: *mut c_void,
    repeat_pict: c_int,
    interlaced_frame: c_int,
    top_field_first: c_int,
    palette_has_changed: c_int,
    sample_rate: c_int,
    buf: [*mut c_void; 8],
    extended_buf: *mut *mut c_void,
    nb_extended_buf: c_int,
    side_data: *mut *mut c_void,
    nb_side_data: c_int,
    flags: c_int,
    color_range: c_int,
}

/// FFmpeg 8.x+ (`libavutil.so.60`) `AVFrame` layout up to `color_range`.
#[repr(C)]
struct AvFrame60 {
    head: AvFrameHead,
    pict_type: c_int,
    sample_aspect_ratio: [c_int; 2],
    pts: i64,
    pkt_dts: i64,
    time_base: [c_int; 2],
    quality: c_int,
    opaque: *mut c_void,
    repeat_pict: c_int,
    sample_rate: c_int,
    buf: [*mut c_void; 8],
    extended_buf: *mut *mut c_void,
    nb_extended_buf: c_int,
    side_data: *mut *mut c_void,
    nb_side_data: c_int,
    flags: c_int,
    color_range: c_int,
}

unsafe fn read_avframe_color_range(frame_ptr: *const c_void, avutil_major: u32) -> Option<c_int> {
    if frame_ptr.is_null() {
        return None;
    }
    let val = match avutil_major {
        56 => (&*(frame_ptr as *const AvFrame56)).color_range,
        57 | 58 => (&*(frame_ptr as *const AvFrame57_58)).color_range,
        59 => (&*(frame_ptr as *const AvFrame59)).color_range,
        60 => (&*(frame_ptr as *const AvFrame60)).color_range,
        _ => return None,
    };
    Some(val)
}

type FnFindDecoderByName = unsafe extern "C" fn(*const c_char) -> *const c_void;
type FnAllocContext3 = unsafe extern "C" fn(*const c_void) -> *mut c_void;
type FnOpen2 = unsafe extern "C" fn(*mut c_void, *const c_void, *mut *mut c_void) -> c_int;
type FnFreeContext = unsafe extern "C" fn(*mut *mut c_void);
type FnSendPacket = unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int;
type FnReceiveFrame = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;
type FnFlushBuffers = unsafe extern "C" fn(*mut c_void);
type FnPacketAlloc = unsafe extern "C" fn() -> *mut c_void;
type FnPacketFree = unsafe extern "C" fn(*mut *mut c_void);
type FnNewPacket = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type FnPacketUnref = unsafe extern "C" fn(*mut c_void);
type FnFrameAlloc = unsafe extern "C" fn() -> *mut c_void;
type FnFrameFree = unsafe extern "C" fn(*mut *mut c_void);
type FnFrameUnref = unsafe extern "C" fn(*mut c_void);
type FnDictSet =
    unsafe extern "C" fn(*mut *mut c_void, *const c_char, *const c_char, c_int) -> c_int;
type FnDictFree = unsafe extern "C" fn(*mut *mut c_void);
type FnOptGetInt = unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut i64) -> c_int;
type FnAvutilVersion = unsafe extern "C" fn() -> u32;
type FnGetPixFmt = unsafe extern "C" fn(*const c_char) -> c_int;

const AVCOL_RANGE_MPEG: c_int = 1;
const AVCOL_RANGE_JPEG: c_int = 2;

#[derive(Clone, Copy, Debug)]
struct RuntimePixFmtTable {
    entries: [(c_int, PixelFormat); 8],
}

impl RuntimePixFmtTable {
    fn from_loader(get_pix_fmt: Option<FnGetPixFmt>) -> Self {
        let lookup = |name: &[u8], fallback: c_int| -> c_int {
            if let Some(f) = get_pix_fmt {
                let id = unsafe { f(name.as_ptr() as *const c_char) };
                if id >= 0 {
                    return id;
                }
            }
            fallback
        };
        Self {
            entries: [
                (lookup(b"yuv420p\0", 0), PixelFormat::Yuv420p),
                (lookup(b"yuv444p\0", 5), PixelFormat::Yuv444p),
                (lookup(b"yuvj420p\0", 12), PixelFormat::Yuvj420p),
                (lookup(b"yuvj444p\0", 14), PixelFormat::Yuvj444p),
                (lookup(b"nv12\0", 23), PixelFormat::Nv12),
                (lookup(b"yuv420p10le\0", 62), PixelFormat::Yuv420p10le),
                (lookup(b"yuv444p10le\0", 68), PixelFormat::Yuv444p10le),
                (lookup(b"p010le\0", 158), PixelFormat::P010le),
            ],
        }
    }

    fn resolve(&self, av_fmt: c_int) -> Option<PixelFormat> {
        self.entries
            .iter()
            .find_map(|&(id, fmt)| (id == av_fmt).then_some(fmt))
            .or_else(|| PixelFormat::from_av_pix_fmt(av_fmt))
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodecProbeReport {
    pub avcodec_loaded: bool,
    pub avcodec_soname: Option<String>,
    pub avutil_loaded: bool,
    pub avutil_soname: Option<String>,
    pub h264: bool,
    pub hevc: bool,
    pub av1: bool,
    pub error: Option<String>,
}

pub struct DecodedFrame {
    pub width: usize,
    pub height: usize,
    pub bgrx: Vec<u8>,
}

struct FfmpegApi {
    _avcodec: DynLib,
    _avutil: DynLib,
    avcodec_find_decoder_by_name: FnFindDecoderByName,
    avcodec_alloc_context3: FnAllocContext3,
    avcodec_open2: FnOpen2,
    avcodec_free_context: FnFreeContext,
    avcodec_send_packet: FnSendPacket,
    avcodec_receive_frame: FnReceiveFrame,
    avcodec_flush_buffers: FnFlushBuffers,
    av_packet_alloc: FnPacketAlloc,
    av_packet_free: FnPacketFree,
    av_new_packet: FnNewPacket,
    av_packet_unref: FnPacketUnref,
    av_frame_alloc: FnFrameAlloc,
    av_frame_free: FnFrameFree,
    av_frame_unref: FnFrameUnref,
    av_dict_set: Option<FnDictSet>,
    av_dict_free: Option<FnDictFree>,
    av_opt_get_int: Option<FnOptGetInt>,
    avutil_major: u32,
    pix_fmts: RuntimePixFmtTable,
}

impl FfmpegApi {
    fn load() -> Result<Self, String> {
        let avutil = DynLib::open_first(AVUTIL_CANDIDATES)?;
        let avcodec = DynLib::open_first(AVCODEC_CANDIDATES)?;
        unsafe {
            let avutil_version_fn: Option<FnAvutilVersion> = avutil.symbol("avutil_version").ok();
            let avutil_major = avutil_version_fn
                .map(|f| f() >> 16)
                .unwrap_or_else(|| {
                    avutil
                        .name()
                        .rsplit('.')
                        .next()
                        .and_then(|s| s.parse::<u32>().ok())
                        .unwrap_or(0)
                });
            let get_pix_fmt: Option<FnGetPixFmt> = avutil.symbol("av_get_pix_fmt").ok();
            let pix_fmts = RuntimePixFmtTable::from_loader(get_pix_fmt);
            Ok(Self {
                avcodec_find_decoder_by_name: avcodec.symbol("avcodec_find_decoder_by_name")?,
                avcodec_alloc_context3: avcodec.symbol("avcodec_alloc_context3")?,
                avcodec_open2: avcodec.symbol("avcodec_open2")?,
                avcodec_free_context: avcodec.symbol("avcodec_free_context")?,
                avcodec_send_packet: avcodec.symbol("avcodec_send_packet")?,
                avcodec_receive_frame: avcodec.symbol("avcodec_receive_frame")?,
                avcodec_flush_buffers: avcodec.symbol("avcodec_flush_buffers")?,
                av_packet_alloc: avcodec.symbol("av_packet_alloc")?,
                av_packet_free: avcodec.symbol("av_packet_free")?,
                av_new_packet: avcodec.symbol("av_new_packet")?,
                av_packet_unref: avcodec.symbol("av_packet_unref")?,
                av_frame_alloc: avutil.symbol("av_frame_alloc")?,
                av_frame_free: avutil.symbol("av_frame_free")?,
                av_frame_unref: avutil.symbol("av_frame_unref")?,
                av_dict_set: avutil.symbol("av_dict_set").ok(),
                av_dict_free: avutil.symbol("av_dict_free").ok(),
                av_opt_get_int: avutil.symbol("av_opt_get_int").ok(),
                avutil_major,
                pix_fmts,
                _avcodec: avcodec,
                _avutil: avutil,
            })
        }
    }

    fn has_decoder(&self, names: &[&str]) -> bool {
        names.iter().any(|name| {
            let Ok(c) = CString::new(*name) else {
                return false;
            };
            let ptr = unsafe { (self.avcodec_find_decoder_by_name)(c.as_ptr()) };
            !ptr.is_null()
        })
    }
}

// FFmpeg's native "av1" decoder can be a hardware-only wrapper. The Linux
// software path needs a decoder returning CPU-readable pixel buffers.
const AV1_SOFTWARE_DECODERS: &[&str] = &["libdav1d", "libaom-av1"];

pub fn probe_ffmpeg() -> CodecProbeReport {
    match FfmpegApi::load() {
        Ok(api) => CodecProbeReport {
            avcodec_loaded: true,
            avcodec_soname: Some(api._avcodec.name().to_string()),
            avutil_loaded: true,
            avutil_soname: Some(api._avutil.name().to_string()),
            h264: api.has_decoder(&["h264"]),
            hevc: api.has_decoder(&["hevc"]),
            av1: api.has_decoder(AV1_SOFTWARE_DECODERS),
            error: None,
        },
        Err(err) => CodecProbeReport {
            avcodec_loaded: false,
            avcodec_soname: None,
            avutil_loaded: false,
            avutil_soname: None,
            h264: false,
            hevc: false,
            av1: false,
            error: Some(err),
        },
    }
}

/// Dynamic FFmpeg video decoder using zero C headers and zero `AVCodecContext` field offsets.
pub struct FfmpegDecoder {
    api: FfmpegApi,
    ctx: *mut c_void,
    pkt: *mut c_void,
    frame: *mut c_void,
    codec_name: String,
    csd_buf: Vec<u8>,
    packet_scratch: Vec<u8>,
    bgrx_scratch: Vec<u8>,
}

unsafe impl Send for FfmpegDecoder {}

impl FfmpegDecoder {
    pub fn open_for_video_format(video_format: i32) -> Result<Self, String> {
        let candidates: &[&str] = if video_format & 0xF000 != 0 {
            AV1_SOFTWARE_DECODERS
        } else if video_format & 0x0F00 != 0 {
            &["hevc"]
        } else {
            &["h264"]
        };
        Self::open_candidates(candidates)
    }

    pub fn open_candidates(names: &[&str]) -> Result<Self, String> {
        let api = FfmpegApi::load()?;
        let mut chosen_codec: *const c_void = std::ptr::null();
        let mut chosen_name = String::new();
        for &name in names {
            let c = CString::new(name).map_err(|_| "invalid codec name".to_string())?;
            let ptr = unsafe { (api.avcodec_find_decoder_by_name)(c.as_ptr()) };
            if !ptr.is_null() {
                chosen_codec = ptr;
                chosen_name = name.to_string();
                break;
            }
        }
        if chosen_codec.is_null() {
            return Err(format!("no FFmpeg decoder found for {names:?}"));
        }

        let ctx = unsafe { (api.avcodec_alloc_context3)(chosen_codec) };
        if ctx.is_null() {
            return Err("avcodec_alloc_context3 returned null".to_string());
        }

        let mut opts: *mut c_void = null_mut();
        if let (Some(dict_set), Some(dict_free)) = (api.av_dict_set, api.av_dict_free) {
            let k_threads = CString::new("threads").unwrap();
            let v_threads = CString::new("4").unwrap();
            let k_flags = CString::new("flags").unwrap();
            let v_flags = CString::new("low_delay").unwrap();
            unsafe {
                dict_set(&mut opts, k_threads.as_ptr(), v_threads.as_ptr(), 0);
                dict_set(&mut opts, k_flags.as_ptr(), v_flags.as_ptr(), 0);
            }
            let open_rc = unsafe { (api.avcodec_open2)(ctx, chosen_codec, &mut opts) };
            unsafe { dict_free(&mut opts) };
            if open_rc < 0 {
                let mut ctx_ptr = ctx;
                unsafe { (api.avcodec_free_context)(&mut ctx_ptr) };
                return Err(format!("avcodec_open2({chosen_name}) failed: {open_rc}"));
            }
        } else {
            let open_rc = unsafe { (api.avcodec_open2)(ctx, chosen_codec, null_mut()) };
            if open_rc < 0 {
                let mut ctx_ptr = ctx;
                unsafe { (api.avcodec_free_context)(&mut ctx_ptr) };
                return Err(format!("avcodec_open2({chosen_name}) failed: {open_rc}"));
            }
        }

        let pkt = unsafe { (api.av_packet_alloc)() };
        let frame = unsafe { (api.av_frame_alloc)() };
        if pkt.is_null() || frame.is_null() {
            let mut p = pkt;
            let mut f = frame;
            let mut c = ctx;
            unsafe {
                if !p.is_null() {
                    (api.av_packet_free)(&mut p);
                }
                if !f.is_null() {
                    (api.av_frame_free)(&mut f);
                }
                (api.avcodec_free_context)(&mut c);
            }
            return Err("failed allocating AVPacket/AVFrame".to_string());
        }

        Ok(Self {
            api,
            ctx,
            pkt,
            frame,
            codec_name: chosen_name,
            csd_buf: Vec::with_capacity(256),
            packet_scratch: Vec::with_capacity(65_536),
            bgrx_scratch: Vec::new(),
        })
    }

    pub fn codec_name(&self) -> &str {
        &self.codec_name
    }

    pub fn backend_name(&self) -> &'static str {
        "software"
    }

    /// Accumulates VPS/SPS/PPS parameter sets until `BUFFER_TYPE_PICDATA` arrives.
    pub fn push_csd(&mut self, data: &[u8]) {
        self.csd_buf.extend_from_slice(data);
    }

    /// Clears pending CSD buffer (e.g. before a fresh IDR).
    pub fn clear_csd(&mut self) {
        self.csd_buf.clear();
    }

    pub fn flush(&mut self) {
        self.csd_buf.clear();
        unsafe {
            (self.api.avcodec_flush_buffers)(self.ctx);
        }
    }

    fn context_color_range_is_full(&self) -> bool {
        let Some(opt_get_int) = self.api.av_opt_get_int else {
            return false;
        };
        let mut color_range: i64 = 0;
        let rc = unsafe {
            opt_get_int(
                self.ctx,
                b"color_range\0".as_ptr() as *const c_char,
                0,
                &mut color_range,
            )
        };
        rc == 0 && color_range == i64::from(AVCOL_RANGE_JPEG)
    }

    /// Submits a picture slice (prepending any queued CSD) and returns any decoded BGRX32 frames.
    pub fn decode_picture(
        &mut self,
        pic_data: &[u8],
        convert_to_bgrx: bool,
        hdr_active: bool,
    ) -> Result<Vec<DecodedFrame>, i32> {
        self.packet_scratch.clear();
        if !self.csd_buf.is_empty() {
            self.packet_scratch.extend_from_slice(&self.csd_buf);
            self.csd_buf.clear();
        }
        self.packet_scratch.extend_from_slice(pic_data);
        if self.packet_scratch.is_empty() {
            return Ok(Vec::new());
        }

        let len = i32::try_from(self.packet_scratch.len()).map_err(|_| -22)?;
        let mut frames = Vec::new();
        let drain_frames = |decoder: &mut Self, out: &mut Vec<DecodedFrame>| -> Result<(), i32> {
            loop {
                let rc = unsafe { (decoder.api.avcodec_receive_frame)(decoder.ctx, decoder.frame) };
                if rc == -11 || rc == -541_478_725 {
                    // EAGAIN or AVERROR_EOF
                    break;
                }
                if rc < 0 {
                    return Err(rc);
                }
                let ctx_full_range = decoder.context_color_range_is_full();
                let frame_color_range =
                    unsafe { read_avframe_color_range(decoder.frame, decoder.api.avutil_major) };
                let decoded = unsafe {
                    extract_frame(
                        decoder.frame,
                        convert_to_bgrx,
                        hdr_active,
                        frame_color_range,
                        ctx_full_range,
                        Some(&decoder.api.pix_fmts),
                        &mut decoder.bgrx_scratch,
                    )
                };
                unsafe {
                    (decoder.api.av_frame_unref)(decoder.frame);
                }
                if let Some(f) = decoded {
                    out.push(f);
                }
            }
            Ok(())
        };

        unsafe {
            (self.api.av_packet_unref)(self.pkt);
            let alloc_rc = (self.api.av_new_packet)(self.pkt, len);
            if alloc_rc < 0 {
                return Err(alloc_rc);
            }
            let head = &*(self.pkt as *const AvPacketHead);
            if head.data.is_null() || head.size < len {
                (self.api.av_packet_unref)(self.pkt);
                return Err(-12);
            }
            std::ptr::copy_nonoverlapping(self.packet_scratch.as_ptr(), head.data, len as usize);
            let mut send_rc = (self.api.avcodec_send_packet)(self.ctx, self.pkt);
            if send_rc == -11 {
                // FFmpeg EAGAIN contract: drain buffered output frames, then re-submit the packet.
                if let Err(err) = drain_frames(self, &mut frames) {
                    (self.api.av_packet_unref)(self.pkt);
                    return Err(err);
                }
                send_rc = (self.api.avcodec_send_packet)(self.ctx, self.pkt);
            }
            (self.api.av_packet_unref)(self.pkt);
            if send_rc < 0 {
                return Err(send_rc);
            }
        }

        drain_frames(self, &mut frames)?;
        Ok(frames)
    }
}

unsafe fn extract_frame(
    frame_ptr: *const c_void,
    convert_to_bgrx: bool,
    hdr_active: bool,
    frame_color_range: Option<c_int>,
    ctx_full_range: bool,
    pix_fmts: Option<&RuntimePixFmtTable>,
    bgrx: &mut Vec<u8>,
) -> Option<DecodedFrame> {
    let f = &*(frame_ptr as *const AvFrameHead);
    let width = usize::try_from(f.width).ok()?;
    let height = usize::try_from(f.height).ok()?;
    if width == 0 || height == 0 {
        return None;
    }
    if !convert_to_bgrx {
        return Some(DecodedFrame {
            width,
            height,
            bgrx: Vec::new(),
        });
    }
    let expected_bgrx_len = width.checked_mul(height)?.checked_mul(4)?;

    let pix_fmt = match pix_fmts {
        Some(table) => table.resolve(f.format)?,
        None => PixelFormat::from_av_pix_fmt(f.format)?,
    };
    let full_range = if pix_fmt.is_jpeg_full_range() {
        true
    } else {
        match frame_color_range {
            Some(AVCOL_RANGE_JPEG) => true,
            Some(AVCOL_RANGE_MPEG) => false,
            _ => ctx_full_range,
        }
    };
    match pix_fmt {
        PixelFormat::Yuv420p | PixelFormat::Yuvj420p => {
            if f.data[0].is_null() || f.data[1].is_null() || f.data[2].is_null() {
                return None;
            }
            let ys = usize::try_from(f.linesize[0]).ok()?;
            let us = usize::try_from(f.linesize[1]).ok()?;
            let vs = usize::try_from(f.linesize[2]).ok()?;
            let chroma_w = width.div_ceil(2);
            let chroma_h = height.div_ceil(2);
            if ys < width || us < chroma_w || vs < chroma_w {
                return None;
            }
            let y_len = ys.checked_mul(height)?;
            let u_len = us.checked_mul(chroma_h)?;
            let v_len = vs.checked_mul(chroma_h)?;
            let y_slice = std::slice::from_raw_parts(f.data[0], y_len);
            let u_slice = std::slice::from_raw_parts(f.data[1], u_len);
            let v_slice = std::slice::from_raw_parts(f.data[2], v_len);
            yuv420p_to_bgrx(
                y_slice, u_slice, v_slice, ys, us, vs, width, height, full_range, bgrx,
            );
        }
        PixelFormat::Nv12 => {
            if f.data[0].is_null() || f.data[1].is_null() {
                return None;
            }
            let ys = usize::try_from(f.linesize[0]).ok()?;
            let uvs = usize::try_from(f.linesize[1]).ok()?;
            let uv_min = width.div_ceil(2).checked_mul(2)?;
            let chroma_h = height.div_ceil(2);
            if ys < width || uvs < uv_min {
                return None;
            }
            let y_len = ys.checked_mul(height)?;
            let uv_len = uvs.checked_mul(chroma_h)?;
            let y_slice = std::slice::from_raw_parts(f.data[0], y_len);
            let uv_slice = std::slice::from_raw_parts(f.data[1], uv_len);
            nv12_to_bgrx(y_slice, uv_slice, ys, uvs, width, height, full_range, bgrx);
        }
        PixelFormat::Yuv444p | PixelFormat::Yuvj444p => {
            if f.data[0].is_null() || f.data[1].is_null() || f.data[2].is_null() {
                return None;
            }
            let ys = usize::try_from(f.linesize[0]).ok()?;
            let us = usize::try_from(f.linesize[1]).ok()?;
            let vs = usize::try_from(f.linesize[2]).ok()?;
            if ys < width || us < width || vs < width {
                return None;
            }
            let y_len = ys.checked_mul(height)?;
            let u_len = us.checked_mul(height)?;
            let v_len = vs.checked_mul(height)?;
            let y_slice = std::slice::from_raw_parts(f.data[0], y_len);
            let u_slice = std::slice::from_raw_parts(f.data[1], u_len);
            let v_slice = std::slice::from_raw_parts(f.data[2], v_len);
            yuv444p_to_bgrx(
                y_slice, u_slice, v_slice, ys, us, vs, width, height, full_range, bgrx,
            );
        }
        PixelFormat::Yuv420p10le => {
            if f.data[0].is_null() || f.data[1].is_null() || f.data[2].is_null() {
                return None;
            }
            let ys = usize::try_from(f.linesize[0]).ok()?;
            let us = usize::try_from(f.linesize[1]).ok()?;
            let vs = usize::try_from(f.linesize[2]).ok()?;
            let y_min = width.checked_mul(2)?;
            let chroma_min = width.div_ceil(2).checked_mul(2)?;
            let chroma_h = height.div_ceil(2);
            if ys < y_min || us < chroma_min || vs < chroma_min {
                return None;
            }
            let y_len = ys.checked_mul(height)?;
            let u_len = us.checked_mul(chroma_h)?;
            let v_len = vs.checked_mul(chroma_h)?;
            let y_slice = std::slice::from_raw_parts(f.data[0], y_len);
            let u_slice = std::slice::from_raw_parts(f.data[1], u_len);
            let v_slice = std::slice::from_raw_parts(f.data[2], v_len);
            if hdr_active {
                yuv420p10le_hdr_to_bgrx(y_slice, u_slice, v_slice, ys, us, vs, width, height, bgrx);
            } else {
                yuv420p10le_to_bgrx(
                    y_slice, u_slice, v_slice, ys, us, vs, width, height, full_range, bgrx,
                );
            }
        }
        PixelFormat::Yuv444p10le => {
            if f.data[0].is_null() || f.data[1].is_null() || f.data[2].is_null() {
                return None;
            }
            let ys = usize::try_from(f.linesize[0]).ok()?;
            let us = usize::try_from(f.linesize[1]).ok()?;
            let vs = usize::try_from(f.linesize[2]).ok()?;
            let row_min = width.checked_mul(2)?;
            if ys < row_min || us < row_min || vs < row_min {
                return None;
            }
            let y_len = ys.checked_mul(height)?;
            let u_len = us.checked_mul(height)?;
            let v_len = vs.checked_mul(height)?;
            let y_slice = std::slice::from_raw_parts(f.data[0], y_len);
            let u_slice = std::slice::from_raw_parts(f.data[1], u_len);
            let v_slice = std::slice::from_raw_parts(f.data[2], v_len);
            yuv444p10le_to_bgrx(
                y_slice, u_slice, v_slice, ys, us, vs, width, height, full_range, bgrx,
            );
        }
        PixelFormat::P010le => {
            if f.data[0].is_null() || f.data[1].is_null() {
                return None;
            }
            let ys = usize::try_from(f.linesize[0]).ok()?;
            let uvs = usize::try_from(f.linesize[1]).ok()?;
            let y_min = width.checked_mul(2)?;
            let uv_min = width.div_ceil(2).checked_mul(4)?;
            let chroma_h = height.div_ceil(2);
            if ys < y_min || uvs < uv_min {
                return None;
            }
            let y_len = ys.checked_mul(height)?;
            let uv_len = uvs.checked_mul(chroma_h)?;
            let y_slice = std::slice::from_raw_parts(f.data[0], y_len);
            let uv_slice = std::slice::from_raw_parts(f.data[1], uv_len);
            if hdr_active {
                p010le_hdr_to_bgrx(y_slice, uv_slice, ys, uvs, width, height, bgrx);
            } else {
                p010le_to_bgrx(y_slice, uv_slice, ys, uvs, width, height, full_range, bgrx);
            }
        }
    }
    if bgrx.len() != expected_bgrx_len {
        bgrx.clear();
        return None;
    }
    Some(DecodedFrame {
        width,
        height,
        bgrx: std::mem::take(bgrx),
    })
}

impl Drop for FfmpegDecoder {
    fn drop(&mut self) {
        unsafe {
            if !self.frame.is_null() {
                (self.api.av_frame_free)(&mut self.frame);
            }
            if !self.pkt.is_null() {
                (self.api.av_packet_free)(&mut self.pkt);
            }
            if !self.ctx.is_null() {
                (self.api.avcodec_free_context)(&mut self.ctx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn av_struct_header_offsets_match_ffmpeg_abi() {
        assert_eq!(std::mem::offset_of!(AvPacketHead, data), 24);
        assert_eq!(std::mem::offset_of!(AvPacketHead, size), 32);
        assert_eq!(std::mem::offset_of!(AvFrameHead, linesize), 64);
        assert_eq!(std::mem::offset_of!(AvFrameHead, width), 104);
        assert_eq!(std::mem::offset_of!(AvFrameHead, height), 108);
        assert_eq!(std::mem::offset_of!(AvFrameHead, format), 116);
        assert_eq!(std::mem::offset_of!(AvFrame56, color_range), 384);
        assert_eq!(std::mem::offset_of!(AvFrame57_58, color_range), 320);
        assert_eq!(std::mem::offset_of!(AvFrame59, color_range), 296);
        assert_eq!(std::mem::offset_of!(AvFrame60, color_range), 280);
    }

    #[test]
    fn extract_frame_supports_p010le_and_returns_none_on_invalid_bounds() {
        let mut y = Vec::new();
        for _ in 0..4 {
            y.extend_from_slice(&(940u16 << 6).to_le_bytes());
        }
        let mut uv = Vec::new();
        uv.extend_from_slice(&(512u16 << 6).to_le_bytes());
        uv.extend_from_slice(&(512u16 << 6).to_le_bytes());

        let mut frame = AvFrame60 {
            head: AvFrameHead {
                data: [
                    y.as_mut_ptr(),
                    uv.as_mut_ptr(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                ],
                linesize: [4, 4, 0, 0, 0, 0, 0, 0],
                extended_data: null_mut(),
                width: 2,
                height: 2,
                nb_samples: 0,
                format: 158, // AV_PIX_FMT_P010LE
            },
            pict_type: 0,
            sample_aspect_ratio: [0, 1],
            pts: 0,
            pkt_dts: 0,
            time_base: [0, 1],
            quality: 0,
            opaque: null_mut(),
            repeat_pict: 0,
            sample_rate: 0,
            buf: [null_mut(); 8],
            extended_buf: null_mut(),
            nb_extended_buf: 0,
            side_data: null_mut(),
            nb_side_data: 0,
            flags: 0,
            color_range: AVCOL_RANGE_MPEG,
        };

        let mut scratch = Vec::new();
        let cr = unsafe { read_avframe_color_range((&frame as *const AvFrame60).cast(), 60) };
        assert_eq!(cr, Some(AVCOL_RANGE_MPEG));
        let decoded = unsafe {
            extract_frame(
                (&frame as *const AvFrame60).cast(),
                true,
                false,
                cr,
                false,
                None,
                &mut scratch,
            )
        }
        .expect("valid P010LE frame must decode");
        assert_eq!(decoded.width, 2);
        assert_eq!(decoded.height, 2);
        assert_eq!(decoded.bgrx.len(), 16);
        assert_eq!(&decoded.bgrx[0..4], &[255, 255, 255, 255]);

        // Under-sized stride must return None rather than Some with empty bgrx
        frame.head.linesize[1] = 2;
        let bad = unsafe {
            extract_frame(
                (&frame as *const AvFrame60).cast(),
                true,
                false,
                cr,
                false,
                None,
                &mut scratch,
            )
        };
        assert!(bad.is_none());
    }

    #[test]
    fn probe_ffmpeg_runs_cleanly_on_any_platform() {
        let report = probe_ffmpeg();
        if report.avcodec_loaded {
            assert!(report.avcodec_soname.is_some());
        } else {
            assert!(report.error.is_some());
        }
    }
}
