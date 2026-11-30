use anyhow::{Context, Result};
use std::{
    env,
    time::{Duration, Instant},
};
use windows::Win32::Graphics::{
    Dxgi::{CreateDXGIFactory1, IDXGIFactory1},
    Gdi::HMONITOR,
};

#[path = "../../src/dxgi_sdr/wgc.rs"]
mod wgc;
#[path = "../../src/dxgi_sdr/scheduling.rs"]
mod scheduling;
#[path = "../../src/windows_timer.rs"]
mod windows_timer;

fn main() -> Result<()> {
    let _apartment = wgc::Apartment::initialize()?;
    let args: Vec<_> = env::args().skip(1).collect();
    let [index, depth, scenario] = args.as_slice() else {
        anyhow::bail!("expected output index, capture bit depth and scenario");
    };
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
    let adapter = unsafe { factory.EnumAdapters1(0)? };
    let output = unsafe { adapter.EnumOutputs(index.parse()?)?.GetDesc()? };
    if matches!(scenario.as_str(), "invalid" | "recover") {
        let failed = wgc::Capture::open(&adapter, HMONITOR(-1isize as _), depth == "hdr", true).is_err();
        println!("{}", if failed { "rejected" } else { "accepted" });
        anyhow::ensure!(failed, "WGC accepted the invalid monitor handle");
        if scenario == "invalid" {
            return Ok(());
        }
    }
    let capture = wgc::Capture::open(&adapter, output.Monitor, depth == "hdr", true)?;
    if scenario == "cursor" {
        for visible in [false, false, true] {
            capture.set_cursor_visible(visible)?;
            println!("cursor={}", u8::from(capture.cursor_visible()?));
        }
    }
    let frame = capture
        .next_before(Instant::now() + Duration::from_secs(2))?
        .context("missing WGC frame")?;
    let texture = frame.texture()?;
    let mut desc = Default::default();
    unsafe { texture.GetDesc(&mut desc) };
    println!("{}x{} format={}", desc.Width, desc.Height, desc.Format.0);
    Ok(())
}
