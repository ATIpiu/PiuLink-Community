#[path = "../../src/display_remap.rs"]
mod display_remap;

use display_remap::{RefreshRate, Remapping};

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let [auto_res, auto_fps, sops, width, height, fps, json] = args.as_slice() else {
        panic!("expected automatic options, SOPS, mode, and remapping JSON");
    };
    let (auto_res, auto_fps, sops) = (auto_res == "1", auto_fps == "1", sops == "1");
    let mode = format!("{width}x{height}x{fps}");
    let result = Remapping::read(json, auto_res, auto_fps)
        .and_then(|rules| {
            rules
                .map(|v| v.resolve_launch(Some(&mode), sops))
                .transpose()
        })
        .map(Option::flatten);
    let Ok(change) = result else {
        println!("error");
        return;
    };
    let change = change.unwrap_or_default();
    if let Some([w, h]) = change
        .resolution
        .or_else(|| (auto_res && sops).then(|| [width.parse().unwrap(), height.parse().unwrap()]))
    {
        print!("{w}x{h}");
    } else {
        print!("-");
    }
    if let Some(rate) = change.refresh_rate.or_else(|| {
        auto_fps.then(|| RefreshRate {
            numerator: fps.parse().unwrap(),
            denominator: 1,
        })
    }) {
        println!(" {}/{}", rate.numerator, rate.denominator);
    } else {
        println!(" -");
    }
}
