use anyhow::{ensure, Context, Result};
use std::io::Write;
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
#[path = "../dxgi_sdr/capture.rs"]
mod capture;
#[path = "../colorspace.rs"]
mod colorspace;
#[path = "../dxgi_sdr/cursor.rs"]
mod cursor;
#[path = "../dxgi_sdr/gpu.rs"]
mod gpu;
#[path = "../dxgi_sdr/nvenc.rs"]
mod nvenc;
#[path = "../dxgi_sdr/wgc.rs"]
mod wgc;
#[path = "../dxgi_sdr/white.rs"]
mod white;

#[path = "../dxgi_sdr/native_stream.rs"]
mod native_stream;
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.as_slice() == ["--probe-rfi"] {
        return native_stream::probe_invalidation();
    }
    if let [flag, codec] = args.as_slice() {
        if flag == "--probe-main10" {
            return native_stream::probe_main10(codec.parse()?);
        }
    }
    if let [flag, codec, depth] = args.as_slice() {
        if flag == "--probe-444" {
            return native_stream::probe_444(codec.parse()?, depth.parse()?);
        }
    }
    if args.first().is_some_and(|s| s == "--nvenc") {
        return native_stream::stream(&args[1..]);
    }
    let scrgb = !args.last().is_some_and(|arg| arg == "--bgra");
    let values = if scrgb {
        args.as_slice()
    } else {
        &args[..args.len() - 1]
    };
    let [index, width, height, rate, csc, monitor] = values else {
        anyhow::bail!("expected output, width, height, refresh fraction, CSC mode and monitor")
    };
    let index = index.parse::<u32>()?;
    let (width, height, csc) = (
        width.parse::<u32>()?,
        height.parse::<u32>()?,
        csc.parse::<i32>()?,
    );
    let (n, d) = rate.split_once('/').context("invalid frame rate")?;
    let (n, d) = (n.parse::<u32>()?, d.parse::<u32>()?);
    ensure!(
        (64..=3840).contains(&width)
            && (64..=2160).contains(&height)
            && width % 2 == 0
            && height % 2 == 0
            && d != 0
            && n >= d
            && u64::from(n) <= 120 * u64::from(d)
            && (0..=3).contains(&csc),
        "unsupported capture parameters"
    );
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }?;
    let adapter = unsafe { factory.EnumAdapters1(0)? };
    let output = unsafe { adapter.EnumOutputs(index)? };
    let desc = unsafe { output.GetDesc()? };
    ensure!(
        desc.Monitor.0 as usize == monitor.parse::<usize>()?,
        "capture output was replaced"
    );
    let scale = if scrgb {
        white::white_scale(&desc.DeviceName).context("SDR white unavailable for selected output")?
    } else {
        1.0
    };
    let mut desktop = capture::Desktop::open(&adapter, &output, scrgb, false)?;
    let first = desktop
        .next_before(Instant::now() + Duration::from_secs(2))?
        .context("Desktop Duplication did not deliver the initial frame")?;
    let rotation = (4 - desc.Rotation.0.saturating_sub(1)).rem_euclid(4) as u32;
    let converter = gpu::Converter::new(&first, width, height, csc, scale, rotation)?;
    let mut out = std::io::stdout().lock();
    converter.render(&first, 0)?;
    let period = Duration::from_nanos(1_000_000_000 * u64::from(d) / u64::from(n));
    let mut due = Instant::now();
    loop {
        converter.read(&mut out)?;
        out.flush()?;
        due += period;
        if let Some(frame) = desktop.next_before(due)? {
            converter.render(&frame, 0)?;
        }
        let now = Instant::now();
        if now >= due + period {
            due = now;
        }
        std::thread::sleep(due.saturating_duration_since(now));
    }
}
