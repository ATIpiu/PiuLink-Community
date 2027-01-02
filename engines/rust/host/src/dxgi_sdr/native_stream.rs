use super::{
    capture::{Desktop, Source},
    colorspace::{Colorspace, WgcMode},
    gpu::{surface_format, Converter},
    gpu_feed::{Published, Reader, HANDLE_COUNT},
    nvenc::{Encoder, Settings},
    wgc, white,
};
use anyhow::{ensure, Context, Result};
use piulink_stream_rate::RateChange;
use std::{
    io::{BufRead, BufWriter, Write},
    mem::ManuallyDrop,
    os::windows::io::{AsRawHandle, FromRawHandle},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};
use windows::core::Interface;
use windows::Win32::Graphics::{
    Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
    Direct3D11::*,
    Dxgi::Common::*,
    Dxgi::{CreateDXGIFactory1, IDXGIDevice, IDXGIFactory1, DXGI_OUTPUT_DESC},
    Gdi::HMONITOR,
};

// DESCRIBE precedes codec negotiation. Check for a working native RFI path
// on an NVIDIA adapter; each live encoder checks its own codec caps.
pub fn probe_invalidation() -> Result<()> {
    probe(0, false, false, true)
}

pub fn probe_encoder(codec: u32) -> Result<()> {
    ensure!(codec <= 2, "unsupported video codec");
    probe(codec, false, false, false)
}

pub fn probe_main10(codec: u32) -> Result<()> {
    ensure!(matches!(codec, 1 | 2), "unsupported 10-bit codec");
    probe(codec, true, false, false)
}

pub fn probe_444(codec: u32, depth: u32) -> Result<()> {
    ensure!(
        (codec <= 2 && depth == 8) || (matches!(codec, 1 | 2) && depth == 10),
        "unsupported 4:4:4 probe"
    );
    probe(codec, depth == 10, true, false)
}

pub fn probe_amf_encoder(codec: u32) -> Result<()> {
    ensure!(codec <= 2, "unsupported AMF video codec");
    probe_amf(codec, false)
}

pub fn probe_amf_main10(codec: u32) -> Result<()> {
    ensure!(matches!(codec, 1 | 2), "unsupported AMF 10-bit codec");
    probe_amf(codec, true)
}

pub fn probe_qsv_encoder(codec: u32) -> Result<()> {
    ensure!(codec <= 2, "unsupported QSV video codec");
    probe_qsv(codec, false)
}

pub fn probe_qsv_main10(codec: u32) -> Result<()> {
    ensure!(matches!(codec, 1 | 2), "unsupported QSV 10-bit codec");
    probe_qsv(codec, true)
}

fn probe_qsv(codec: u32, main10: bool) -> Result<()> {
    let (format, rows) = surface_format(main10, false);
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
    let mut intel_adapter = None;
    for index in 0.. {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
            break;
        };
        if let Ok(desc) = unsafe { adapter.GetDesc1() } {
            if desc.VendorId == 0x8086 {
                let has_output = unsafe { adapter.EnumOutputs(0) }.is_ok();
                if has_output {
                    intel_adapter = Some(adapter);
                    break;
                }
                if intel_adapter.is_none() {
                    intel_adapter = Some(adapter);
                }
            }
        }
    }
    let adapter = intel_adapter.context("no Intel DXGI adapter found for QSV probe")?;
    let mut device = None;
    unsafe {
        if D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            Default::default(),
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )
        .is_err()
        {
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                Default::default(),
                Default::default(),
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )?;
        }
    }
    let device = device.context("missing Intel D3D11 device")?;
    let mut surface = None;
    unsafe {
        device.CreateTexture2D(
            &D3D11_TEXTURE2D_DESC {
                Width: 320,
                Height: 240 * rows,
                ArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                ..Default::default()
            },
            None,
            Some(&mut surface),
        )?;
    }
    let mut encoder = super::qsv::Encoder::open(
        &surface.context("missing QSV probe texture")?,
        &Settings {
            codec,
            width: 320,
            height: 240,
            numerator: 30,
            denominator: 1,
            kbps: 3000,
            refs: 0,
            color: desktop_codec_color(Colorspace::from_client(2, i32::from(main10), main10)),
            options: configured_tuning(),
        },
    )?;
    ensure!(encoder.encode(1, true)?.1, "missing QSV probe keyframe");
    Ok(())
}

fn probe_amf(codec: u32, main10: bool) -> Result<()> {
    let (format, rows) = surface_format(main10, false);
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
    let mut amd_adapter = None;
    for index in 0.. {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
            break;
        };
        if let Ok(desc) = unsafe { adapter.GetDesc1() } {
            if desc.VendorId == 0x1002 {
                let has_output = unsafe { adapter.EnumOutputs(0) }.is_ok();
                if has_output {
                    amd_adapter = Some(adapter);
                    break;
                }
                if amd_adapter.is_none() {
                    amd_adapter = Some(adapter);
                }
            }
        }
    }
    let adapter = amd_adapter.context("no AMD DXGI adapter found for AMF probe")?;
    let mut device = None;
    unsafe {
        if D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            Default::default(),
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )
        .is_err()
        {
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                Default::default(),
                Default::default(),
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )?;
        }
    }
    let device = device.context("missing AMD D3D11 device")?;
    let mut surface = None;
    unsafe {
        device.CreateTexture2D(
            &D3D11_TEXTURE2D_DESC {
                Width: 320,
                Height: 240 * rows,
                ArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                ..Default::default()
            },
            None,
            Some(&mut surface),
        )?;
    }
    let mut encoder = super::amf::Encoder::open(
        &surface.context("missing AMF probe texture")?,
        &Settings {
            codec,
            width: 320,
            height: 240,
            numerator: 30,
            denominator: 1,
            kbps: 3000,
            refs: 0,
            color: desktop_codec_color(Colorspace::from_client(2, i32::from(main10), main10)),
            options: configured_tuning(),
        },
    )?;
    ensure!(encoder.encode(1, true)?.1, "missing AMF probe keyframe");
    Ok(())
}

fn nvenc_probe_adapter() -> Result<windows::Win32::Graphics::Dxgi::IDXGIAdapter1> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
    let mut selected = None;
    for index in 0.. {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else { break };
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else { continue };
        if desc.VendorId != 0x10de {
            continue;
        }
        let has_output = unsafe { adapter.EnumOutputs(0) }.is_ok();
        if has_output || selected.is_none() {
            selected = Some(adapter);
        }
        if has_output {
            break;
        }
    }
    selected.context("no NVIDIA DXGI adapter found for NVENC probe")
}

#[test]
#[ignore = "requires an NVIDIA adapter with H.264 NVENC"]
fn rejected_ultrawide_resize_preserves_active_nvenc_output() -> Result<()> {
    let adapter = nvenc_probe_adapter()?;
    let mut device = None;
    unsafe {
        D3D11CreateDevice(
            &adapter, D3D_DRIVER_TYPE_UNKNOWN, Default::default(), Default::default(),
            None, D3D11_SDK_VERSION, Some(&mut device), None, None,
        )?;
    }
    let device = device.context("missing NVENC test device")?;
    let make = |width, format| super::gpu::texture(&device, &D3D11_TEXTURE2D_DESC {
        Width: width, Height: 240, Format: format, ArraySize: 1, MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
        ..Default::default()
    });
    let color = Colorspace::from_client(2, 0, false);
    let surface = make(320, DXGI_FORMAT_NV12)?;
    let old = make(320, DXGI_FORMAT_B8G8R8A8_UNORM)?;
    let mut converter = Converter::with_texture(&old, 320, 240, color, 0., 0, Some(&surface))?;
    let mut encoder = Encoder::open(&surface, &Settings {
        codec: 0, width: 320, height: 240, numerator: 30, denominator: 1,
        kbps: 3000, refs: 0, color: desktop_codec_color(color), options: configured_tuning(),
    })?;
    converter.render(&old, 0)?;
    assert!(encoder.encode(1, true)?.1);
    let width = 5120.max(encoder.max_encode_dimensions().0 + 2);
    let wide = make(width, DXGI_FORMAT_B8G8R8A8_UNORM)?;
    let next = make(width, DXGI_FORMAT_NV12)?;
    let reason = encoder.reconfigure_resolution(width, 240, Some(&next)).unwrap_err();
    converter.fit_local_input(&wide, &surface, 1, color, 0., 0)?;
    converter.render(&wide, 0)?;
    let frame = encoder.encode(2, true)?;
    assert!(frame.1 && !frame.0.is_empty());
    eprintln!("Resize rejected: {reason}, fallback IDR {} bytes", frame.0.len());
    Ok(())
}

fn probe(codec: u32, main10: bool, chroma444: bool, invalidation: bool) -> Result<()> {
    let (format, rows) = surface_format(main10, chroma444);
    let adapter = nvenc_probe_adapter()?;
    let mut device = None;
    let mut surface = None;
    unsafe {
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            Default::default(),
            Default::default(),
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
        device
            .context("missing NVIDIA D3D11 device")?
            .CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: 320,
                    Height: 240 * rows,
                    ArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut surface),
            )?;
    }
    let mut encoder = Encoder::open(
        &surface.context("missing probe texture")?,
        &Settings {
            codec,
            width: 320,
            height: 240,
            numerator: 30,
            denominator: 1,
            kbps: 3000,
            refs: 0,
            color: desktop_codec_color(Colorspace::from_client(2, i32::from(main10), main10)),
            options: configured_tuning(),
        },
    )?;
    if !invalidation {
        ensure!(encoder.encode(1, true)?.1, "missing probe keyframe");
        return Ok(());
    }
    ensure!(
        encoder.supports_invalidation(),
        "reference invalidation unsupported"
    );
    ensure!(encoder.encode(1, true)?.1, "missing probe IDR");
    ensure!(!encoder.encode(2, false)?.1, "missing probe inter picture");
    ensure!(
        encoder.invalidate(2, 2) == Some(true),
        "driver declined reference invalidation"
    );
    encoder.encode(3, false)?;
    Ok(())
}

fn desktop_codec_color(color: Colorspace) -> super::colorspace::CodecColor {
    let mut codec = color.codec();
    if color.standard == super::colorspace::Standard::Rec709 {
        // BGRA desktops carry sRGB codes. The FP16-to-SDR shader produces
        // those same codes. Signal IEC 61966-2-1 with the Rec. 709 primaries.
        codec.transfer = 13;
    }
    codec
}

fn configured_tuning() -> super::nvenc::Tuning {
    super::nvenc::Tuning::read(
        std::env::var("PIULINK_CAPTURE_NVENC_PRESET").ok().as_deref(),
        std::env::var("PIULINK_CAPTURE_NVENC_MULTIPASS").ok().as_deref(),
        std::env::var("PIULINK_CAPTURE_NVENC_SPLIT").ok().as_deref(),
    )
}

fn apply_invalidation_result(result: Option<bool>, idr: &mut bool, recovered: &mut bool) {
    match result {
        Some(changed) => *recovered |= changed,
        None => *idr = true,
    }
}

struct LocalCapture {
    source: Source,
    _display: Option<crate::display_power::DisplayAwake>,
    _apartment: Option<wgc::Apartment>,
}

impl LocalCapture {
    fn open(
        method: &str,
        output: &crate::capture_topology::CaptureOutput,
        cursor_visible: bool,
        min_update_interval: Option<Duration>,
    ) -> Result<Self> {
        let wgc_mode = WgcMode::from_method(method);
        let apartment = wgc_mode.is_some()
            .then(wgc::Apartment::initialize)
            .transpose()?;
        let display = crate::display_power::DisplayAwake::acquire();
        let mut source = if let Some(mode) = wgc_mode {
            Source::Graphics(wgc::Capture::open_with_interval(
                &output.adapter,
                output.desc.Monitor,
                mode.captures_linear(),
                cursor_visible,
                min_update_interval,
            )?)
        } else {
            ensure!(matches!(method, "scrgb-pq" | "scrgb" | "ddx"), "unsupported native capture method");
            Source::Duplication(Desktop::open(
                &output.adapter, &output.output, method != "ddx", method == "scrgb-pq",
            )?)
        };
        if matches!(source, Source::Duplication(_)) {
            source.set_cursor_visible(cursor_visible);
        }
        Ok(Self { source, _display: display, _apartment: apartment })
    }
}

fn conversion_input(method: &str, desc: &DXGI_OUTPUT_DESC) -> Result<(f32, u32)> {
    let wgc_mode = WgcMode::from_method(method);
    let rotation = if wgc_mode.is_some() {
        0
    } else {
        (4 - desc.Rotation.0.saturating_sub(1)).rem_euclid(4) as u32
    };
    let white = if method == "scrgb" || wgc_mode == Some(WgcMode::ScRgbToSdr) {
        white::white_scale(&desc.DeviceName).context("SDR white unavailable")?
    } else {
        1.0
    };
    Ok((white, rotation))
}

fn logical_size_from_bounds(width: u32, height: u32, rotation: u32) -> (u32, u32) {
    if rotation & 1 == 0 {
        (width, height)
    } else {
        (height, width)
    }
}

fn refresh_stale_output(
    method: &str,
    index: u32,
    monitor: usize,
    is_local_dup: bool,
    expected_size: (u32, u32),
    expected_rotation: u32,
    output: &mut crate::capture_topology::CaptureOutput,
) -> Result<()> {
    if unsafe { output.factory.IsCurrent().as_bool() } {
        return Ok(());
    }
    let fresh = if is_local_dup {
        crate::capture_topology::open_checked(index, monitor).ok()
    } else {
        Some(crate::capture_topology::open_checked(index, monitor)?)
    };
    if let Some(fresh) = fresh {
        let (_, fresh_rotation) = conversion_input(method, &fresh.desc)?;
        let bounds = super::capture::monitor_rect(fresh.desc.Monitor)?;
        let logical = logical_size_from_bounds(
            (bounds.right - bounds.left) as u32,
            (bounds.bottom - bounds.top) as u32,
            fresh_rotation,
        );
        ensure!(
            logical == expected_size && fresh_rotation == expected_rotation,
            "capture geometry changed during desktop switch"
        );
        *output = fresh;
    }
    Ok(())
}

pub(super) fn publish_capture(method: &str, index: u32, monitor: usize) -> Result<()> {
    let mut output = crate::capture_topology::open_checked(index, monitor)?;
    let (_, rotation) = conversion_input(method, &output.desc)?;
    let initial_bounds = super::capture::monitor_rect(output.desc.Monitor)?;
    let initial_logical = logical_size_from_bounds(
        (initial_bounds.right - initial_bounds.left) as u32,
        (initial_bounds.bottom - initial_bounds.top) as u32,
        rotation,
    );
    let cursor = Arc::new(AtomicBool::new(super::capture::initial_cursor_visibility()));
    let active = Arc::new(AtomicBool::new(true));
    let mut current_cursor = cursor.load(Ordering::Relaxed);
    let (mut capture, frame) = super::capture::open_with_first(
        || {
            crate::capture_topology::ensure_current(&output.factory)?;
            LocalCapture::open(method, &output, current_cursor, None)
        },
        |capture, start| capture.source.first_frame(output.desc.Monitor, start),
    )?;
    {
        let cursor = cursor.clone();
        let active = active.clone();
        thread::spawn(move || {
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                if let Some(visible) = super::capture::cursor_command(&line) {
                    cursor.store(visible, Ordering::Relaxed);
                }
            }
            active.store(false, Ordering::Release);
        });
    }
    let (texture, slice) = frame.texture()?;
    let device = unsafe { texture.GetDevice()? };
    let mut publisher = Published::new(&texture)?;
    ensure!(publisher.publish(&texture, slice)?, "initial shared capture busy");
    drop(texture);
    drop(frame);
    let _display = capture._display.take();
    let _apartment = capture._apartment.take();
    let mut local = LocalDuplicationRecovery::from_local(method, index, monitor, capture);
    let stdout_lock = std::io::stdout().lock();
    let raw_out = ManuallyDrop::new(unsafe { std::fs::File::from_raw_handle(stdout_lock.as_raw_handle()) });
    let mut stdout = BufWriter::with_capacity(256 * 1024, &*raw_out);
    unsafe {
        let _ = windows_sys::Win32::System::Threading::SetPriorityClass(
            windows_sys::Win32::System::Threading::GetCurrentProcess(),
            windows_sys::Win32::System::Threading::HIGH_PRIORITY_CLASS,
        );
        let _ = windows_sys::Win32::System::Threading::SetThreadPriority(
            windows_sys::Win32::System::Threading::GetCurrentThread(),
            windows_sys::Win32::System::Threading::THREAD_PRIORITY_HIGHEST,
        );
    }
    let handles = publisher.handles();
    let line = handles
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    writeln!(stdout, "{line}")?;
    stdout.flush()?;
    let display_name = crate::capture_topology::utf16_text(&output.desc.DeviceName);
    let res_w = (output.desc.DesktopCoordinates.right - output.desc.DesktopCoordinates.left)
        .unsigned_abs();
    let res_h = (output.desc.DesktopCoordinates.bottom - output.desc.DesktopCoordinates.top)
        .unsigned_abs();
    eprintln!(
        "Shared capture opened: {method} output {index} display={display_name} adapter=\"{}\" mode={res_w}x{res_h}, pid {}",
        output.adapter_name,
        std::process::id()
    );
    while active.load(Ordering::Acquire) {
        let (is_local_dup, expected_size) = if local.is_duplication() {
            (true, local.expected_size)
        } else {
            (false, initial_logical)
        };
        refresh_stale_output(
            method,
            index,
            monitor,
            is_local_dup,
            expected_size,
            rotation,
            &mut output,
        )?;
        let visible = cursor.load(Ordering::Relaxed);
        if visible != current_cursor {
            if let Some(src) = &mut local.source {
                src.set_cursor_visible(visible);
            }
            current_cursor = visible;
        }
        if let Some(src) = &mut local.source {
            match src.next_before(Instant::now() + Duration::from_millis(16)) {
                Ok(Some(frame)) => {
                    let (texture, slice) = frame.texture()?;
                    publisher.publish(&texture, slice)?;
                    local.lost_since = None;
                }
                Ok(None) => {}
                Err(err)
                    if local.is_duplication() && super::capture::is_duplication_lost(&err) =>
                {
                    eprintln!("Shared Desktop Duplication lost during desktop transition: {err}");
                    let _ = local.try_reopen(&device, &mut output, current_cursor)?;
                }
                Err(err) => return Err(err),
            }
        } else if local.is_duplication() {
            if !local.try_reopen(&device, &mut output, current_cursor)? {
                thread::sleep(Duration::from_millis(16));
            }
        } else {
            break;
        }
    }
    Ok(())
}

enum Input {
    Local(LocalCapture),
    Shared(Reader),
}

struct LocalDuplicationRecovery {
    index: u32,
    monitor: usize,
    scrgb: bool,
    pq: bool,
    expected_size: (u32, u32),
    expected_rotation: u32,
    running_as_system: bool,
    source: Option<Source>,
    lost_since: Option<Instant>,
    last_attempt: Option<Instant>,
}

impl LocalDuplicationRecovery {
    fn from_local(
        method: &str,
        index: u32,
        monitor: usize,
        capture: LocalCapture,
    ) -> Self {
        let (scrgb, pq) = (method != "ddx", method == "scrgb-pq");
        let (expected_size, expected_rotation, is_dup) = match &capture.source {
            Source::Duplication(desktop) => (desktop.size(), desktop.rotation(), true),
            Source::Graphics(_) => ((0, 0), 0, false),
        };
        let running_as_system = if is_dup {
            super::capture::thread_desktop::is_running_as_system()
        } else {
            false
        };
        Self {
            index,
            monitor,
            scrgb,
            pq,
            expected_size,
            expected_rotation,
            running_as_system,
            source: Some(capture.source),
            lost_since: None,
            last_attempt: None,
        }
    }

    fn is_duplication(&self) -> bool {
        self.expected_size != (0, 0)
    }

    fn can_attempt_reopen(&self, now: Instant) -> bool {
        !(self.lost_since.is_some()
            && self
                .last_attempt
                .is_some_and(|prev| now.saturating_duration_since(prev) < Duration::from_millis(250)))
    }

    fn max_wait(&self) -> Duration {
        if self.running_as_system {
            Duration::from_secs(30)
        } else {
            Duration::from_millis(1500)
        }
    }

    fn try_reopen(
        &mut self,
        device: &ID3D11Device,
        output: &mut crate::capture_topology::CaptureOutput,
        cursor_visible: bool,
    ) -> Result<bool> {
        let now = Instant::now();
        if !self.can_attempt_reopen(now) {
            return Ok(false);
        }
        let started = self.lost_since.get_or_insert(now);
        self.last_attempt = Some(now);
        self.source = None;
        let fresh = crate::capture_topology::open_checked(self.index, self.monitor);
        let attempt = fresh.and_then(|fresh_output| {
            let mut desktop = Desktop::reopen_on_device(
                device,
                &fresh_output.output,
                self.scrgb,
                self.pq,
                self.expected_size,
                self.expected_rotation,
            )?;
            let mut source = Source::Duplication(desktop);
            source.set_cursor_visible(cursor_visible);
            desktop = match source {
                Source::Duplication(d) => d,
                _ => unreachable!(),
            };
            Ok((fresh_output, Source::Duplication(desktop)))
        });
        match attempt {
            Ok((fresh_output, src)) => {
                *output = fresh_output;
                self.source = Some(src);
                self.lost_since = None;
                eprintln!("Recovered Desktop Duplication across desktop transition");
                Ok(true)
            }
            Err(err) if super::capture::is_geometry_changed(&err) => Err(err),
            Err(err) => {
                if started.elapsed() >= self.max_wait() {
                    Err(err)
                } else {
                    Ok(false)
                }
            }
        }
    }
}

fn parse_capture_feed_token(
    token: &std::ffi::OsStr,
) -> Result<(u32, [usize; HANDLE_COUNT])> {
    let token = token
        .to_str()
        .context("FEED_ERR_INVALID_UTF8: shared capture token is not valid UTF-8")?;
    let (pid_str, handles_str) = token
        .split_once(' ')
        .context("FEED_ERR_MALFORMED_TOKEN: shared capture token missing PID delimiter")?;
    let pid: u32 = pid_str
        .parse()
        .with_context(|| format!("FEED_ERR_INVALID_PID: invalid publisher pid '{pid_str}'"))?;
    anyhow::ensure!(pid != 0, "FEED_ERR_INVALID_PID: publisher pid cannot be 0");
    let parsed: Vec<usize> = handles_str
        .split_ascii_whitespace()
        .map(|s| {
            s.parse::<usize>().with_context(|| {
                format!("FEED_ERR_INVALID_HANDLE: unparseable handle value '{s}'")
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let count = parsed.len();
    let handles: [usize; HANDLE_COUNT] = parsed.try_into().map_err(|_| {
        anyhow::anyhow!(
            "FEED_ERR_HANDLE_COUNT_MISMATCH: expected {} shared capture handles, got {}",
            HANDLE_COUNT,
            count
        )
    })?;
    Ok((pid, handles))
}

impl Input {
    fn open(
        method: &str,
        output: &crate::capture_topology::CaptureOutput,
        min_update_interval: Option<Duration>,
    ) -> Result<Self> {
        if let Some(token) = std::env::var_os("PIULINK_CAPTURE_FEED") {
            let (pid, handles) = match parse_capture_feed_token(&token) {
                Ok(parsed) => parsed,
                Err(err) => {
                    eprintln!("Capture feed parse failed: {err:#}");
                    return Err(err);
                }
            };
            let reader = Reader::open(&output.adapter, pid, handles).map_err(|err| {
                eprintln!("Capture feed open failed (FEED_ERR_OPEN_FAILED, pid={pid}): {err:#}");
                err
            })?;
            return Ok(Self::Shared(reader));
        }
        Ok(Self::Local(LocalCapture::open(
            method, output, super::capture::initial_cursor_visibility(), min_update_interval,
        )?))
    }

    fn first_frame(&mut self, monitor: HMONITOR, start: Instant) -> Result<Option<super::capture::DesktopFrame>> {
        match self {
            Self::Local(capture) => Ok(Some(capture.source.first_frame(monitor, start)?)),
            Self::Shared(_) => Ok(None),
        }
    }
}

fn sample_shared_frame(
    due: Instant,
    mut wait_event: impl FnMut(Instant) -> Result<bool>,
    mut read: impl FnMut() -> Result<Option<()>>,
) -> Result<bool> {
    // Poll immediately for an already-published frame, then wait on the
    // publisher's Win32 Event until `due` so fresh frames encode without
    // blind pre-deadline sleep latency or VSync phase-walk hitches.
    loop {
        if read()?.is_some() {
            return Ok(true);
        }
        if !wait_event(due)? {
            return Ok(read()?.is_some());
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeBackend {
    Nvenc,
    Amf,
    Qsv,
}

enum NativeEncoder {
    Nvenc(Encoder),
    Amf(super::amf::Encoder),
    Qsv(super::qsv::Encoder),
}

impl NativeEncoder {
    fn open(texture: &ID3D11Texture2D, settings: &Settings, backend: NativeBackend) -> Result<Self> {
        match backend {
            NativeBackend::Nvenc => Ok(Self::Nvenc(Encoder::open(texture, settings)?)),
            NativeBackend::Amf => Ok(Self::Amf(super::amf::Encoder::open(texture, settings)?)),
            NativeBackend::Qsv => Ok(Self::Qsv(super::qsv::Encoder::open(texture, settings)?)),
        }
    }

    fn set_rate(&mut self, change: RateChange) -> bool {
        match self {
            Self::Nvenc(e) => e.set_rate(change),
            Self::Amf(e) => e.set_rate(change),
            Self::Qsv(e) => e.set_rate(change),
        }
    }

    fn target_kbps(&self) -> u32 {
        match self {
            Self::Nvenc(e) => e.target_kbps(),
            Self::Amf(e) => e.target_kbps(),
            Self::Qsv(e) => e.target_kbps(),
        }
    }

    fn can_force_idr(&self, frame: u64, minimum_gap: u64) -> bool {
        match self {
            Self::Nvenc(e) => e.can_force_idr(frame, minimum_gap),
            Self::Amf(e) => e.can_force_idr(frame, minimum_gap),
            Self::Qsv(e) => e.can_force_idr(frame, minimum_gap),
        }
    }

    fn invalidate(&mut self, first: u64, last: u64) -> Option<bool> {
        match self {
            Self::Nvenc(e) => e.invalidate(first, last),
            Self::Amf(e) => e.invalidate(first, last),
            Self::Qsv(e) => e.invalidate(first, last),
        }
    }

    fn observe(&mut self, bytes: usize, qp: u32, idr: bool) -> Option<u32> {
        match self {
            Self::Nvenc(e) => e.observe(bytes, qp, idr),
            Self::Amf(e) => e.observe(bytes, qp, idr),
            Self::Qsv(e) => e.observe(bytes, qp, idr),
        }
    }

    fn encode(&mut self, frame: u64, idr: bool) -> Result<(Vec<u8>, bool, u32)> {
        match self {
            Self::Nvenc(e) => e.encode(frame, idr),
            Self::Amf(e) => e.encode(frame, idr),
            Self::Qsv(e) => e.encode(frame, idr),
        }
    }

    fn reconfigure_resolution(
        &mut self,
        new_w: u32,
        new_h: u32,
        new_texture: &ID3D11Texture2D,
    ) -> Result<()> {
        match self {
            Self::Nvenc(e) => e.reconfigure_resolution(new_w, new_h, Some(new_texture)),
            Self::Amf(e) => e.reconfigure_resolution_with_texture(new_w, new_h, new_texture),
            Self::Qsv(e) => e.reconfigure_resolution_with_texture(new_w, new_h, new_texture),
        }
    }
}

pub fn stream(args: &[String]) -> Result<()> {
    stream_with_backend(args, NativeBackend::Nvenc)
}

pub fn stream_with_backend(args: &[String], backend: NativeBackend) -> Result<()> {
    let adaptive = args.last().is_some_and(|s| s == "--adaptive");
    let args = if adaptive {
        &args[..args.len() - 1]
    } else {
        args
    };
    let chroma444 = args.last().is_some_and(|s| s == "--444");
    let args = if chroma444 {
        &args[..args.len() - 1]
    } else {
        args
    };
    let main10 = args.last().is_some_and(|s| s == "--main10");
    let args = if main10 {
        &args[..args.len() - 1]
    } else {
        args
    };
    let [source, index, monitor, width, height, rate, csc, codec, kbps, refs] = args else {
        anyhow::bail!("missing native capture or encoder settings");
    };
    let index = index.parse::<u32>()?;
    let monitor = monitor.parse::<usize>()?;
    let (n, d) = rate.split_once('/').context("invalid frame rate")?;
    let csc = csc.parse::<i32>()?;
    let pq = source == "scrgb-pq" || source == "wgc-pq";
    ensure!(!pq || main10, "PQ capture requires 10-bit encoding");
    let color = Colorspace::from_client(csc, i32::from(main10), pq);
    let settings = Settings {
        codec: codec.parse()?,
        width: width.parse()?,
        height: height.parse()?,
        numerator: n.parse()?,
        denominator: d.parse()?,
        kbps: kbps.parse()?,
        refs: refs.parse()?,
        color: desktop_codec_color(color),
        options: configured_tuning(),
    };
    ensure!(
        settings.width % 2 == 0
            && settings.height % 2 == 0
            && (64..=8192).contains(&settings.width)
            && (64..=8192).contains(&settings.height)
            && settings.denominator > 0
            && settings.numerator >= settings.denominator
            && u64::from(settings.numerator) <= 240 * u64::from(settings.denominator)
            && (0..=if main10 { 5 } else { 3 }).contains(&csc),
        "invalid native desktop parameters"
    );
    if backend == NativeBackend::Nvenc {
        let driver = mini_nvcodec::require_nvenc().context("loading NVIDIA driver")?;
        ensure!(
            mini_nvcodec::NvencApiVersion::V13_0.supported_by(driver.max_supported_version),
            "driver needs compatibility encoder"
        );
    }
    let mut output = crate::capture_topology::open_checked(index, monitor)?;
    let (white, rotation) = conversion_input(source, &output.desc)?;
    let initial_bounds = super::capture::monitor_rect(output.desc.Monitor)?;
    let initial_logical = logical_size_from_bounds(
        (initial_bounds.right - initial_bounds.left) as u32,
        (initial_bounds.bottom - initial_bounds.top) as u32,
        rotation,
    );
    let period = Duration::from_nanos(
        1_000_000_000 * u64::from(settings.denominator) / u64::from(settings.numerator),
    );
    let min_interval = period * 98 / 100;
    let (input, first_frame) = super::capture::open_with_first(
        || {
            crate::capture_topology::ensure_current(&output.factory)?;
            Input::open(source, &output, Some(min_interval))
        },
        |input, start| input.first_frame(output.desc.Monitor, start),
    )?;
    let (first, slice) = match (&input, &first_frame) {
        (Input::Shared(reader), _) => (reader.textures()[0].clone(), 0),
        (Input::Local(_), Some(frame)) => frame.texture()?,
        _ => anyhow::bail!("missing native capture frame"),
    };
    let device = unsafe { first.GetDevice()? };
    if matches!(backend, NativeBackend::Amf | NativeBackend::Qsv) {
        let (expected_vendor, label) = match backend {
            NativeBackend::Amf => (0x1002, "AMF / AMD"),
            NativeBackend::Qsv => (0x8086, "QSV / Intel"),
            NativeBackend::Nvenc => unreachable!(),
        };
        if let Ok(dxgi_device) = device.cast::<IDXGIDevice>() {
            if let Ok(adapter) = unsafe { dxgi_device.GetAdapter() } {
                if let Ok(desc) = unsafe { adapter.GetDesc() } {
                    ensure!(
                        desc.VendorId == expected_vendor,
                        "native {label} requires a matching capture adapter (captured display is on vendor 0x{:04x})",
                        desc.VendorId
                    );
                }
            }
        }
    }
    let (format, rows) = surface_format(main10, chroma444);
    let mut surface = None;
    unsafe {
        device.CreateTexture2D(
            &D3D11_TEXTURE2D_DESC {
                Width: settings.width,
                Height: settings.height * rows,
                ArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                ..Default::default()
            },
            None,
            Some(&mut surface),
        )?;
    }
    let mut _surface = surface.context("allocate hardware encoder surface")?;
    let mut converter = match &input {
        Input::Local(_) => Converter::with_texture(
            &first, settings.width, settings.height, color, white, rotation, Some(&_surface),
        )?,
        Input::Shared(reader) => Converter::with_shared_textures(
            reader.textures(), settings.width, settings.height, color, white, rotation, Some(&_surface),
        )?,
    };
    let mut encoder = NativeEncoder::open(&_surface, &settings, backend)?;
    if adaptive && backend == NativeBackend::Nvenc {
        ensure!(
            encoder.set_rate(RateChange::Enable),
            "restore adaptive encoder mode"
        );
        eprintln!("PLAUTORATE {}", encoder.target_kbps());
    }
    // Only this thread touches the D3D context and the NVENC session.
    let (send, commands) = mpsc::sync_channel(4);
    thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });
    let stdout_lock = std::io::stdout().lock();
    let raw_out = ManuallyDrop::new(unsafe { std::fs::File::from_raw_handle(stdout_lock.as_raw_handle()) });
    let mut stdout = BufWriter::with_capacity(256 * 1024, &*raw_out);
    unsafe {
        let _ = windows_sys::Win32::System::Threading::SetPriorityClass(
            windows_sys::Win32::System::Threading::GetCurrentProcess(),
            windows_sys::Win32::System::Threading::HIGH_PRIORITY_CLASS,
        );
        let _ = windows_sys::Win32::System::Threading::SetThreadPriority(
            windows_sys::Win32::System::Threading::GetCurrentThread(),
            windows_sys::Win32::System::Threading::THREAD_PRIORITY_HIGHEST,
        );
    }
    let timer = super::windows_timer::Timer::open().context("creating native encode deadline timer")?;
    let epoch = Instant::now();
    let mut frame = 1u64;
    match &input {
        Input::Local(_) => converter.render(&first, slice)?,
        Input::Shared(reader) => {
            let deadline = Instant::now() + Duration::from_millis(100);
            while reader.read(1, |slot| converter.render_shared(slot))?.is_none() {
                ensure!(Instant::now() < deadline, "initial shared capture read timed out");
                let _ = timer.event_before(reader.event(), deadline)?;
            }
        }
    }
    drop(first);
    drop(first_frame);
    let mut cursor_visible = super::capture::initial_cursor_visibility();
    enum StreamInput {
        Local(LocalDuplicationRecovery, Option<crate::display_power::DisplayAwake>, Option<wgc::Apartment>),
        Shared(Reader),
    }
    let mut stream_input = match input {
        Input::Local(mut capture) => {
            let display = capture._display.take();
            let apartment = capture._apartment.take();
            StreamInput::Local(
                LocalDuplicationRecovery::from_local(source, index, monitor, capture),
                display,
                apartment,
            )
        }
        Input::Shared(reader) => StreamInput::Shared(reader),
    };
    let mut due = Instant::now();
    // Back-to-back IDRs can exhaust the encoder's low-latency bitrate budget.
    // Keep recovery pending until any IDR is emitted, allowing about 80 ms between IDRs.
    let minimum_idr_gap =
        (80 * u64::from(settings.numerator)).div_ceil(1000 * u64::from(settings.denominator));
    let mut pending_idr = false;
    let mut recovered = false;
    let mut last_frame_fresh = true;
    let mut settle_refinements = 0u8;
    let static_low_hz = load_static_low_hz_pref();
    if static_low_hz {
        eprintln!("Static low-Hz mode: enabled (~4 Hz idle keepalive)");
    } else {
        eprintln!("Static low-Hz mode: default (~10 Hz idle keepalive)");
    }
    const MAX_RESIZE_RETRIES: u8 = 3;
    const MAX_RESIZE_COOLDOWNS: u8 = 3;
    const RESIZE_COOLDOWN: Duration = Duration::from_secs(5);
    const RESIZE_STABLE_RESET: Duration = Duration::from_secs(60);
    let mut resize_retry_state: Option<((u32, u32), u8)> = None;
    let mut resize_cooldown_until: Option<((u32, u32), Instant)> = None;
    let mut resize_cooldown_cycles: Option<((u32, u32), u8)> = None;
    loop {
        let (is_local_dup, expected_size) = match &stream_input {
            StreamInput::Local(local, _, _) if local.is_duplication() => (true, local.expected_size),
            _ => (false, initial_logical),
        };
        refresh_stale_output(
            source,
            index,
            monitor,
            is_local_dup,
            expected_size,
            rotation,
            &mut output,
        )?;
        loop {
            let cmd = match commands.try_recv() {
                Ok(cmd) => cmd,
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Ok(());
                }
                Err(_) => break,
            };
            if let Some(visible) = super::capture::cursor_command(&cmd) {
                cursor_visible = visible;
                if let StreamInput::Local(local, _, _) = &mut stream_input {
                    if let Some(src) = &mut local.source {
                        src.set_cursor_visible(visible);
                    }
                }
            } else if cmd == "idr" {
                pending_idr = true;
            } else if let Some(range) = cmd.strip_prefix("invalidate ") {
                let parsed = range
                    .split_once(' ')
                    .and_then(|(f, l)| Some((f.parse().ok()?, l.parse().ok()?)));
                apply_invalidation_result(
                    parsed.and_then(|(f, l)| encoder.invalidate(f, l)),
                    &mut pending_idr,
                    &mut recovered,
                );
            } else if matches!(cmd.as_str(), "adaptive 0" | "adaptive 1") {
                let enabled = cmd == "adaptive 1";
                let change = if enabled {
                    RateChange::Enable
                } else {
                    RateChange::Disable
                };
                let accepted = encoder.set_rate(change);
                let state = if accepted { 1 + u32::from(enabled) } else { 0 };
                eprintln!(
                    "PLADAPT {} {state} {}",
                    u32::from(enabled),
                    encoder.target_kbps()
                );
            } else if let Some(target) = cmd
                .strip_prefix("rate ")
                .and_then(|s| s.parse::<u32>().ok())
            {
                let applied = encoder.set_rate(RateChange::Manual(target));
                let confirmed = if applied { encoder.target_kbps() } else { 0 };
                eprintln!("PLRATE {target} {confirmed}");
            }
        }
        let last_encode_at = Instant::now();
        let pts = epoch.elapsed().as_micros();
        let idr = frame == 1 || (pending_idr && encoder.can_force_idr(frame, minimum_idr_gap));
        let (data, key, qp) = encoder.encode(frame, idr)?;
        if key {
            pending_idr = false;
        }
        settle_refinements = next_settle_refinements(
            last_frame_fresh,
            settle_refinements,
            qp,
            settings.codec,
        );
        if let Some(target) = encoder.observe(data.len(), qp, key) {
            eprintln!("PLAUTORATE {target}");
        }
        // Format PLFRAME into a stack buffer and emit in one write_all call to preserve the
        // parent-child stderr framing protocol (encoded_frame.rs) without per-piece locking.
        {
            let mut line_buf = [0u8; 128];
            let kind = if key {
                "K"
            } else if recovered {
                "R"
            } else {
                "N"
            };
            let written = {
                let mut cursor = &mut line_buf[..];
                if write!(
                    cursor,
                    "PLFRAME {} {kind} {pts} 1/1000000 {frame}\n",
                    data.len()
                )
                .is_ok()
                {
                    let remaining = cursor.len();
                    Some(128 - remaining)
                } else {
                    None
                }
            };
            if let Some(written) = written {
                let _ = std::io::stderr().write_all(&line_buf[..written]);
            }
        }
        stdout.write_all(&data)?;
        stdout.flush()?;
        recovered = false;
        frame = frame.checked_add(1).context("frame sequence exhausted")?;
        // Acquire and convert while waiting for the next encode deadline. Sleeping
        // first adds the capture and GPU copy time to every frame interval.
        // Send changed desktop images immediately at the negotiated rate. When
        // motion settles, encode a short burst of crisp refinement frames before
        // throttling static keepalive repeats to ~10 Hz so text sharpens quickly
        // without raising idle GPU utilization at 120/144/240 FPS.
        let keepalive_ticks = if settle_refinements > 0 {
            1
        } else {
            static_keepalive_skip_limit_for(period, static_low_hz)
        };
        last_frame_fresh = false;
        for _ in 0..keepalive_ticks {
            due += period;
            let fresh = match &mut stream_input {
                StreamInput::Local(local, _, _) => {
                    if let Some(src) = &mut local.source {
                        match src.next_for_encode(due, &timer) {
                            Ok(Some(next)) => {
                                let (texture, slice) = next.texture()?;
                                if let Some((raw_w, raw_h)) = src.take_pending_resize() {
                                    let now = Instant::now();
                                    let mut cooldown_cycles = match resize_cooldown_cycles {
                                        Some((cd_size, cycles)) if cd_size == (raw_w, raw_h) => {
                                            cycles
                                        }
                                        _ => {
                                            resize_cooldown_cycles = None;
                                            0
                                        }
                                    };
                                    let skip_resize =
                                        if let Some((cd_size, until)) = resize_cooldown_until {
                                            if cd_size == (raw_w, raw_h) {
                                                if cooldown_cycles >= MAX_RESIZE_COOLDOWNS {
                                                    if now < until {
                                                        src.restore_pending_resize((raw_w, raw_h));
                                                        true
                                                    } else {
                                                        // Stable window elapsed; reset cooldown counter and allow hot-resize again.
                                                        eprintln!(
                                                            "PLRESIZE_REENABLED {raw_w} {raw_h} after {}s stable window",
                                                            RESIZE_STABLE_RESET.as_secs()
                                                        );
                                                        resize_cooldown_until = None;
                                                        resize_cooldown_cycles = None;
                                                        cooldown_cycles = 0;
                                                        false
                                                    }
                                                } else if now < until {
                                                    src.restore_pending_resize((raw_w, raw_h));
                                                    true
                                                } else {
                                                    resize_cooldown_until = None;
                                                    false
                                                }
                                            } else {
                                                resize_cooldown_until = None;
                                                resize_cooldown_cycles = None;
                                                cooldown_cycles = 0;
                                                false
                                            }
                                        } else {
                                            false
                                        };
                                    if !skip_resize {
                                    let step = if settings.codec == 2 { 8 } else { 2 };
                                    let new_w = ((raw_w / step) * step).clamp(64, 8192);
                                    let new_h = ((raw_h / step) * step).clamp(64, 8192);
                                    let attempt = match resize_retry_state {
                                        Some((prev, count)) if prev == (raw_w, raw_h) => {
                                            count.saturating_add(1)
                                        }
                                        _ => 1,
                                    };
                                    let mut next_surface = None;
                                    let alloc = unsafe {
                                        device.CreateTexture2D(
                                            &D3D11_TEXTURE2D_DESC {
                                                Width: new_w,
                                                Height: new_h * rows,
                                                ArraySize: 1,
                                                MipLevels: 1,
                                                Format: format,
                                                SampleDesc: DXGI_SAMPLE_DESC {
                                                    Count: 1,
                                                    Quality: 0,
                                                },
                                                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                                                ..Default::default()
                                            },
                                            None,
                                            Some(&mut next_surface),
                                        )
                                    };
                                    let mut resize_err: Option<String> = None;
                                    match alloc {
                                        Ok(()) => match next_surface {
                                            Some(new_surf) => match Converter::with_texture(
                                                &texture,
                                                new_w,
                                                new_h,
                                                color,
                                                white,
                                                rotation,
                                                Some(&new_surf),
                                            ) {
                                                Ok(new_conv) => {
                                                    match encoder.reconfigure_resolution(
                                                        new_w, new_h, &new_surf,
                                                    ) {
                                                        Ok(()) => {
                                                            _surface = new_surf;
                                                            converter = new_conv;
                                                            pending_idr = true;
                                                            resize_retry_state = None;
                                                            resize_cooldown_until = None;
                                                            resize_cooldown_cycles = None;
                                                            eprintln!("PLRESIZE {new_w} {new_h}");
                                                        }
                                                        Err(err) => {
                                                            resize_err = Some(format!(
                                                                "encoder reconfigure failed: {err}"
                                                            ));
                                                        }
                                                    }
                                                }
                                                Err(err) => {
                                                    resize_err = Some(format!(
                                                        "converter creation failed: {err}"
                                                    ));
                                                }
                                            },
                                            None => {
                                                resize_err = Some(
                                                    "CreateTexture2D returned empty surface"
                                                        .to_string(),
                                                );
                                            }
                                        },
                                        Err(err) => {
                                            resize_err =
                                                Some(format!("CreateTexture2D failed: {err}"));
                                        }
                                    }
                                    if let Some(reason) = resize_err {
                                        if attempt < MAX_RESIZE_RETRIES {
                                            eprintln!(
                                                "Hot encoder resize to {new_w}x{new_h} failed (attempt {attempt}/{MAX_RESIZE_RETRIES}), will retry: {reason}"
                                            );
                                            resize_retry_state = Some(((raw_w, raw_h), attempt));
                                            src.restore_pending_resize((raw_w, raw_h));
                                        } else {
                                            let next_cycles = cooldown_cycles.saturating_add(1);
                                            resize_retry_state = None;
                                            resize_cooldown_cycles =
                                                Some(((raw_w, raw_h), next_cycles));
                                            if next_cycles >= MAX_RESIZE_COOLDOWNS {
                                                eprintln!(
                                                    "PLRESIZE_DISABLED {new_w} {new_h} after {next_cycles} cooldown cycles ({attempt} attempts, retry after {}s): {reason}",
                                                    RESIZE_STABLE_RESET.as_secs()
                                                );
                                                resize_cooldown_until = Some((
                                                    (raw_w, raw_h),
                                                    Instant::now() + RESIZE_STABLE_RESET,
                                                ));
                                                src.restore_pending_resize((raw_w, raw_h));
                                            } else {
                                                eprintln!(
                                                    "PLRESIZE_DEGRADED {new_w} {new_h} cooldown={}s cycle={next_cycles}/{MAX_RESIZE_COOLDOWNS} after {attempt} attempts: {reason}",
                                                    RESIZE_COOLDOWN.as_secs()
                                                );
                                                resize_cooldown_until = Some((
                                                    (raw_w, raw_h),
                                                    Instant::now() + RESIZE_COOLDOWN,
                                                ));
                                                src.restore_pending_resize((raw_w, raw_h));
                                            }
                                        }
                                    }
                                    }
                                    // A failed reconfiguration keeps the old encoder surface, but
                                    // capture has already switched to the new input dimensions.
                                    converter.fit_local_input(
                                        &texture, &_surface, rows, color, white, rotation,
                                    )?;
                                }
                                converter.render(&texture, slice)?;
                                local.lost_since = None;
                                true
                            }
                            Ok(None) => false,
                            Err(err)
                                if local.is_duplication()
                                    && super::capture::is_duplication_lost(&err) =>
                            {
                                eprintln!("Native Desktop Duplication lost during desktop transition: {err}");
                                if local.try_reopen(&device, &mut output, cursor_visible)? {
                                    pending_idr = true;
                                }
                                false
                            }
                            Err(err) => return Err(err),
                        }
                    } else if local.is_duplication() {
                        if local.try_reopen(&device, &mut output, cursor_visible)? {
                            pending_idr = true;
                        }
                        false
                    } else {
                        false
                    }
                }
                StreamInput::Shared(reader) => sample_shared_frame(
                    due,
                    |deadline| Ok(timer.event_before(reader.event(), deadline)?),
                    || reader.read(0, |slot| converter.render_shared(slot)),
                )?,
            };
            // Poll stdin control commands during static keepalive waits so IDR,
            // reference invalidation, or bitrate updates never stall up to 100ms.
            let mut wake_for_command = false;
            loop {
                match commands.try_recv() {
                    Ok(cmd) => {
                        if let Some(visible) = super::capture::cursor_command(&cmd) {
                            cursor_visible = visible;
                            if let StreamInput::Local(local, _, _) = &mut stream_input {
                                if let Some(src) = &mut local.source {
                                    src.set_cursor_visible(visible);
                                }
                            }
                        } else if cmd == "idr" {
                            pending_idr = true;
                        } else if let Some(range) = cmd.strip_prefix("invalidate ") {
                            let parsed = range
                                .split_once(' ')
                                .and_then(|(f, l)| Some((f.parse().ok()?, l.parse().ok()?)));
                            let was_recovered = recovered;
                            apply_invalidation_result(
                                parsed.and_then(|(f, l)| encoder.invalidate(f, l)),
                                &mut pending_idr,
                                &mut recovered,
                            );
                            if recovered && !was_recovered {
                                wake_for_command = true;
                            }
                        } else if matches!(cmd.as_str(), "adaptive 0" | "adaptive 1") {
                            let enabled = cmd == "adaptive 1";
                            let change = if enabled {
                                RateChange::Enable
                            } else {
                                RateChange::Disable
                            };
                            let accepted = encoder.set_rate(change);
                            let state = if accepted { 1 + u32::from(enabled) } else { 0 };
                            eprintln!(
                                "PLADAPT {} {state} {}",
                                u32::from(enabled),
                                encoder.target_kbps()
                            );
                            wake_for_command = true;
                        } else if let Some(target) = cmd
                            .strip_prefix("rate ")
                            .and_then(|s| s.parse::<u32>().ok())
                        {
                            let applied = encoder.set_rate(RateChange::Manual(target));
                            let confirmed = if applied { encoder.target_kbps() } else { 0 };
                            eprintln!("PLRATE {target} {confirmed}");
                            wake_for_command = true;
                        }
                    }
                    Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            let now = Instant::now();
            let late = now >= due + period;
            let has_active_source = match &stream_input {
                StreamInput::Local(local, _, _) => local.source.is_some(),
                StreamInput::Shared(_) => true,
            };
            let can_force_idr = pending_idr && encoder.can_force_idr(frame, minimum_idr_gap);
            let skip_wait = should_skip_idle_wait(
                has_active_source,
                pending_idr,
                can_force_idr,
                wake_for_command,
            );
            if fresh {
                // Encode newly acquired frames immediately without waiting for `due`,
                // phase-locking `due` to `now` while enforcing a light minimum-interval
                // guard so FPS cannot run away above the negotiated refresh rate.
                let earliest = last_encode_at + min_interval;
                if now < earliest {
                    timer.wait_until(earliest)?;
                    due = earliest;
                } else {
                    due = now;
                }
                last_frame_fresh = true;
            } else {
                if late {
                    due = now;
                }
                if !skip_wait {
                    timer.wait_until(due)?;
                }
            }
            if fresh || late || skip_wait {
                break;
            }
        }
    }
}

fn should_skip_idle_wait(
    has_active_source: bool,
    pending_idr: bool,
    can_force_idr: bool,
    wake_for_command: bool,
) -> bool {
    if !has_active_source {
        return false;
    }
    (pending_idr && can_force_idr) || wake_for_command
}

const MAX_SETTLE_REFINEMENTS: u8 = 6;

fn next_settle_refinements(fresh: bool, remaining: u8, last_qp: u32, codec: u32) -> u8 {
    // Allow up to 3 rapid refinement frames after desktop motion stops whenever
    // the previous frame's QP is still above the crisp-text threshold.
    let crisp_qp = if codec == 2 { 110 } else { 26 };
    let needs_refinement = last_qp == 0 || last_qp > crisp_qp;
    if !needs_refinement {
        0
    } else if fresh {
        MAX_SETTLE_REFINEMENTS
    } else {
        remaining.saturating_sub(1)
    }
}

fn parse_prefs_static_low_hz(raw: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(raw)
        .ok()
        .and_then(|val| val.get("staticLowHz").and_then(|v| v.as_bool()))
        .unwrap_or(false)
}

fn load_static_low_hz_pref() -> bool {
    let base = std::env::var_os("PIULINK_PROFILE_LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()));
    let Some(base) = base else {
        return false;
    };
    let path = std::path::PathBuf::from(base)
        .join("PiuLink")
        .join("RustHost")
        .join("host-prefs.json");
    std::fs::read_to_string(path)
        .ok()
        .map(|raw| parse_prefs_static_low_hz(&raw))
        .unwrap_or(false)
}

fn static_keepalive_skip_limit_for(period: Duration, static_low_hz: bool) -> u32 {
    // Target ~10 Hz keepalive by default, or ~4 Hz when `staticLowHz` is enabled,
    // so idle GPU utilization stays low while active frames still break out immediately.
    let period_us = period.as_micros().max(1);
    let (target_us, max_skip) = if static_low_hz {
        (250_000u128, 60u128)
    } else {
        (100_000u128, 24u128)
    };
    ((target_us + period_us / 2) / period_us).clamp(2, max_skip) as u32
}

#[cfg(test)]
fn static_keepalive_skip_limit(period: Duration) -> u32 {
    static_keepalive_skip_limit_for(period, false)
}

#[cfg(test)]
mod tests {
    use super::{
        apply_invalidation_result, desktop_codec_color, logical_size_from_bounds,
        next_settle_refinements, parse_prefs_static_low_hz, sample_shared_frame,
        should_skip_idle_wait, static_keepalive_skip_limit, static_keepalive_skip_limit_for,
        Colorspace, LocalDuplicationRecovery, MAX_SETTLE_REFINEMENTS,
    };
    use std::time::{Duration, Instant};

    #[test]
    fn static_keepalive_caps_idle_repeats_near_ten_hz() {
        assert_eq!(static_keepalive_skip_limit(Duration::from_secs_f64(1.0 / 30.0)), 3);
        assert_eq!(static_keepalive_skip_limit(Duration::from_secs_f64(1.0 / 60.0)), 6);
        assert_eq!(static_keepalive_skip_limit(Duration::from_secs_f64(1.0 / 120.0)), 12);
        assert_eq!(static_keepalive_skip_limit(Duration::from_secs_f64(1.0 / 240.0)), 24);
    }

    #[test]
    fn static_low_hz_pref_parses_and_lowers_idle_keepalive_near_four_hz() {
        assert!(parse_prefs_static_low_hz(r#"{"staticLowHz":true}"#));
        assert!(!parse_prefs_static_low_hz(r#"{"staticLowHz":false}"#));
        assert!(!parse_prefs_static_low_hz(r#"{}"#));
        assert!(!parse_prefs_static_low_hz("not-json"));
        assert_eq!(
            static_keepalive_skip_limit_for(Duration::from_secs_f64(1.0 / 60.0), true),
            15
        );
        assert_eq!(
            static_keepalive_skip_limit_for(Duration::from_secs_f64(1.0 / 120.0), true),
            30
        );
        assert_eq!(
            static_keepalive_skip_limit_for(Duration::from_secs_f64(1.0 / 240.0), true),
            60
        );
    }

    #[test]
    fn settle_refinement_sharpens_blurry_frames_then_drops_to_idle_keepalive() {
        // High-QP active HEVC frame arms the full refinement burst.
        let r1 = next_settle_refinements(true, 0, 34, 1);
        assert_eq!(r1, MAX_SETTLE_REFINEMENTS);
        // Static refinement frames count down while QP stays above crisp threshold.
        let r2 = next_settle_refinements(false, r1, 30, 1);
        assert_eq!(r2, MAX_SETTLE_REFINEMENTS - 1);
        // Once QP converges to crisp text (<= 26), stop immediately for idle power savings.
        assert_eq!(next_settle_refinements(false, r2, 24, 1), 0);
        // Already-crisp active frame needs no extra settle frames.
        assert_eq!(next_settle_refinements(true, 0, 22, 1), 0);
        // AV1 uses 0..=255 scale (threshold 110).
        assert_eq!(next_settle_refinements(true, 0, 150, 2), MAX_SETTLE_REFINEMENTS);
        assert_eq!(next_settle_refinements(false, 2, 100, 2), 0);
    }

    #[test]
    fn rec709_desktops_signal_srgb_at_both_depths_and_ranges() {
        for csc in [2, 3] {
            for depth in [0, 1] {
                let color = Colorspace::from_client(csc, depth, false);
                let result = desktop_codec_color(color);
                assert_eq!((result.primaries, result.transfer, result.matrix), (1, 13, 1));
                assert_eq!(result.range, color.codec().range);
            }
        }
        for (csc, depth, hdr) in [(0, 0, false), (4, 1, false), (2, 1, true)] {
            let color = Colorspace::from_client(csc, depth, hdr);
            assert_eq!(desktop_codec_color(color).transfer, color.codec().transfer);
        }
    }

    #[test]
    fn shared_sampling_wakes_immediately_when_event_signals_before_due() {
        let due = Instant::now() + Duration::from_millis(16);
        let mut waits = Vec::new();
        let mut reads = [None, Some(())].into_iter();
        let fresh = sample_shared_frame(
            due,
            |deadline| {
                waits.push(deadline);
                Ok(true)
            },
            || Ok(reads.next().expect("unexpected attempt")),
        )
        .unwrap();
        assert!(fresh);
        assert_eq!(waits, [due]);
        assert_eq!(reads.next(), None);
    }

    #[test]
    fn shared_sampling_returns_immediately_without_waiting_when_frame_already_ready() {
        let due = Instant::now() + Duration::from_millis(16);
        let mut waits = 0;
        let mut attempts = 0;
        let fresh = sample_shared_frame(
            due,
            |_| {
                waits += 1;
                Ok(false)
            },
            || {
                attempts += 1;
                Ok(Some(()))
            },
        )
        .unwrap();
        assert!(fresh);
        assert_eq!(attempts, 1);
        assert_eq!(waits, 0);
    }

    #[test]
    fn late_shared_sampling_reads_once_even_after_consecutive_overruns() {
        let start = Instant::now();
        let mut samples = Vec::new();
        for frame in 1..=120 {
            let due = start + Duration::from_nanos(frame * 1_000_000_000 / 120);
            sample_shared_frame(
                due,
                |_| Ok(false),
                || {
                    samples.push(frame);
                    Ok((frame % 2 == 0).then_some(()))
                },
            )
            .unwrap();
        }
        assert_eq!(samples.into_iter().collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>(), (1..=120).collect::<Vec<_>>());
    }

    #[test]
    fn shared_sampling_reuses_the_previous_image_after_deadline_timeout() {
        let due = Instant::now() + Duration::from_millis(4);
        let mut attempts = 0;
        let mut events = [true, false].into_iter();
        let fresh = sample_shared_frame(
            due,
            |_| Ok(events.next().expect("unexpected wait")),
            || {
                attempts += 1;
                Ok(None)
            },
        )
        .unwrap();
        assert!(!fresh);
        assert_eq!(attempts, 3);
        assert_eq!(events.next(), None);
    }

    #[test]
    fn shared_sampling_rechecks_published_frame_on_timeout_boundary() {
        let due = Instant::now() + Duration::from_millis(4);
        let mut attempts = 0;
        let fresh = sample_shared_frame(
            due,
            |_| Ok(false),
            || {
                attempts += 1;
                Ok((attempts == 2).then_some(()))
            },
        )
        .unwrap();
        assert!(fresh);
        assert_eq!(attempts, 2);
    }

    #[test]
    fn declined_or_unavailable_reference_invalidation_forces_idr() {
        let (mut idr, mut recovered) = (false, false);
        apply_invalidation_result(None, &mut idr, &mut recovered);
        assert!(idr);
        assert!(!recovered);
    }

    #[test]
    fn successful_and_duplicate_reference_invalidation_keep_expected_frame_kind() {
        let (mut idr, mut recovered) = (false, false);
        apply_invalidation_result(Some(false), &mut idr, &mut recovered);
        assert!(!idr);
        assert!(!recovered);

        let (mut idr, mut recovered) = (false, false);
        apply_invalidation_result(Some(true), &mut idr, &mut recovered);
        assert!(!idr);
        assert!(recovered);

        apply_invalidation_result(Some(false), &mut idr, &mut recovered);
        assert!(!idr);
        assert!(recovered);
    }

    #[test]
    fn declined_invalidation_does_not_clear_an_existing_idr_request() {
        let (mut idr, mut recovered) = (true, false);
        apply_invalidation_result(Some(true), &mut idr, &mut recovered);
        apply_invalidation_result(None, &mut idr, &mut recovered);
        assert!(idr);
        assert!(recovered);
    }

    #[test]
    fn idle_wait_skip_requires_active_source_and_ready_idr_gap() {
        // When local.source is None (duplication lost), never skip frame cadence wait.
        assert!(!should_skip_idle_wait(false, true, true, false));
        assert!(!should_skip_idle_wait(false, true, true, true));
        assert!(!should_skip_idle_wait(false, false, false, true));

        // With active source, pending_idr only skips wait when minimum_idr_gap allows forcing IDR.
        assert!(!should_skip_idle_wait(true, true, false, false));
        assert!(should_skip_idle_wait(true, true, true, false));

        // Non-IDR wake commands (rate/recovered) still wake immediately when source is active.
        assert!(should_skip_idle_wait(true, false, false, true));
        assert!(!should_skip_idle_wait(true, false, false, false));
    }

    #[test]
    fn local_duplication_recovery_throttles_reopen_and_scales_window_by_privilege() {
        let t0 = Instant::now();
        let mut recovery = LocalDuplicationRecovery {
            index: 0,
            monitor: 1,
            scrgb: false,
            pq: false,
            expected_size: (1920, 1080),
            expected_rotation: 0,
            running_as_system: false,
            source: None,
            lost_since: None,
            last_attempt: None,
        };
        assert!(recovery.is_duplication());
        assert_eq!(recovery.max_wait(), Duration::from_millis(1500));
        assert!(recovery.can_attempt_reopen(t0));

        recovery.lost_since = Some(t0);
        recovery.last_attempt = Some(t0);
        assert!(!recovery.can_attempt_reopen(t0 + Duration::from_millis(249)));
        assert!(recovery.can_attempt_reopen(t0 + Duration::from_millis(250)));

        recovery.running_as_system = true;
        assert_eq!(recovery.max_wait(), Duration::from_secs(30));
    }

    #[test]
    fn logical_size_swaps_axes_on_odd_rotations() {
        assert_eq!(logical_size_from_bounds(1920, 1080, 0), (1920, 1080));
        assert_eq!(logical_size_from_bounds(1920, 1080, 1), (1080, 1920));
        assert_eq!(logical_size_from_bounds(1920, 1080, 2), (1920, 1080));
        assert_eq!(logical_size_from_bounds(1920, 1080, 3), (1080, 1920));
    }
}
