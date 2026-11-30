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
fn main() -> Result<()> {
    let a: Vec<_> = env::args().skip(1).collect();
    let [path, sw, sh, w, h, csc, scale, rotation] = a.as_slice() else {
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
    let mut nv12 = vec![];
    if env::var_os("PIULINK_AUDIT_NV12").is_some() {
        let mut dst = None;
        let mut desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..desc
        };
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut dst))?;
            let dst = dst.context("create NVENC target")?;
            let conv =
                gpu::Converter::with_texture(&input, w, h, csc, scale, rotation, Some(&dst))?;
            conv.render(&input, 0)?;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut readback = None;
            device.CreateTexture2D(&desc, None, Some(&mut readback))?;
            let readback = readback.context("create NV12 staging texture")?;
            let ctx = device.GetImmediateContext()?;
            ctx.CopyResource(&readback, &dst);
            let mut map = Default::default();
            ctx.Map(&readback, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            for row in 0..(h + h / 2) {
                let start = map
                    .pData
                    .cast::<u8>()
                    .add(row as usize * map.RowPitch as usize);
                nv12.extend_from_slice(std::slice::from_raw_parts(start, w as usize));
            }
            ctx.Unmap(&readback, 0);
        }
    } else {
        gpu::Converter::new(&input, w, h, csc, scale, rotation)?.write(&input, 0, &mut nv12)?;
    }
    if let Some(path) = env::var_os("PIULINK_REPLAY_PIXELS") {
        fs::write(path, &nv12)?;
    }
    let hash = nv12.iter().fold(0xcbf29ce484222325u64, |h, &v| {
        (h ^ u64::from(v)).wrapping_mul(0x100000001b3)
    });
    println!("{hash:016x}");
    Ok(())
}
