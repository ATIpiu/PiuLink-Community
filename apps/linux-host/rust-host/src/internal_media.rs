//! Pure-Rust FFmpeg-compatible media capture & encoding fallback for Linux Host.
//!
//! When system `ffmpeg` CLI is absent (e.g. minimal Ubuntu/Wayland systems that
//! only ship runtime `.so` libraries and/or GStreamer), `piulink-linux-host` can
//! be pointed to via `PIULINK_FFMPEG` so `piulink-stream-host` works end-to-end
//! for both video (GStreamer `x264enc`/`vah264enc` or pure-Rust H.264 Baseline
//! `I_PCM` Annex-B) and audio (`libpulse-simple.so.0` + `libopus.so.0`).

use anyhow::{bail, Result};
use std::io::{self, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaMode {
    Audio {
        monitor: String,
        frame_duration_ms: u32,
        bitrate_bps: u32,
    },
    Video {
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
        is_testsrc: bool,
        draw_mouse: bool,
        encoder: String,
    },
}

/// Returns `true` when CLI arguments look like an `ffmpeg` invocation from
/// `piulink-stream-host` rather than a `piulink-linux-host` subcommand.
pub fn is_ffmpeg_compat_invocation(args: &[String]) -> bool {
    matches!(
        args.first().map(String::as_str),
        Some("-nostdin" | "-loglevel" | "-fflags" | "-f")
    )
}

pub fn parse_ffmpeg_args(args: &[String]) -> Result<MediaMode> {
    let mut format = String::new();
    let mut input = String::new();
    let mut frame_duration_ms = 5u32;
    let mut audio_bitrate_bps = 128_000u32;
    let mut width = 1280u32;
    let mut height = 720u32;
    let mut fps = 30u32;
    let mut video_bitrate_kbps = 8_000u32;
    let mut draw_mouse = false;
    let mut encoder = String::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-f" => {
                if let Some(val) = args.get(i + 1) {
                    if format.is_empty() {
                        format = val.clone();
                    }
                    i += 1;
                }
            }
            "-i" => {
                if let Some(val) = args.get(i + 1) {
                    input = val.clone();
                    if let Some(rest) = val.strip_prefix("testsrc2=") {
                        for part in rest.split(':') {
                            if let Some(sz) = part.strip_prefix("size=") {
                                if let Some((w, h)) = sz.split_once('x') {
                                    if let (Ok(pw), Ok(ph)) = (w.parse(), h.parse()) {
                                        width = pw;
                                        height = ph;
                                    }
                                }
                            } else if let Some(r) = part.strip_prefix("rate=") {
                                if let Ok(pf) = r.parse() {
                                    fps = pf;
                                }
                            }
                        }
                    }
                    i += 1;
                }
            }
            "-framerate" => {
                if let Some(val) = args.get(i + 1).and_then(|v| v.parse().ok()) {
                    fps = val;
                    i += 1;
                }
            }
            "-draw_mouse" => {
                if let Some(val) = args.get(i + 1) {
                    draw_mouse = val == "1";
                    i += 1;
                }
            }
            "-vf" => {
                if let Some(val) = args.get(i + 1) {
                    if let Some(after) = val.strip_prefix("scale=") {
                        let mut parts = after.split(':');
                        if let (Some(w), Some(h)) = (parts.next(), parts.next()) {
                            if let (Ok(pw), Ok(ph)) = (w.parse(), h.parse()) {
                                width = pw;
                                height = ph;
                            }
                        }
                    }
                    i += 1;
                }
            }
            "-c:v" => {
                if let Some(val) = args.get(i + 1) {
                    encoder = val.clone();
                    i += 1;
                }
            }
            "-b:v" => {
                if let Some(val) = args.get(i + 1) {
                    let trimmed = val.trim_end_matches('k');
                    if let Ok(kb) = trimmed.parse() {
                        video_bitrate_kbps = kb;
                    }
                    i += 1;
                }
            }
            "-frame_duration" => {
                if let Some(val) = args.get(i + 1).and_then(|v| v.parse().ok()) {
                    frame_duration_ms = val;
                    i += 1;
                }
            }
            "-b:a" => {
                if let Some(val) = args.get(i + 1) {
                    if let Some(k) = val.strip_suffix('k') {
                        if let Ok(kb) = k.parse::<u32>() {
                            audio_bitrate_bps = kb * 1000;
                        }
                    } else if let Ok(b) = val.parse::<u32>() {
                        audio_bitrate_bps = b;
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }

    if format == "pulse" {
        Ok(MediaMode::Audio {
            monitor: if input.is_empty() {
                "@DEFAULT_MONITOR@".to_string()
            } else {
                input
            },
            frame_duration_ms: frame_duration_ms.clamp(5, 60),
            bitrate_bps: audio_bitrate_bps.clamp(16_000, 512_000),
        })
    } else if format == "x11grab" || format == "lavfi" {
        Ok(MediaMode::Video {
            width: (width.max(64)) & !1,
            height: (height.max(64)) & !1,
            fps: fps.clamp(1, 120),
            bitrate_kbps: video_bitrate_kbps.max(500),
            is_testsrc: format == "lavfi",
            draw_mouse,
            encoder,
        })
    } else {
        bail!("Unsupported internal-media format: {format:?}")
    }
}

pub fn run_ffmpeg_compat(args: &[String]) -> Result<()> {
    match parse_ffmpeg_args(args)? {
        MediaMode::Audio {
            monitor,
            frame_duration_ms,
            bitrate_bps,
        } => run_audio_stream(&monitor, frame_duration_ms, bitrate_bps),
        MediaMode::Video {
            width,
            height,
            fps,
            bitrate_kbps,
            is_testsrc,
            draw_mouse,
            encoder,
        } => run_video_stream(width, height, fps, bitrate_kbps, is_testsrc, draw_mouse, &encoder),
    }
}

fn run_video_stream(
    width: u32,
    height: u32,
    fps: u32,
    bitrate_kbps: u32,
    is_testsrc: bool,
    draw_mouse: bool,
    encoder: &str,
) -> Result<()> {
    // Prefer GStreamer when available for full-speed x264 / VA-API H.264 compression.
    if let Ok(status) = try_run_gstreamer_video(
        width,
        height,
        fps,
        bitrate_kbps,
        is_testsrc,
        draw_mouse,
        encoder,
    ) {
        if status.success() {
            return Ok(());
        }
    }

    // Pure-Rust fallback: H.264 Baseline I_PCM Annex-B animated test pattern.
    let mut stdout = io::stdout().lock();
    let frame_period = Duration::from_secs_f64(1.0 / f64::from(fps.min(15).max(1)));
    let mut frame_idx = 0u32;
    loop {
        let started = Instant::now();
        let au = encode_h264_ipcm_test_frame(width, height, frame_idx);
        if stdout.write_all(&au).is_err() || stdout.flush().is_err() {
            break;
        }
        frame_idx = frame_idx.wrapping_add(1);
        if let Some(rem) = frame_period.checked_sub(started.elapsed()) {
            std::thread::sleep(rem);
        }
    }
    Ok(())
}

fn build_gstreamer_video_args(
    width: u32,
    height: u32,
    fps: u32,
    bitrate_kbps: u32,
    is_testsrc: bool,
    draw_mouse: bool,
    encoder: &str,
) -> Vec<String> {
    let fps = fps.max(1);
    let gop = (fps / 2).max(15);
    let is_hevc = encoder.contains("265") || encoder.contains("hevc");
    let is_vaapi = encoder.contains("vaapi") || encoder == "vah264enc" || encoder == "vah265enc";
    let is_nvenc = encoder.contains("nvenc") || encoder == "nvh264enc" || encoder == "nvh265enc";

    let mut args = vec!["-q".to_string()];
    if is_testsrc {
        args.extend([
            "videotestsrc".into(),
            "is-live=true".into(),
            "pattern=smpte".into(),
        ]);
    } else if std::env::var("PIULINK_CAPTURE_SOURCE")
        .map(|v| v.eq_ignore_ascii_case("pipewire"))
        .unwrap_or(false)
    {
        args.extend(["pipewiresrc".into(), "do-timestamp=true".into()]);
    } else {
        let use_damage = matches!(std::env::var("PIULINK_XIMAGESRC_DAMAGE").as_deref(), Ok("1"));
        args.extend([
            "ximagesrc".into(),
            format!("use-damage={}", if use_damage { "true" } else { "false" }),
            format!("show-pointer={}", if draw_mouse { "true" } else { "false" }),
        ]);
    }
    args.extend([
        "!".into(),
        format!("video/x-raw,framerate={fps}/1"),
        "!".into(),
        "videoscale".into(),
        "!".into(),
        "videoconvert".into(),
        "!".into(),
        format!("video/x-raw,format=I420,width={width},height={height}"),
        "!".into(),
    ]);
    if is_hevc {
        if is_nvenc {
            args.extend([
                "nvh265enc".into(),
                "preset=low-latency-hq".into(),
                "zerolatency=true".into(),
                format!("bitrate={bitrate_kbps}"),
                format!("gop-size={gop}"),
            ]);
        } else if is_vaapi {
            args.extend([
                "vah265enc".into(),
                format!("bitrate={bitrate_kbps}"),
                "rate-control=cbr".into(),
                format!("key-int-max={gop}"),
            ]);
        } else {
            args.extend([
                "x265enc".into(),
                "tune=zerolatency".into(),
                "speed-preset=ultrafast".into(),
                format!("bitrate={bitrate_kbps}"),
                format!("key-int-max={gop}"),
            ]);
        }
        args.extend([
            "!".into(),
            "h265parse".into(),
            "config-interval=-1".into(),
            "!".into(),
            "video/x-h265,stream-format=byte-stream,alignment=au".into(),
        ]);
    } else {
        if is_nvenc {
            args.extend([
                "nvh264enc".into(),
                "preset=low-latency-hq".into(),
                "zerolatency=true".into(),
                format!("bitrate={bitrate_kbps}"),
                format!("gop-size={gop}"),
            ]);
        } else if is_vaapi {
            args.extend([
                "vah264enc".into(),
                format!("bitrate={bitrate_kbps}"),
                "rate-control=cbr".into(),
                format!("key-int-max={gop}"),
            ]);
        } else {
            args.extend([
                "x264enc".into(),
                "tune=zerolatency".into(),
                "speed-preset=ultrafast".into(),
                format!("bitrate={bitrate_kbps}"),
                format!("key-int-max={gop}"),
                "bframes=0".into(),
                "aud=true".into(),
                "byte-stream=true".into(),
            ]);
        }
        args.extend([
            "!".into(),
            "h264parse".into(),
            "config-interval=-1".into(),
            "!".into(),
            "video/x-h264,stream-format=byte-stream,alignment=au".into(),
        ]);
    }
    args.extend(["!".into(), "fdsink".into(), "fd=1".into()]);
    args
}

fn try_run_gstreamer_video(
    width: u32,
    height: u32,
    fps: u32,
    bitrate_kbps: u32,
    is_testsrc: bool,
    draw_mouse: bool,
    encoder: &str,
) -> io::Result<std::process::ExitStatus> {
    let args = build_gstreamer_video_args(
        width,
        height,
        fps,
        bitrate_kbps,
        is_testsrc,
        draw_mouse,
        encoder,
    );

    Command::new("gst-launch-1.0")
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
}

fn advance_silence_deadline(next_due: &mut Instant, now: Instant, period: Duration) -> Duration {
    *next_due += period;
    if now.saturating_duration_since(*next_due) > Duration::from_millis(50) {
        *next_due = now + period;
    }
    next_due.saturating_duration_since(now)
}

#[cfg(unix)]
fn run_audio_stream(monitor: &str, frame_duration_ms: u32, bitrate_bps: u32) -> Result<()> {
    use std::ffi::{c_char, c_int, c_void, CString};
    use std::mem::transmute;
    use std::ptr::{null, null_mut};

    const RTLD_LAZY: c_int = 1;
    const RTLD_LOCAL: c_int = 0;
    const OPUS_APPLICATION_RESTRICTED_LOWDELAY: c_int = 2051;
    const OPUS_SET_BITRATE_REQUEST: c_int = 4002;
    const OPUS_SET_VBR_REQUEST: c_int = 4006;
    const PA_STREAM_RECORD: c_int = 2;
    const PA_SAMPLE_S16LE: c_int = 3;

    #[repr(C)]
    struct PaSampleSpec {
        format: c_int,
        rate: u32,
        channels: u8,
    }

    type OpusEncoderCreateFn = unsafe extern "C" fn(i32, c_int, c_int, *mut c_int) -> *mut c_void;
    type OpusEncoderCtlIntFn = unsafe extern "C" fn(*mut c_void, c_int, i32) -> c_int;
    type OpusEncodeFn = unsafe extern "C" fn(*mut c_void, *const i16, c_int, *mut u8, i32) -> i32;
    type OpusPacketPadFn = unsafe extern "C" fn(*mut u8, i32, i32) -> c_int;
    type OpusEncoderDestroyFn = unsafe extern "C" fn(*mut c_void);

    type PaSimpleNewFn = unsafe extern "C" fn(
        *const c_char,
        *const c_char,
        c_int,
        *const c_char,
        *const c_char,
        *const PaSampleSpec,
        *const c_void,
        *const c_void,
        *mut c_int,
    ) -> *mut c_void;
    type PaSimpleReadFn = unsafe extern "C" fn(*mut c_void, *mut c_void, usize, *mut c_int) -> c_int;
    type PaSimpleFreeFn = unsafe extern "C" fn(*mut c_void);

    let opus_bytes = ((bitrate_bps / 8_000) * frame_duration_ms) as usize;
    let frame_samples = (48 * frame_duration_ms) as usize; // 48kHz per channel
    let mut pcm = vec![0i16; frame_samples * 2];
    let mut encoded = vec![0u8; opus_bytes.max(128)];
    let period = Duration::from_millis(u64::from(frame_duration_ms));

    unsafe {
        let opus_lib = libc::dlopen(c"libopus.so.0".as_ptr(), RTLD_LAZY | RTLD_LOCAL);
        if opus_lib.is_null() {
            bail!("libopus.so.0 not available");
        }
        let create: OpusEncoderCreateFn =
            transmute(libc::dlsym(opus_lib, c"opus_encoder_create".as_ptr()));
        let ctl: OpusEncoderCtlIntFn =
            transmute(libc::dlsym(opus_lib, c"opus_encoder_ctl".as_ptr()));
        let encode: OpusEncodeFn = transmute(libc::dlsym(opus_lib, c"opus_encode".as_ptr()));
        let pad: OpusPacketPadFn = transmute(libc::dlsym(opus_lib, c"opus_packet_pad".as_ptr()));
        let destroy: OpusEncoderDestroyFn =
            transmute(libc::dlsym(opus_lib, c"opus_encoder_destroy".as_ptr()));

        let mut err: c_int = 0;
        let enc = create(48_000, 2, OPUS_APPLICATION_RESTRICTED_LOWDELAY, &mut err);
        if enc.is_null() || err != 0 {
            bail!("opus_encoder_create failed with code {err}");
        }
        ctl(enc, OPUS_SET_VBR_REQUEST, 0);
        ctl(enc, OPUS_SET_BITRATE_REQUEST, bitrate_bps as i32);

        // Optional PulseAudio / PipeWire-Pulse capture.
        let mut pa_handle: *mut c_void = null_mut();
        let mut pa_read_fn: Option<PaSimpleReadFn> = None;
        let mut pa_free_fn: Option<PaSimpleFreeFn> = None;
        let pa_lib = libc::dlopen(c"libpulse-simple.so.0".as_ptr(), RTLD_LAZY | RTLD_LOCAL);
        if !pa_lib.is_null() {
            let pa_new_ptr = libc::dlsym(pa_lib, c"pa_simple_new".as_ptr());
            let pa_read_ptr = libc::dlsym(pa_lib, c"pa_simple_read".as_ptr());
            let pa_free_ptr = libc::dlsym(pa_lib, c"pa_simple_free".as_ptr());
            if !pa_new_ptr.is_null() && !pa_read_ptr.is_null() && !pa_free_ptr.is_null() {
                let pa_new: PaSimpleNewFn = transmute(pa_new_ptr);
                let spec = PaSampleSpec {
                    format: PA_SAMPLE_S16LE,
                    rate: 48_000,
                    channels: 2,
                };
                let dev_c = if monitor == "@DEFAULT_MONITOR@" || monitor.is_empty() {
                    None
                } else {
                    CString::new(monitor).ok()
                };
                let mut pa_err: c_int = 0;
                pa_handle = pa_new(
                    null(),
                    c"PiuLink Host".as_ptr(),
                    PA_STREAM_RECORD,
                    dev_c.as_ref().map_or(null(), |c| c.as_ptr()),
                    c"Desktop Audio".as_ptr(),
                    &spec,
                    null(),
                    null(),
                    &mut pa_err,
                );
                if !pa_handle.is_null() {
                    pa_read_fn = Some(transmute(pa_read_ptr));
                    pa_free_fn = Some(transmute(pa_free_ptr));
                }
            }
        }

        let mut stdout = io::stdout().lock();
        let mut next_due = Instant::now();
        loop {
            if let (Some(read_fn), false) = (pa_read_fn, pa_handle.is_null()) {
                let mut pa_err: c_int = 0;
                if read_fn(
                    pa_handle,
                    pcm.as_mut_ptr().cast(),
                    pcm.len() * std::mem::size_of::<i16>(),
                    &mut pa_err,
                ) < 0
                {
                    pcm.fill(0);
                    if let Some(free_fn) = pa_free_fn {
                        free_fn(pa_handle);
                    }
                    pa_handle = null_mut();
                    next_due = Instant::now();
                }
            } else {
                pcm.fill(0);
            }

            let written = encode(
                enc,
                pcm.as_ptr(),
                frame_samples as c_int,
                encoded.as_mut_ptr(),
                opus_bytes as i32,
            );
            if written > 0 {
                let w = written as usize;
                if w < opus_bytes {
                    let _ = pad(encoded.as_mut_ptr(), written, opus_bytes as i32);
                }
                if stdout.write_all(&encoded[..opus_bytes]).is_err() || stdout.flush().is_err() {
                    break;
                }
            }

            if pa_handle.is_null() {
                let rem = advance_silence_deadline(&mut next_due, Instant::now(), period);
                if !rem.is_zero() {
                    std::thread::sleep(rem);
                }
            }
        }

        if let (Some(free_fn), false) = (pa_free_fn, pa_handle.is_null()) {
            free_fn(pa_handle);
        }
        destroy(enc);
    }
    Ok(())
}

#[cfg(not(unix))]
fn run_audio_stream(_monitor: &str, _frame_duration_ms: u32, _bitrate_bps: u32) -> Result<()> {
    bail!("internal Linux audio capture requires Unix")
}

// ---------------------------------------------------------------------------
// Minimal spec-compliant H.264 Baseline I_PCM Annex-B encoder (pure Rust)
// ---------------------------------------------------------------------------

struct BitWriter {
    buf: Vec<u8>,
    cur: u8,
    bits: u8,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            buf: Vec::new(),
            cur: 0,
            bits: 0,
        }
    }

    fn write_bit(&mut self, bit: u8) {
        self.cur = (self.cur << 1) | (bit & 1);
        self.bits += 1;
        if self.bits == 8 {
            self.buf.push(self.cur);
            self.cur = 0;
            self.bits = 0;
        }
    }

    fn write_bits(&mut self, val: u32, count: u8) {
        for shift in (0..count).rev() {
            self.write_bit(((val >> shift) & 1) as u8);
        }
    }

    fn write_ue(&mut self, val: u32) {
        let code_num = val + 1;
        let bit_len = 32 - code_num.leading_zeros();
        for _ in 0..(bit_len - 1) {
            self.write_bit(0);
        }
        self.write_bits(code_num, bit_len as u8);
    }

    fn write_se(&mut self, val: i32) {
        let code_num = if val <= 0 {
            ((-val) as u32) * 2
        } else {
            (val as u32) * 2 - 1
        };
        self.write_ue(code_num);
    }

    fn byte_align_zero(&mut self) {
        while self.bits != 0 {
            self.write_bit(0);
        }
    }

    fn write_rbsp_trailing_bits(&mut self) {
        self.write_bit(1);
        self.byte_align_zero();
    }

    fn push_raw_bytes_aligned(&mut self, bytes: &[u8]) {
        debug_assert_eq!(self.bits, 0);
        self.buf.extend_from_slice(bytes);
    }
}

fn push_nal_annexb(out: &mut Vec<u8>, nal_header: u8, rbsp: &[u8]) {
    out.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, nal_header]);
    let mut zero_run = 0u8;
    for &b in rbsp {
        if zero_run >= 2 && b <= 3 {
            out.push(0x03);
            zero_run = 0;
        }
        out.push(b);
        if b == 0 {
            zero_run = zero_run.saturating_add(1);
        } else {
            zero_run = 0;
        }
    }
}

/// Encodes a single valid H.264 Baseline `I_PCM` Annex-B Access Unit
/// (`AUD` + `SPS` + `PPS` + `IDR` slice) with animated color bars.
pub fn encode_h264_ipcm_test_frame(width: u32, height: u32, frame_idx: u32) -> Vec<u8> {
    let mb_w = width.div_ceil(16).max(1);
    let mb_h = height.div_ceil(16).max(1);
    let crop_right = (mb_w * 16 - width) / 2;
    let crop_bottom = (mb_h * 16 - height) / 2;

    let mut out = Vec::with_capacity((mb_w * mb_h * 386) as usize + 128);

    // 1. AUD NAL (type 9, primary_pic_type = 0 -> I)
    out.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x09, 0x10]);

    // 2. SPS NAL (type 7, Baseline profile 66, level 4.0)
    let mut sps = BitWriter::new();
    sps.write_bits(66, 8); // profile_idc = Baseline
    sps.write_bits(0xC0, 8); // constraint_set0_flag=1, constraint_set1_flag=1
    sps.write_bits(40, 8); // level_idc = 4.0
    sps.write_ue(0); // seq_parameter_set_id
    sps.write_ue(0); // log2_max_frame_num_minus4
    sps.write_ue(0); // pic_order_cnt_type = 0
    sps.write_ue(0); // log2_max_pic_order_cnt_lsb_minus4
    sps.write_ue(1); // max_num_ref_frames
    sps.write_bit(0); // gaps_in_frame_num_value_allowed_flag
    sps.write_ue(mb_w - 1);
    sps.write_ue(mb_h - 1);
    sps.write_bit(1); // frame_mbs_only_flag = 1
    sps.write_bit(0); // direct_8x8_inference_flag
    if crop_right > 0 || crop_bottom > 0 {
        sps.write_bit(1); // frame_cropping_flag
        sps.write_ue(0); // left
        sps.write_ue(crop_right);
        sps.write_ue(0); // top
        sps.write_ue(crop_bottom);
    } else {
        sps.write_bit(0);
    }
    sps.write_bit(0); // vui_parameters_present_flag
    sps.write_rbsp_trailing_bits();
    push_nal_annexb(&mut out, 0x67, &sps.buf);

    // 3. PPS NAL (type 8)
    let mut pps = BitWriter::new();
    pps.write_ue(0); // pic_parameter_set_id
    pps.write_ue(0); // seq_parameter_set_id
    pps.write_bit(0); // entropy_coding_mode_flag = CAVLC
    pps.write_bit(0); // bottom_field_pic_order_in_frame_present_flag
    pps.write_ue(0); // num_slice_groups_minus1
    pps.write_ue(0); // num_ref_idx_l0_default_active_minus1
    pps.write_ue(0); // num_ref_idx_l1_default_active_minus1
    pps.write_bit(0); // weighted_pred_flag
    pps.write_bits(0, 2); // weighted_bipred_idc
    pps.write_se(0); // pic_init_qp_minus26
    pps.write_se(0); // pic_init_qs_minus26
    pps.write_se(0); // chroma_qp_index_offset
    pps.write_bit(0); // deblocking_filter_control_present_flag
    pps.write_bit(0); // constrained_intra_pred_flag
    pps.write_bit(0); // redundant_pic_cnt_present_flag
    pps.write_rbsp_trailing_bits();
    push_nal_annexb(&mut out, 0x68, &pps.buf);

    // 4. IDR Slice NAL (type 5) with I_PCM macroblocks (BT.601 clamped 16..235)
    let mut slice = BitWriter::new();
    slice.write_ue(0); // first_mb_in_slice
    slice.write_ue(7); // slice_type = 7 (I)
    slice.write_ue(0); // pic_parameter_set_id
    slice.write_bits(0, 4); // frame_num (4 bits since log2_max_frame_num_minus4 == 0)
    slice.write_ue(frame_idx & 0xFFFF); // idr_pic_id
    slice.write_bits(0, 4); // pic_order_cnt_lsb
    slice.write_bit(0); // no_output_of_prior_pics_flag
    slice.write_bit(0); // long_term_reference_flag
    slice.write_se(0); // slice_qp_delta

    // 8 classic SMPTE-ish YUV color bars (TV range 16..235 so 0x00 never occurs)
    const BARS: [(u8, u8, u8); 8] = [
        (235, 128, 128), // White
        (210, 16, 146),  // Yellow
        (170, 166, 16),  // Cyan
        (145, 54, 34),   // Green
        (106, 202, 222), // Magenta
        (81, 90, 240),   // Red
        (41, 240, 110),  // Blue
        (24, 128, 128),  // Dark slate
    ];
    let mut mb_buf = [0u8; 384];
    let shift = frame_idx % mb_w;
    for my in 0..mb_h {
        for mx in 0..mb_w {
            let bar = (((mx + shift) * 8) / mb_w) as usize % BARS.len();
            let (y, cb, cr) = if my == (frame_idx % mb_h) && mx == shift {
                (235, 128, 128)
            } else {
                BARS[bar]
            };
            mb_buf[..256].fill(y);
            mb_buf[256..320].fill(cb);
            mb_buf[320..384].fill(cr);
            slice.write_ue(25); // I_PCM
            slice.byte_align_zero();
            slice.push_raw_bytes_aligned(&mb_buf);
        }
    }
    slice.write_rbsp_trailing_bits();
    push_nal_annexb(&mut out, 0x65, &slice.buf);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_audio_and_video_ffmpeg_compat_args() {
        let audio_args: Vec<String> = [
            "-nostdin",
            "-loglevel",
            "error",
            "-f",
            "pulse",
            "-i",
            "@DEFAULT_MONITOR@",
            "-frame_duration",
            "10",
            "-b:a",
            "128k",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert!(is_ffmpeg_compat_invocation(&audio_args));
        assert_eq!(
            parse_ffmpeg_args(&audio_args).unwrap(),
            MediaMode::Audio {
                monitor: "@DEFAULT_MONITOR@".into(),
                frame_duration_ms: 10,
                bitrate_bps: 128_000,
            }
        );

        let video_args: Vec<String> = [
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:rate=30",
            "-c:v",
            "libx264",
            "-b:v",
            "4000k",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert!(is_ffmpeg_compat_invocation(&video_args));
        assert_eq!(
            parse_ffmpeg_args(&video_args).unwrap(),
            MediaMode::Video {
                width: 640,
                height: 360,
                fps: 30,
                bitrate_kbps: 4000,
                is_testsrc: true,
                draw_mouse: false,
                encoder: "libx264".into(),
            }
        );
    }

    #[test]
    fn generates_valid_h264_ipcm_annexb_access_unit() {
        let au = encode_h264_ipcm_test_frame(320, 180, 0);
        assert!(au.starts_with(&[0x00, 0x00, 0x00, 0x01, 0x09, 0x10]));
        assert!(au.windows(5).any(|w| w == [0x00, 0x00, 0x00, 0x01, 0x67]));
        assert!(au.windows(5).any(|w| w == [0x00, 0x00, 0x00, 0x01, 0x68]));
        assert!(au.windows(5).any(|w| w == [0x00, 0x00, 0x00, 0x01, 0x65]));
        // 320/16 = 20, ceil(180/16) = 12 -> 240 MBs * 384 bytes = 92160+ bytes
        assert!(au.len() > 92_160);
    }

    #[test]
    fn gstreamer_fallback_uses_half_second_gop_on_software_and_vaapi() {
        for (fps, expected_gop) in [(30, 15), (60, 30), (120, 60)] {
            for (enc, elem) in [
                ("libx264", "x264enc"),
                ("h264_vaapi", "vah264enc"),
                ("libx265", "x265enc"),
                ("hevc_vaapi", "vah265enc"),
            ] {
                let args = build_gstreamer_video_args(1280, 720, fps, 8000, true, false, enc);
                assert!(args.iter().any(|a| a == elem), "args={args:?}");
                let gop_arg = format!("key-int-max={expected_gop}");
                assert!(args.iter().any(|a| a == &gop_arg), "args={args:?}");
            }
        }
    }

    #[test]
    fn silence_deadline_preserves_cumulative_grid_and_resets_after_50ms_stall() {
        let t0 = Instant::now();
        let period = Duration::from_millis(5);
        let mut next_due = t0;

        // Iteration 0 finishes at +1ms -> sleeps remaining 4ms to t0+5ms.
        assert_eq!(
            advance_silence_deadline(&mut next_due, t0 + Duration::from_millis(1), period),
            Duration::from_millis(4)
        );
        assert_eq!(next_due, t0 + Duration::from_millis(5));

        // Iteration 1 wakes 2ms late (at +7ms) -> preserves t0+10ms grid (sleeps 3ms).
        assert_eq!(
            advance_silence_deadline(&mut next_due, t0 + Duration::from_millis(7), period),
            Duration::from_millis(3)
        );
        assert_eq!(next_due, t0 + Duration::from_millis(10));

        // Major >50ms stall (at +80ms, 65ms behind t0+15ms) -> resets to now + period.
        let stalled_now = t0 + Duration::from_millis(80);
        assert_eq!(
            advance_silence_deadline(&mut next_due, stalled_now, period),
            period
        );
        assert_eq!(next_due, stalled_now + period);
    }
}
