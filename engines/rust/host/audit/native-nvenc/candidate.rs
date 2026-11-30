use anyhow::{ensure, Context, Result};
use windows::Win32::Graphics::{
    Direct3D::D3D_DRIVER_TYPE_HARDWARE, Direct3D11::*, Dxgi::Common::*,
};
#[path = "../../src/colorspace.rs"]
mod colorspace;
mod nvenc {
    include!("../../src/dxgi_sdr/nvenc.rs");
    // The test can change the saved descriptor sent to the real driver without
    // introducing a fault switch or test protocol into the installed Host.
    pub fn apply(enc: &mut Encoder, target: u32, fault: bool) -> (bool, u32, u32) {
        let saved = enc.init.encodeWidth;
        if fault {
            enc.init.encodeWidth = u32::MAX;
        }
        let accepted = enc.set_rate(RateChange::Manual(target));
        enc.init.encodeWidth = saved;
        (
            accepted,
            enc.config.rcParams.averageBitRate,
            enc.config.rcParams.vbvBufferSize,
        )
    }
}
// Feed actual encoded sizes, frame types and QP back to the production controller.
// This uses an offscreen texture and never opens a desktop or network session.
fn trace(enc: &mut nvenc::Encoder, texture: &ID3D11Texture2D, pixels: &mut [u8]) -> Result<()> {
    use piulink_stream_rate::RateChange;
    let context = unsafe { texture.GetDevice()?.GetImmediateContext()? };
    let mut random = 1u32;
    for frame in 0..1080 {
        let cmd = match frame {
            0 | 411 => "enable",
            400 | 1060 => "disable",
            412 => "manual",
            _ => "-",
        };
        let change = match cmd {
            "enable" => Some(RateChange::Enable),
            "disable" => Some(RateChange::Disable),
            "manual" => Some(RateChange::Manual(10000)),
            _ => None,
        };
        if let Some(change) = change {
            ensure!(
                enc.set_rate(change),
                "driver declined trace command at {frame}"
            );
        }
        if (920..1060).contains(&frame) {
            for sample in pixels.iter_mut() {
                random ^= random << 13;
                random ^= random >> 17;
                random ^= random << 5;
                *sample = random as u8;
            }
            unsafe { context.UpdateSubresource(texture, 0, None, pixels.as_ptr().cast(), 320, 0) };
        }
        let (au, idr, qp) = enc.encode(frame, frame == 0 || frame == 180)?;
        let target = enc.observe(au.len(), qp, idr).unwrap_or(0);
        println!(
            "{frame} {cmd} {} {qp} {} {target} {}",
            au.len(),
            u8::from(idr),
            enc.target_kbps()
        );
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [codec, initial, target, fail] = args.as_slice() else {
        anyhow::bail!("expected codec, initial rate, target and failure flag")
    };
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
        )?;
    }
    let device = device.context("create hardware QA device")?;
    let mut texture = None;
    let mut pixels = vec![128u8; 320 * 240 * 3 / 2];
    for y in 0..240 {
        for x in 0..320 {
            pixels[y * 320 + x] = 16 + ((x + y) % 220) as u8;
        }
    }
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: pixels.as_ptr().cast(),
        SysMemPitch: 320,
        SysMemSlicePitch: 0,
    };
    unsafe {
        device.CreateTexture2D(
            &D3D11_TEXTURE2D_DESC {
                Width: 320,
                Height: 240,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                ..Default::default()
            },
            Some(&data),
            Some(&mut texture),
        )?;
    }
    let settings = nvenc::Settings {
        codec: codec.parse()?,
        width: 320,
        height: 240,
        numerator: 60,
        denominator: 1,
        kbps: initial.parse()?,
        refs: 1,
        color: colorspace::Colorspace::from_client(2, 0, false).codec(),
    };
    let texture = texture.context("NV12 QA texture")?;
    let mut enc = nvenc::Encoder::open(&texture, &settings)?;
    if target == "trace" {
        return trace(&mut enc, &texture, &mut pixels);
    }
    ensure!(enc.encode(0, true)?.1, "missing opening IDR");
    for (frame, (kbps, reject)) in [(target.parse()?, fail == "1"), (6000, false)]
        .into_iter()
        .enumerate()
    {
        let (ok, bps, vbv) = nvenc::apply(&mut enc, kbps, reject);
        let (au, idr, _) = enc.encode(frame as u64 + 1, false)?;
        ensure!(!au.is_empty(), "missing picture after rate request");
        println!("{} {} {} {}", u8::from(ok), bps, vbv, u8::from(ok && idr));
    }
    Ok(())
}
