use anyhow::{ensure, Context, Result};
use std::io::Write;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
#[path = "../dxgi_sdr/capture.rs"]
mod capture;
#[path = "../colorspace.rs"]
mod colorspace;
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
    let [index, width, height, rate, csc, monitor] = args.as_slice() else {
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
    let desc = unsafe { factory.EnumAdapters1(0)?.EnumOutputs(index)?.GetDesc()? };
    ensure!(
        desc.Monitor.0 as usize == monitor.parse::<usize>()?,
        "capture output was replaced"
    );
    let scale = white::white_scale(&desc.DeviceName)
        .context("SDR white unavailable for selected output")?;
    let mut desktop = capture::Desktop::open(index, rate)?;
    let (first, slice) = desktop.next()?;
    let rotation = desc.Rotation.0.saturating_sub(1);
    ensure!((0..4).contains(&rotation), "unknown display rotation");
    let converter = gpu::Converter::new(first, width, height, csc, scale, rotation as u32)?;
    let mut out = std::io::stdout().lock();
    converter.write(first, slice, &mut out)?;
    out.flush()?;
    loop {
        let (frame, slice) = desktop.next()?;
        converter.write(frame, slice, &mut out)?;
        out.flush()?;
    }
}
