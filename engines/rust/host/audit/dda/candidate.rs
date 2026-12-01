#![allow(dead_code)]
use anyhow::{Context, Result};
use windows::Win32::Graphics::Dxgi::DXGI_OUTDUPL_POINTER_SHAPE_INFO;

#[path = "../../src/colorspace.rs"]
mod colorspace;
#[path = "../../src/dxgi_sdr/cursor.rs"]
mod cursor;
#[path = "../../src/dxgi_sdr/gpu.rs"]
mod gpu;

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [kind, width, height, pitch, payload, rotation, x, y] = args.as_slice() else {
        anyhow::bail!("expected shape and position");
    };
    let shape = cursor::Shape::decode(
        &hex::decode(payload)?,
        &DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: kind.parse()?,
            Width: width.parse()?,
            Height: height.parse()?,
            Pitch: pitch.parse()?,
            ..Default::default()
        },
    )
    .context("invalid replay input")?;
    for plane in [shape.alpha, shape.invert] {
        for pixel in plane {
            print!("{pixel:08x}");
        }
        println!();
    }
    let p = cursor::viewport(
        rotation.parse()?,
        [x.parse()?, y.parse()?],
        [1920, 1080],
        [shape.width as i32, shape.height as i32],
    );
    println!("{} {} {} {}", p[0], p[1], p[2], p[3]);
    Ok(())
}
