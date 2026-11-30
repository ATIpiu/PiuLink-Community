use super::{
    capture::Desktop,
    colorspace::Colorspace,
    gpu::{surface_format, Converter},
    nvenc::{Encoder, Settings},
    wgc, white,
};
use anyhow::{ensure, Context, Result};
use piulink_stream_rate::RateChange;
use std::{
    io::{BufRead, Write},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows::Win32::Graphics::{
    Direct3D::D3D_DRIVER_TYPE_HARDWARE,
    Direct3D11::*,
    Dxgi::{Common::*, CreateDXGIFactory1, IDXGIFactory1},
};

// DESCRIBE precedes codec negotiation. Check for a working native RFI path
// on the default capture adapter; each live encoder checks its own codec caps.
pub fn probe_invalidation() -> Result<()> {
    probe(0, false, false)
}

pub fn probe_main10(codec: u32) -> Result<()> {
    ensure!(matches!(codec, 1 | 2), "unsupported 10-bit codec");
    probe(codec, true, false)
}

pub fn probe_444(codec: u32, depth: u32) -> Result<()> {
    ensure!(
        (codec <= 2 && depth == 8) || (matches!(codec, 1 | 2) && depth == 10),
        "unsupported 4:4:4 probe"
    );
    probe(codec, depth == 10, true)
}

fn probe(codec: u32, main10: bool, chroma444: bool) -> Result<()> {
    let (format, rows) = surface_format(main10, chroma444);
    let mut device = None;
    let mut surface = None;
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            Default::default(),
            Default::default(),
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
        device
            .context("missing default D3D11 device")?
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
            color: Colorspace::from_client(2, i32::from(main10), main10).codec(),
        },
    )?;
    if main10 || chroma444 {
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

pub fn stream(args: &[String]) -> Result<()> {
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
        color: color.codec(),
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
    let driver = mini_nvcodec::require_nvenc().context("loading NVIDIA driver")?;
    ensure!(
        mini_nvcodec::NvencApiVersion::V13_0.supported_by(driver.max_supported_version),
        "driver needs compatibility encoder"
    );
    let _apartment = matches!(source.as_str(), "wgc" | "wgc-pq")
        .then(wgc::Apartment::initialize)
        .transpose()?;
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
    let adapter = unsafe { factory.EnumAdapters1(0)? };
    let output = unsafe { adapter.EnumOutputs(index)? };
    let desc = unsafe { output.GetDesc()? };
    ensure!(desc.Monitor.0 as usize == monitor, "capture output changed");
    let inverse_rotation = (4 - desc.Rotation.0.saturating_sub(1)).rem_euclid(4) as u32;
    let (mut desktop, white, rotation) = match source.as_str() {
        "wgc" | "wgc-pq" => (
            Source::Graphics(wgc::Capture::open(&adapter, desc.Monitor, pq)?),
            1.0,
            0,
        ),
        "scrgb-pq" => (
            Source::Duplication(Desktop::open(&adapter, &output, true, true)?),
            1.0,
            inverse_rotation,
        ),
        "scrgb" => (
            Source::Duplication(Desktop::open(&adapter, &output, true, false)?),
            white::white_scale(&desc.DeviceName).context("SDR white unavailable")?,
            inverse_rotation,
        ),
        "ddx" => (
            Source::Duplication(Desktop::open(&adapter, &output, false, false)?),
            1.0,
            inverse_rotation,
        ),
        _ => anyhow::bail!("unsupported native capture method"),
    };
    let first_frame = desktop
        .next_before(Instant::now() + Duration::from_secs(2))?
        .context("capture did not deliver the initial desktop frame")?;
    let (first, slice) = first_frame.texture()?;
    let device = unsafe { first.GetDevice()? };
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
    let surface = surface.context("allocate hardware encoder surface")?;
    let converter = Converter::with_texture(
        &first,
        settings.width,
        settings.height,
        color,
        white,
        rotation,
        Some(&surface),
    )?;
    let mut encoder = Encoder::open(&surface, &settings)?;
    if adaptive {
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
    let mut stdout = std::io::stdout().lock();
    let epoch = Instant::now();
    let mut frame = 1u64;
    converter.render(&first, slice)?;
    drop(first);
    drop(first_frame);
    let period = Duration::from_nanos(
        1_000_000_000 * u64::from(settings.denominator) / u64::from(settings.numerator),
    );
    let mut due = Instant::now();
    loop {
        let mut idr = frame == 1;
        let mut recovered = false;
        for cmd in commands.try_iter() {
            if cmd == "idr" {
                idr = true;
            } else if let Some(range) = cmd.strip_prefix("invalidate ") {
                let parsed = range
                    .split_once(' ')
                    .and_then(|(f, l)| Some((f.parse().ok()?, l.parse().ok()?)));
                match parsed.and_then(|(f, l)| encoder.invalidate(f, l)) {
                    Some(changed) => recovered |= changed,
                    None => idr = true,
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
            } else if let Some(target) = cmd
                .strip_prefix("rate ")
                .and_then(|s| s.parse::<u32>().ok())
            {
                let applied = encoder.set_rate(RateChange::Manual(target));
                let confirmed = if applied { encoder.target_kbps() } else { 0 };
                eprintln!("PLRATE {target} {confirmed}");
            }
        }
        let pts = epoch.elapsed().as_micros();
        let (data, key, qp) = encoder.encode(frame, idr)?;
        if let Some(target) = encoder.observe(data.len(), qp, key) {
            eprintln!("PLAUTORATE {target}");
        }
        eprintln!(
            "PLFRAME {} {} {} 1/1000000 {}",
            data.len(),
            if key {
                "K"
            } else if recovered {
                "R"
            } else {
                "N"
            },
            pts,
            frame
        );
        stdout.write_all(&data)?;
        stdout.flush()?;
        frame = frame.checked_add(1).context("frame sequence exhausted")?;
        // Acquire and convert while waiting for the next encode deadline. Sleeping
        // first adds the capture and GPU copy time to every frame interval.
        due += period;
        let capture_deadline = due + period;
        // A stationary desktop stops delivering frames. Keep the last converted
        // surface so startup, decoder refresh and reference recovery can still proceed.
        if let Some(next) = desktop.next_before(capture_deadline)? {
            let (input, slice) = next.texture()?;
            converter.render(&input, slice)?;
        }
        let now = Instant::now();
        if now >= capture_deadline {
            due = now;
        }
        thread::sleep(due.saturating_duration_since(now));
    }
}

enum Source {
    Graphics(wgc::Capture),
    Duplication(Desktop),
}

impl Source {
    fn next_before(&mut self, deadline: Instant) -> Result<Option<DesktopFrame>> {
        match self {
            Self::Graphics(capture) => {
                Ok(capture.next_before(deadline)?.map(DesktopFrame::Graphics))
            }
            Self::Duplication(capture) => Ok(capture
                .next_before(deadline)?
                .map(DesktopFrame::Duplication)),
        }
    }
}

enum DesktopFrame {
    Graphics(wgc::Frame),
    Duplication(ID3D11Texture2D),
}

impl DesktopFrame {
    fn texture(&self) -> Result<(ID3D11Texture2D, u32)> {
        match self {
            Self::Graphics(frame) => Ok((frame.texture()?, 0)),
            Self::Duplication(texture) => Ok((texture.clone(), 0)),
        }
    }
}
