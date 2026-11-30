use anyhow::{ensure, Context, Result};
use std::{env, fs};
use windows::Win32::Graphics::{
    Direct3D::D3D_DRIVER_TYPE_HARDWARE,
    Direct3D11::*,
    Dxgi::Common::{DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC},
};
#[path = "../../src/colorspace.rs"]
mod colorspace;
#[path = "../../src/dxgi_sdr/gpu.rs"]
mod gpu;
#[path = "../../src/dxgi_sdr/nvenc.rs"]
mod nvenc;
fn main() -> Result<()> {
    let a: Vec<_> = env::args().skip(1).collect();
    let kind = a.get(8).map(String::as_str);
    let hdr = matches!(kind, Some("pq" | "pq444"));
    let yuv444 = matches!(kind, Some("444" | "444-10" | "pq444"));
    let ten_bit = hdr || kind == Some("444-10");
    let args = if hdr || yuv444 { &a[..a.len() - 1] } else { &a };
    let [path, sw, sh, w, h, csc, scale, rotation] = args else {
        anyhow::bail!("invalid replay case")
    };
    let (sw, sh) = (sw.parse::<u32>()?, sh.parse::<u32>()?);
    let data = fs::read(path)?;
    ensure!(
        data.len() == sw as usize * sh as usize * 8,
        "invalid scRGB fixture"
    );
    let mut device = None;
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
        )
    }?;
    let device = device.context("creating replay device")?;
    let desc = D3D11_TEXTURE2D_DESC {
        Width: sw,
        Height: sh,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let init = D3D11_SUBRESOURCE_DATA {
        pSysMem: data.as_ptr().cast(),
        SysMemPitch: sw * 8,
        SysMemSlicePitch: 0,
    };
    let mut input = None;
    unsafe { device.CreateTexture2D(&desc, Some(&init), Some(&mut input)) }?;
    let input = input.context("creating replay texture")?;
    let (w, h, csc, scale, rotation) = (
        w.parse()?,
        h.parse()?,
        csc.parse()?,
        scale.parse()?,
        rotation.parse()?,
    );
    let color = colorspace::Colorspace::from_client(csc, i32::from(ten_bit), hdr);
    let mut pixels = vec![];
    if env::var_os("PIULINK_AUDIT_RAW").is_some() {
        let converter = gpu::Converter::raw(&input, w, h, color, scale, rotation, yuv444)?;
        converter.render(&input, 0)?;
        converter.read(&mut pixels)?;
    } else if yuv444 || env::var_os("PIULINK_AUDIT_NV12").is_some() {
        let mut dst = None;
        let (format, rows) = gpu::surface_format(ten_bit, yuv444);
        let mut desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h * rows,
            Format: format,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..desc
        };
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut dst))?;
            let dst = dst.context("create NVENC target")?;
            let conv =
                gpu::Converter::with_texture(&input, w, h, color, scale, rotation, Some(&dst))?;
            conv.render(&input, 0)?;
            if let Some(path) = env::var_os("PIULINK_AUDIT_BITSTREAM") {
                ensure!(
                    hdr || yuv444,
                    "PQ or 4:4:4 is required for the encoder audit"
                );
                let codec = env::var("PIULINK_AUDIT_CODEC")?.parse()?;
                let mut encoder = nvenc::Encoder::open(
                    &dst,
                    &nvenc::Settings {
                        codec,
                        width: w,
                        height: h,
                        numerator: 30,
                        denominator: 1,
                        kbps: 12_000,
                        refs: 1,
                        color: color.codec(),
                        options: Default::default(),
                    },
                )?;
                let (frame, keyframe, _) = encoder.encode(1, true)?;
                ensure!(keyframe, "HDR audit keyframe missing");
                fs::write(path, frame)?;
            }
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut readback = None;
            device.CreateTexture2D(&desc, None, Some(&mut readback))?;
            let readback = readback.context("create staging texture")?;
            let ctx = device.GetImmediateContext()?;
            ctx.CopyResource(&readback, &dst);
            let mut map = Default::default();
            ctx.Map(&readback, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let rows = if yuv444 { h * rows } else { h + h / 2 };
            let stride = w as usize
                * if ten_bit {
                    2
                } else if yuv444 {
                    4
                } else {
                    1
                };
            for row in 0..rows {
                let start = map
                    .pData
                    .cast::<u8>()
                    .add(row as usize * map.RowPitch as usize);
                pixels.extend_from_slice(std::slice::from_raw_parts(start, stride));
            }
            ctx.Unmap(&readback, 0);
        }
    } else {
        let converter = gpu::Converter::with_texture(&input, w, h, color, scale, rotation, None)?;
        converter.render(&input, 0)?;
        converter.read(&mut pixels)?;
    }
    if let Some(path) = env::var_os("PIULINK_REPLAY_PIXELS") {
        fs::write(path, &pixels)?;
    }
    let hash = pixels.iter().fold(0xcbf29ce484222325u64, |h, &v| {
        (h ^ u64::from(v)).wrapping_mul(0x100000001b3)
    });
    println!("{hash:016x}");
    Ok(())
}
