use super::{
    av_get_pix_fmt, av_hwdevice_find_type_by_name, av_hwdevice_iterate_types,
    avcodec_find_encoder_by_name, avcodec_get_hw_config, new_d3d11_device_buffer, new_nv12_pool,
    require_guest, solid_nv12_texture, Buffer, BufferRef, Frame, FramePrefix, HEIGHT, WIDTH,
};
use crate::handover::{FrameKind, TextureHandoff};
use anyhow::{bail, ensure, Context, Result};
use std::{
    ffi::{c_char, c_int, c_void, CStr},
    fs::OpenOptions,
    io::Write,
    path::PathBuf,
    process::ExitCode,
    ptr::{null, null_mut, NonNull},
    slice,
};
use windows::{
    core::Interface,
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::*,
            Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ERROR_NOT_FOUND},
        },
    },
};

pub(crate) mod abi {
    include!(concat!(env!("OUT_DIR"), "/encoder_layout.rs"));
}

#[link(name = "avcodec")]
extern "C" {
    fn avcodec_alloc_context3(codec: *const c_void) -> *mut c_void;
    fn avcodec_free_context(codec: *mut *mut c_void);
    fn avcodec_open2(
        codec: *mut c_void,
        descriptor: *const c_void,
        options: *mut *mut c_void,
    ) -> c_int;
    fn avcodec_send_frame(codec: *mut c_void, frame: *const FramePrefix) -> c_int;
    fn avcodec_receive_packet(codec: *mut c_void, packet: *mut c_void) -> c_int;
    fn av_packet_alloc() -> *mut c_void;
    fn av_packet_unref(packet: *mut c_void);
    fn av_packet_free(packet: *mut *mut c_void);
}

#[link(name = "avutil")]
extern "C" {
    fn av_dict_set(
        dict: *mut *mut c_void,
        name: *const c_char,
        value: *const c_char,
        flags: c_int,
    ) -> c_int;
    fn av_dict_count(dict: *const c_void) -> c_int;
    fn av_dict_free(dict: *mut *mut c_void);
    fn av_frame_get_buffer(frame: *mut FramePrefix, alignment: c_int) -> c_int;
    fn av_buffer_ref(buffer: *const BufferRef) -> *mut BufferRef;
    fn av_hwdevice_ctx_create_derived(
        result: *mut *mut BufferRef,
        device_type: c_int,
        source: *mut BufferRef,
        flags: c_int,
    ) -> c_int;
    fn av_strerror(code: c_int, bytes: *mut c_char, length: usize) -> c_int;
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Rational {
    numerator: c_int,
    denominator: c_int,
}

unsafe fn field<T>(object: *mut c_void, offset: usize) -> *mut T {
    object.cast::<u8>().add(offset).cast()
}

fn checked(code: c_int, action: &str) -> Result<()> {
    if code < 0 {
        let mut message = [0; 192];
        unsafe { av_strerror(code, message.as_mut_ptr(), message.len()) };
        let message = unsafe { CStr::from_ptr(message.as_ptr()) };
        bail!("{action} failed ({code}): {}", message.to_string_lossy());
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Backend {
    Software,
    D3d11Amf,
    D3d11Qsv,
}

impl Backend {
    fn parse(name: &str) -> Result<Self> {
        match name {
            "software" => Ok(Self::Software),
            "d3d11-amf" => Ok(Self::D3d11Amf),
            "d3d11-qsv" => Ok(Self::D3d11Qsv),
            _ => bail!("expected software, d3d11-amf, or d3d11-qsv"),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Software => "software",
            Self::D3d11Amf => "d3d11-amf",
            Self::D3d11Qsv => "d3d11-qsv",
        }
    }

    fn encoder(self) -> &'static CStr {
        match self {
            Self::Software => c"libx264",
            Self::D3d11Amf => c"h264_amf",
            Self::D3d11Qsv => c"h264_qsv",
        }
    }

    fn surface(self) -> &'static CStr {
        match self {
            Self::Software => c"yuv420p",
            Self::D3d11Amf => c"d3d11",
            Self::D3d11Qsv => c"qsv",
        }
    }

    fn device(self) -> Option<(&'static CStr, u32)> {
        match self {
            Self::Software => None,
            Self::D3d11Amf => Some((c"d3d11va", 0x1002)),
            Self::D3d11Qsv => Some((c"qsv", 0x8086)),
        }
    }

    fn options(self) -> &'static [(&'static CStr, &'static CStr)] {
        match self {
            // Deliberately retain delayed frames so the control actually tests
            // the null-frame drain rather than immediately encountering EOF.
            Self::Software => &[
                (c"preset", c"medium"), (c"forced-idr", c"1"),
                (c"x264-params", c"bframes=0:rc-lookahead=4:sync-lookahead=0:threads=1:scenecut=0:repeat-headers=1:annexb=1"),
            ],
            Self::D3d11Amf => &[(c"usage", c"lowlatency"), (c"forced_idr", c"1")],
            Self::D3d11Qsv => &[(c"async_depth", c"1"), (c"forced_idr", c"1")],
        }
    }
}

#[derive(Debug)]
enum Unavailable {
    EncoderNotBuilt,
    DeviceTypeNotBuilt,
    HardwareFramesNotExposed,
    AdapterNotFound,
    AdapterVendorMismatch { expected: u32, actual: u32 },
}

enum Outcome {
    Encoded {
        packets: Vec<EncodedPacket>,
        delayed: usize,
    },
    Unavailable(Unavailable),
}

struct Dictionary(*mut c_void);
impl Drop for Dictionary {
    fn drop(&mut self) {
        unsafe { av_dict_free(&mut self.0) };
    }
}

struct Encoder(NonNull<c_void>);
impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { avcodec_free_context(&mut self.0.as_ptr()) };
    }
}

struct Packet(NonNull<c_void>);
impl Drop for Packet {
    fn drop(&mut self) {
        unsafe { av_packet_free(&mut self.0.as_ptr()) };
    }
}

struct EncodedPacket {
    bytes: Vec<u8>,
    pts: i64,
    dts: i64,
    key: bool,
}

#[derive(PartialEq, Eq)]
enum ReadState {
    Again,
    Eof,
}

impl Encoder {
    fn open(
        backend: Backend,
        codec: *const c_void,
        format: c_int,
        pool: Option<&Buffer>,
    ) -> Result<Self> {
        let encoder = Self(
            NonNull::new(unsafe { avcodec_alloc_context3(codec) })
                .context("allocating AVCodecContext")?,
        );
        let context = encoder.0.as_ptr();
        let mut options = Dictionary(null_mut());
        unsafe {
            *field::<c_int>(context, abi::CODEC_WIDTH) = WIDTH as c_int;
            *field::<c_int>(context, abi::CODEC_HEIGHT) = HEIGHT as c_int;
            *field::<Rational>(context, abi::CODEC_TIME_BASE) = Rational {
                numerator: 1,
                denominator: 30,
            };
            *field::<Rational>(context, abi::CODEC_FRAMERATE) = Rational {
                numerator: 30,
                denominator: 1,
            };
            *field::<c_int>(context, abi::CODEC_FORMAT) = format;
            *field::<i64>(context, abi::CODEC_B_RATE) = 300_000;
            *field::<c_int>(context, abi::CODEC_B_FRAMES) = 0;
            *field::<c_int>(context, abi::CODEC_GOP) = 120;
            *field::<c_int>(context, abi::CODEC_COLOR_RANGE) = abi::RANGE_LIMITED;
            *field::<c_int>(context, abi::CODEC_PRIMARIES) = abi::BT709_PRIMARIES;
            *field::<c_int>(context, abi::CODEC_TRANSFER) = abi::BT709_TRANSFER;
            *field::<c_int>(context, abi::CODEC_MATRIX) = abi::BT709_MATRIX;
            if let Some(pool) = pool {
                let reference = av_buffer_ref(pool.0.as_ptr());
                ensure!(!reference.is_null(), "refcounts of hardware frame pool");
                *field::<*mut BufferRef>(context, abi::CODEC_HW_FRAMES) = reference;
            }
            for (key, value) in backend.options() {
                checked(
                    av_dict_set(&mut options.0, key.as_ptr(), value.as_ptr(), 0),
                    "setting encoder option",
                )?;
            }
            checked(
                avcodec_open2(context, codec, &mut options.0),
                "opening H.264 encoder",
            )?;
            ensure!(
                av_dict_count(options.0) == 0,
                "encoder did not consume all options"
            );
        }
        Ok(encoder)
    }

    fn receive(&self, packet: &Packet, output: &mut Vec<EncodedPacket>) -> Result<ReadState> {
        loop {
            unsafe {
                let raw = packet.0.as_ptr();
                let code = avcodec_receive_packet(self.0.as_ptr(), raw);
                match code {
                    abi::AGAIN => return Ok(ReadState::Again),
                    abi::EOF => return Ok(ReadState::Eof),
                    _ => checked(code, "receiving H.264 packet")?,
                }
                let data = *field::<*const u8>(raw, abi::PACKET_DATA);
                let count = *field::<c_int>(raw, abi::PACKET_SIZE);
                ensure!(
                    !data.is_null() && (1..8 * 1024 * 1024).contains(&count),
                    "invalid H.264 packet size"
                );
                output.push(EncodedPacket {
                    bytes: slice::from_raw_parts(data, count as usize).to_vec(),
                    pts: *field(raw, abi::PACKET_PTS),
                    dts: *field(raw, abi::PACKET_DTS),
                    key: *field::<c_int>(raw, abi::PACKET_FLAGS) & abi::KEY != 0,
                });
                av_packet_unref(raw);
            }
        }
    }

    fn send(
        &self,
        frame: *const FramePrefix,
        packet: &Packet,
        output: &mut Vec<EncodedPacket>,
    ) -> Result<()> {
        loop {
            let code = unsafe { avcodec_send_frame(self.0.as_ptr(), frame) };
            if code != abi::AGAIN {
                return checked(code, "submitting frame or end-of-stream marker");
            }
            let before = output.len();
            ensure!(
                self.receive(packet, output)? == ReadState::Again && output.len() > before,
                "FFmpeg did not make progress after EAGAIN from avcodec_send_frame"
            );
        }
    }
}

struct Hardware {
    device: ID3D11Device,
    pool: Buffer,
    source: ID3D11Texture2D,
    handoff: TextureHandoff,
    kind: FrameKind,
}

impl Hardware {
    fn open(
        backend: Backend,
        adapter_index: u32,
        device_type: c_int,
        format: c_int,
        expected: u32,
    ) -> Result<Result<Self, Unavailable>> {
        require_guest()?;
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
        let adapter = match unsafe { factory.EnumAdapters1(adapter_index) } {
            Ok(adapter) => adapter,
            Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => {
                return Ok(Err(Unavailable::AdapterNotFound))
            }
            Err(error) => return Err(error).context("enumerating requested DXGI adapter"),
        };
        let actual = unsafe { adapter.GetDesc1()? }.VendorId;
        if actual != expected {
            return Ok(Err(Unavailable::AdapterVendorMismatch { expected, actual }));
        }
        let mut device = None;
        unsafe {
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )?;
        }
        let device = device.context("D3D11 device on requested adapter")?;
        let native = new_d3d11_device_buffer(&device)?;
        let (pool, kind) = if backend == Backend::D3d11Qsv {
            // Match the pinned Sunshine QSV initialization order and mapping direction.
            unsafe {
                let multithread = device.cast::<ID3D11Multithread>()?;
                let _ = multithread.SetMultithreadProtected(true);
                ensure!(
                    multithread.GetMultithreadProtected().as_bool(),
                    "D3D11 multithread protection"
                );
            };
            let mut derived = null_mut();
            checked(
                unsafe {
                    av_hwdevice_ctx_create_derived(&mut derived, device_type, native.0.as_ptr(), 0)
                },
                "deriving Intel QSV from the existing D3D11 device",
            )?;
            let derived = Buffer(NonNull::new(derived).context("missing QSV device context")?);
            (new_nv12_pool(&derived, format, 8, false)?, FrameKind::Qsv)
        } else {
            (new_nv12_pool(&native, format, 8, true)?, FrameKind::D3d11)
        };
        let source = solid_nv12_texture(&device, WIDTH, HEIGHT, 32)?;
        let handoff = TextureHandoff::from_texture(&source, (WIDTH, HEIGHT))?;
        Ok(Ok(Self {
            device,
            pool,
            source,
            handoff,
            kind,
        }))
    }

    fn frame(&self, y: u8) -> Result<(Frame, Option<Frame>)> {
        let fill = solid_nv12_texture(&self.device, WIDTH, HEIGHT, y)?;
        unsafe {
            self.device
                .GetImmediateContext()?
                .CopyResource(&self.source, &fill);
        }
        let prepared = self
            .handoff
            .prepare(&self.pool, &self.source, 0, self.kind)?;
        Ok((prepared.frame, prepared.mapped))
    }
}

fn software_frame(format: c_int, luma: u8) -> Result<Frame> {
    let frame = Frame::alloc()?;
    let raw = frame.0.as_ptr();
    unsafe {
        *field::<c_int>(raw.cast(), abi::FRAME_WIDTH) = WIDTH as c_int;
        *field::<c_int>(raw.cast(), abi::FRAME_HEIGHT) = HEIGHT as c_int;
        *field::<c_int>(raw.cast(), abi::FRAME_FORMAT) = format;
        checked(
            av_frame_get_buffer(raw, 32),
            "allocating software YUV420P planes",
        )?;
        for (plane, (width, height, value)) in [
            (WIDTH, HEIGHT, luma),
            (WIDTH / 2, HEIGHT / 2, 128),
            (WIDTH / 2, HEIGHT / 2, 128),
        ]
        .into_iter()
        .enumerate()
        {
            let data = (*raw).data[plane];
            let pitch = (*raw).linesize[plane];
            ensure!(
                !data.is_null() && pitch >= width as c_int,
                "invalid YUV420P plane"
            );
            for row in 0..height as usize {
                slice::from_raw_parts_mut(data.add(row * pitch as usize), width as usize)
                    .fill(value);
            }
        }
    }
    Ok(frame)
}

fn supports_hw_frames(codec: *const c_void, device: c_int, format: c_int) -> bool {
    for index in 0.. {
        let config = unsafe { avcodec_get_hw_config(codec, index).as_ref() };
        let Some(config) = config else { return false };
        if config.device_type == device
            && config.pix_fmt == format
            && config.methods & abi::HW_FRAMES_CTX != 0
        {
            return true;
        }
    }
    false
}

fn has_device_type(wanted: c_int) -> bool {
    let mut current = 0;
    loop {
        current = unsafe { av_hwdevice_iterate_types(current) };
        if current == 0 {
            return false;
        }
        if current == wanted {
            return true;
        }
    }
}

const LUMA: [u8; 8] = [32, 32, 208, 208, 32, 32, 208, 208];
const IDR_PTS: [i64; 2] = [0, 4];

fn contains_idr(bytes: &[u8]) -> bool {
    bytes
        .windows(4)
        .any(|part| part[..3] == [0, 0, 1] && part[3] & 0x1f == 5)
}

fn run(backend: Backend, adapter: Option<u32>) -> Result<Outcome> {
    let codec = unsafe { avcodec_find_encoder_by_name(backend.encoder().as_ptr()) };
    if codec.is_null() {
        return Ok(Outcome::Unavailable(Unavailable::EncoderNotBuilt));
    }
    let format = unsafe { av_get_pix_fmt(backend.surface().as_ptr()) };
    ensure!(format >= 0, "unknown FFmpeg pixel format");
    let hardware = if let Some((name, vendor)) = backend.device() {
        let device = unsafe { av_hwdevice_find_type_by_name(name.as_ptr()) };
        if !has_device_type(device) {
            return Ok(Outcome::Unavailable(Unavailable::DeviceTypeNotBuilt));
        }
        if !supports_hw_frames(codec, device, format) {
            return Ok(Outcome::Unavailable(Unavailable::HardwareFramesNotExposed));
        }
        match Hardware::open(
            backend,
            adapter.context("hardware requires an explicit adapter index")?,
            device,
            format,
            vendor,
        )? {
            Ok(hardware) => Some(hardware),
            Err(reason) => return Ok(Outcome::Unavailable(reason)),
        }
    } else {
        None
    };
    let encoder = Encoder::open(
        backend,
        codec,
        format,
        hardware.as_ref().map(|state| &state.pool),
    )?;
    let packet = Packet(NonNull::new(unsafe { av_packet_alloc() }).context("allocating AVPacket")?);
    let mut output = Vec::new();
    for (index, luma) in LUMA.into_iter().enumerate() {
        let (frame, _view) = match &hardware {
            Some(state) => state.frame(luma)?,
            None => (software_frame(format, luma)?, None),
        };
        let pts = index as i64;
        unsafe {
            let raw = frame.0.as_ptr().cast();
            *field::<i64>(raw, abi::FRAME_PTS) = pts;
            *field::<c_int>(raw, abi::FRAME_PICTURE) = if IDR_PTS.contains(&pts) {
                abi::PICTURE_I
            } else {
                abi::PICTURE_NONE
            };
        }
        encoder.send(frame.0.as_ptr(), &packet, &mut output)?;
        ensure!(
            encoder.receive(&packet, &mut output)? == ReadState::Again,
            "unexpected encoder EOF before draining"
        );
    }
    let pre_drain = output.len();
    encoder.send(null(), &packet, &mut output)?;
    ensure!(
        encoder.receive(&packet, &mut output)? == ReadState::Eof,
        "encoder did not reach EOF after drain"
    );
    ensure!(
        output.len() == LUMA.len(),
        "expected one H.264 packet for every input frame"
    );
    for (index, packet) in output.iter().enumerate() {
        ensure!(
            packet.pts == index as i64 && packet.dts == packet.pts,
            "unexpected H.264 packet timestamps"
        );
        let wanted = IDR_PTS.contains(&packet.pts);
        ensure!(
            packet.key == wanted && contains_idr(&packet.bytes) == wanted,
            "wrong H.264 key/IDR at {}",
            packet.pts
        );
    }
    let delayed = output.len() - pre_drain;
    if backend == Backend::Software {
        ensure!(
            pre_drain > 0 && delayed > 0,
            "software positive control did not exercise both live receipt and drain"
        );
    }
    Ok(Outcome::Encoded {
        packets: output,
        delayed,
    })
}

pub(crate) fn command(mut args: impl Iterator<Item = String>) -> Result<ExitCode> {
    let backend = Backend::parse(&args.next().context("missing --encode backend")?)?;
    let output = PathBuf::from(args.next().context("missing H.264 output path")?);
    let adapter = args.next().map(|value| value.parse::<u32>()).transpose()?;
    ensure!(
        args.next().is_none() && adapter.is_some() == backend.device().is_some(),
        "hardware requires exactly one requested adapter index"
    );
    match run(backend, adapter)? {
        Outcome::Encoded { packets, delayed } => {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(output)?;
            for packet in &packets {
                file.write_all(&packet.bytes)?;
            }
            println!("status=encoded backend={} packets={} drain_packets={delayed} idr_pts=0,4 size={}x{} fps=30", backend.name(), packets.len(), WIDTH, HEIGHT);
            Ok(ExitCode::SUCCESS)
        }
        Outcome::Unavailable(reason) => {
            if let Unavailable::AdapterVendorMismatch { expected, actual } = reason {
                println!("status=unavailable backend={} reason=AdapterVendorMismatch expected={expected:#06x} actual={actual:#06x}", backend.name());
            } else {
                println!(
                    "status=unavailable backend={} reason={reason:?}",
                    backend.name()
                );
            }
            Ok(ExitCode::from(2))
        }
    }
}
