//! Scratch-only ABI and ownership probe for the exact Host FFmpeg 8.1.2 SDK.
//! libavutil allocates and destroys the objects represented by these prefixes.
use anyhow::{bail, ensure, Context, Result};
use std::{
    ffi::{c_char, c_int, c_void, CStr},
    mem::offset_of,
    process::ExitCode,
    ptr::NonNull,
};
use windows::{
    core::Interface,
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::*,
            Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC},
        },
    },
};

mod encoder;
mod handover;

#[repr(C)]
struct BufferRef {
    buffer: *mut c_void,
    data: *mut u8,
    size: usize,
}

#[repr(C)]
struct DeviceContext {
    av_class: *const c_void,
    device_type: c_int,
    hwctx: *mut c_void,
}

#[repr(C)]
struct D3d11DeviceContext {
    device: *mut c_void,
}

#[repr(C)]
struct FramesContext {
    av_class: *const c_void,
    device_ref: *mut BufferRef,
    device_ctx: *mut DeviceContext,
    hwctx: *mut c_void,
    free: Option<unsafe extern "C" fn(*mut FramesContext)>,
    user_opaque: *mut c_void,
    pool: *mut c_void,
    initial_pool_size: c_int,
    format: c_int,
    sw_format: c_int,
    width: c_int,
    height: c_int,
}

#[repr(C)]
struct D3d11FramesContext {
    texture: *mut c_void,
    bind_flags: u32,
}

#[repr(C)]
struct FramePrefix {
    data: [*mut u8; 8],
    linesize: [c_int; 8],
}

#[repr(C)]
struct HwConfig {
    pix_fmt: c_int,
    methods: c_int,
    device_type: c_int,
}

#[link(name = "avutil")]
extern "C" {
    fn avutil_version() -> u32;
    fn av_hwdevice_find_type_by_name(name: *const c_char) -> c_int;
    fn av_hwdevice_get_type_name(device_type: c_int) -> *const c_char;
    fn av_hwdevice_iterate_types(previous_type: c_int) -> c_int;
    fn av_hwdevice_ctx_alloc(device_type: c_int) -> *mut BufferRef;
    fn av_hwdevice_ctx_init(buffer: *mut BufferRef) -> c_int;
    fn av_hwframe_ctx_alloc(device: *mut BufferRef) -> *mut BufferRef;
    fn av_hwframe_ctx_init(frames: *mut BufferRef) -> c_int;
    fn av_hwframe_get_buffer(
        frames: *mut BufferRef,
        frame: *mut FramePrefix,
        flags: c_int,
    ) -> c_int;
    fn av_hwframe_transfer_data(
        dst: *mut FramePrefix,
        src: *const FramePrefix,
        flags: c_int,
    ) -> c_int;
    fn av_get_pix_fmt(name: *const c_char) -> c_int;
    fn av_get_pix_fmt_name(format: c_int) -> *const c_char;
    fn av_buffer_unref(buffer: *mut *mut BufferRef);
    fn av_frame_alloc() -> *mut FramePrefix;
    fn av_frame_free(frame: *mut *mut FramePrefix);
}

#[link(name = "avcodec")]
extern "C" {
    fn avcodec_version() -> u32;
    fn avcodec_find_encoder_by_name(name: *const c_char) -> *const c_void;
    fn avcodec_get_hw_config(codec: *const c_void, index: c_int) -> *const HwConfig;
}

const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;

fn verify_versions() -> Result<()> {
    let (codec, util) = unsafe { (avcodec_version(), avutil_version()) };
    ensure!(
        (codec, util)
            == (
                encoder::abi::CODEC_VERSION as u32,
                encoder::abi::UTIL_VERSION as u32
            ),
        "unexpected codec ABI: avcodec {codec:#08x}, avutil {util:#08x}"
    );
    Ok(())
}

fn abi_layout() {
    let fields = [
        ("AVBufferRef.data", offset_of!(BufferRef, data)),
        ("AVHWDeviceContext.hwctx", offset_of!(DeviceContext, hwctx)),
        ("AVHWFramesContext.hwctx", offset_of!(FramesContext, hwctx)),
        (
            "AVHWFramesContext.initial_pool_size",
            offset_of!(FramesContext, initial_pool_size),
        ),
        (
            "AVHWFramesContext.format",
            offset_of!(FramesContext, format),
        ),
        (
            "AVHWFramesContext.sw_format",
            offset_of!(FramesContext, sw_format),
        ),
        ("AVHWFramesContext.width", offset_of!(FramesContext, width)),
        (
            "AVHWFramesContext.height",
            offset_of!(FramesContext, height),
        ),
        (
            "AVD3D11VADeviceContext.device",
            offset_of!(D3d11DeviceContext, device),
        ),
        (
            "AVD3D11VAFramesContext.BindFlags",
            offset_of!(D3d11FramesContext, bind_flags),
        ),
        ("AVFrame.data", offset_of!(FramePrefix, data)),
        ("AVFrame.linesize", offset_of!(FramePrefix, linesize)),
    ];
    for (name, offset) in fields {
        println!("{name}={offset}");
    }
}

fn inventory() {
    let mut built_in_devices = Vec::new();
    let mut current = 0;
    loop {
        current = unsafe { av_hwdevice_iterate_types(current) };
        if current == 0 {
            break;
        }
        built_in_devices.push(current);
    }
    for name in [c"d3d11va", c"qsv"] {
        let device_type = unsafe { av_hwdevice_find_type_by_name(name.as_ptr()) };
        let available = built_in_devices.contains(&device_type);
        println!("device {} available={available}", name.to_string_lossy());
    }
    for name in [c"h264_amf", c"h264_qsv", c"h264_nvenc"] {
        let encoder = unsafe { avcodec_find_encoder_by_name(name.as_ptr()) };
        println!(
            "encoder {} available={}",
            name.to_string_lossy(),
            !encoder.is_null()
        );
        if encoder.is_null() {
            continue;
        }
        for index in 0.. {
            let config = unsafe { avcodec_get_hw_config(encoder, index).as_ref() };
            let Some(config) = config else { break };
            let pixel_name = unsafe { av_get_pix_fmt_name(config.pix_fmt) };
            let device_name = unsafe { av_hwdevice_get_type_name(config.device_type) };
            let text = |raw| {
                if raw == std::ptr::null() {
                    "none".into()
                } else {
                    unsafe { CStr::from_ptr(raw) }.to_string_lossy()
                }
            };
            println!(
                "  pixel={} device={} methods={:#x}",
                text(pixel_name),
                text(device_name),
                config.methods
            );
        }
    }
}

struct Buffer(NonNull<BufferRef>);
impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe { av_buffer_unref(&mut self.0.as_ptr()) };
    }
}

struct Frame(NonNull<FramePrefix>);
impl Frame {
    fn alloc() -> Result<Self> {
        Ok(Self(
            NonNull::new(unsafe { av_frame_alloc() }).context("AVFrame allocation")?,
        ))
    }
}
impl Drop for Frame {
    fn drop(&mut self) {
        unsafe { av_frame_free(&mut self.0.as_ptr()) };
    }
}

fn check(status: c_int, operation: &str) -> Result<()> {
    ensure!(status >= 0, "{operation} failed ({status})");
    Ok(())
}

fn new_d3d11_device_buffer(device: &ID3D11Device) -> Result<Buffer> {
    unsafe {
        let d3d11_type = av_hwdevice_find_type_by_name(c"d3d11va".as_ptr());
        ensure!(d3d11_type != 0, "libavutil lacks D3D11VA");
        let device_buf = Buffer(
            NonNull::new(av_hwdevice_ctx_alloc(d3d11_type)).context("D3D11 device context")?,
        );
        let context = (*device_buf.0.as_ptr()).data.cast::<DeviceContext>();
        ensure!(!context.is_null(), "null AVHWDeviceContext");
        let d3d = (*context).hwctx.cast::<D3d11DeviceContext>();
        ensure!(!d3d.is_null(), "null AVD3D11VADeviceContext");
        // The FFmpeg AVBuffer now owns this extra COM reference.
        (*d3d).device = device.clone().into_raw();
        check(
            av_hwdevice_ctx_init(device_buf.0.as_ptr()),
            "initializing existing D3D11 device",
        )?;
        Ok(device_buf)
    }
}

fn new_nv12_pool(
    device_buf: &Buffer,
    format: c_int,
    pool_size: c_int,
    d3d11: bool,
) -> Result<Buffer> {
    new_nv12_pool_with_size(device_buf, format, pool_size, d3d11, WIDTH, HEIGHT)
}

fn new_nv12_pool_with_size(
    device_buf: &Buffer,
    format: c_int,
    pool_size: c_int,
    d3d11: bool,
    width: u32,
    height: u32,
) -> Result<Buffer> {
    unsafe {
        let frames = Buffer(
            NonNull::new(av_hwframe_ctx_alloc(device_buf.0.as_ptr()))
                .context("hardware frame pool")?,
        );
        let context = (*frames.0.as_ptr()).data.cast::<FramesContext>();
        ensure!(!context.is_null(), "null AVHWFramesContext");
        (*context).initial_pool_size = pool_size;
        (*context).format = format;
        (*context).sw_format = av_get_pix_fmt(c"nv12".as_ptr());
        (*context).width = c_int::try_from(width)?;
        (*context).height = c_int::try_from(height)?;
        if d3d11 {
            let d3d = (*context).hwctx.cast::<D3d11FramesContext>();
            ensure!(!d3d.is_null(), "null AVD3D11VAFramesContext");
            (*d3d).bind_flags = D3D11_BIND_RENDER_TARGET.0 as u32;
        }
        check(
            av_hwframe_ctx_init(frames.0.as_ptr()),
            "initializing NV12 frame pool",
        )?;
        Ok(frames)
    }
}

fn allocate_surface(frames: &Buffer) -> Result<Frame> {
    let frame = Frame::alloc()?;
    unsafe {
        check(
            av_hwframe_get_buffer(frames.0.as_ptr(), frame.0.as_ptr(), 0),
            "getting D3D11 frame",
        )?;
    }
    Ok(frame)
}

fn write_nv12_surface(device: &ID3D11Device, frame: &Frame, luminance: u8) -> Result<u32> {
    unsafe {
        let slots = &(*frame.0.as_ptr()).data;
        let raw = slots[0].cast::<c_void>();
        let texture = ID3D11Texture2D::from_raw_borrowed(&raw).context("missing frame texture")?;
        ensure!(
            texture.GetDevice()?.as_raw() == device.as_raw(),
            "frame belongs to a different D3D11 device"
        );
        let array_slice = u32::try_from(slots[1] as usize)?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        ensure!(
            desc.Format == DXGI_FORMAT_NV12 && desc.MipLevels == 1 && array_slice < desc.ArraySize,
            "invalid frame surface"
        );
        ensure!(
            (WIDTH..=WIDTH + 64).contains(&desc.Width)
                && (HEIGHT..=HEIGHT + 64).contains(&desc.Height)
                && desc.Width % 2 == 0
                && desc.Height % 2 == 0,
            "unexpected frame size"
        );
        let source = solid_nv12_texture(device, desc.Width, desc.Height, luminance)?;
        device.GetImmediateContext()?.CopySubresourceRegion(
            texture,
            array_slice,
            0,
            0,
            0,
            &source,
            0,
            None,
        );
        Ok(array_slice)
    }
}

fn solid_nv12_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    luminance: u8,
) -> Result<ID3D11Texture2D> {
    let plane = (width * height) as usize;
    let mut seed = vec![128u8; plane * 3 / 2];
    seed[..plane].fill(luminance);
    let source_data = D3D11_SUBRESOURCE_DATA {
        pSysMem: seed.as_ptr().cast(),
        SysMemPitch: width,
        SysMemSlicePitch: seed.len() as u32,
    };
    let mut texture = None;
    unsafe {
        device.CreateTexture2D(
            &D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                ..Default::default()
            },
            Some(&source_data),
            Some(&mut texture),
        )?;
    }
    texture.context("missing synthetic NV12 texture")
}

fn readback(frame: &Frame) -> Result<u8> {
    let software = Frame::alloc()?;
    unsafe {
        check(
            av_hwframe_transfer_data(software.0.as_ptr(), frame.0.as_ptr(), 0),
            "reading test surface",
        )?;
        let data = &(*software.0.as_ptr()).data;
        let pitch = (*software.0.as_ptr()).linesize[0];
        ensure!(
            !data[0].is_null() && pitch >= WIDTH as c_int,
            "invalid AVFrame readback"
        );
        Ok(*data[0].add(pitch as usize * (HEIGHT / 2) as usize + (WIDTH / 2) as usize))
    }
}

fn require_guest() -> Result<()> {
    let cwd = std::env::current_dir()?
        .to_string_lossy()
        .to_ascii_lowercase();
    ensure!(
        std::env::var("USERNAME").as_deref() == Ok("WDAGUtilityAccount")
            && (cwd == r"c:\piulinkqa\input" || cwd.starts_with("c:\\piulinkqa\\input\\")),
        "D3D11 proof must be launched inside the Windows Sandbox QA input folder"
    );
    Ok(())
}

fn default_d3d11_device() -> Result<ID3D11Device> {
    let mut device = None;
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
    }
    device.context("missing D3D11 device")
}

fn surface_proof() -> Result<()> {
    require_guest()?;
    let device = default_d3d11_device()?;
    let d3d11 = new_d3d11_device_buffer(&device)?;
    let frames = new_nv12_pool(
        &d3d11,
        unsafe { av_get_pix_fmt(c"d3d11".as_ptr()) },
        2,
        true,
    )?;
    let a = allocate_surface(&frames)?;
    let slot_a = write_nv12_surface(&device, &a, 32)?;
    let b = allocate_surface(&frames)?;
    let slot_b = write_nv12_surface(&device, &b, 208)?;
    ensure!(
        slot_a != slot_b,
        "two live AVFrames alias the same array slice"
    );
    let (y_a, y_b) = (readback(&a)?, readback(&b)?);
    ensure!(
        (y_a, y_b) == (32, 208),
        "unexpected NV12 luma: {y_a}, {y_b}"
    );
    println!("D3D11 hardware frame pool: two live NV12 slices {slot_a}/{slot_b}, luma {y_a}/{y_b}");
    Ok(())
}

fn main() -> Result<ExitCode> {
    verify_versions()?;
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None | Some("--inventory") => inventory(),
        Some("--abi") => abi_layout(),
        Some("--surface") => surface_proof()?,
        Some("--handover") => handover::proof()?,
        Some("--encode") => return encoder::command(args),
        _ => bail!("expected --inventory, --abi, --surface, --handover, or --encode"),
    }
    Ok(ExitCode::SUCCESS)
}
