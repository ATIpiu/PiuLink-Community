#[path = "../../src/display_hdr_policy.rs"]
mod display_hdr_policy;
#[path = "../../src/display_preparation.rs"]
mod display_preparation;
#[path = "../../src/display_remap.rs"]
mod display_remap;

use display_preparation::Preparation;

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let [prep, resolution, refresh, hdr, sops, request_hdr, width, height, fps, manual_resolution, manual_refresh, json] =
        args.as_slice()
    else {
        panic!("expected display options, launch request, manual settings, and remapping JSON");
    };
    let preparation = match Preparation::read(Some(prep)) {
        Some(Preparation::Verify) => 0,
        Some(Preparation::Active) => 1,
        Some(Preparation::Primary) => 2,
        Some(Preparation::Only) => 3,
        None => {
            println!("disabled");
            return;
        }
    };
    let mode = format!("{width}x{height}x{fps}");
    let result = display_remap::ModeOptions::read(
        Some(resolution),
        manual_resolution.clone(),
        Some(refresh),
        manual_refresh.clone(),
        Some(json),
    )
    .and_then(|options| options.resolve_launch(Some(&mode), sops == "1"));
    let Ok(change) = result else {
        println!("error");
        return;
    };
    let change = change.unwrap_or_default();
    let hdr = display_hdr_policy::DisplayHdrPolicy::read(Some(prep), Some(hdr))
        .requested(Some(request_hdr), false);
    let hdr = match hdr {
        Some(true) => '1',
        Some(false) => '0',
        None => '-',
    };
    print!("{preparation} {hdr} ");
    if let Some([w, h]) = change.resolution {
        print!("{w}x{h}");
    } else {
        print!("-");
    }
    if let Some(rate) = change.refresh_rate {
        println!(" {}/{}", rate.numerator, rate.denominator);
    } else {
        println!(" -");
    }
}
