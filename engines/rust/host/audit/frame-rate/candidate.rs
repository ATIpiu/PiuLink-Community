#[path = "../../src/frame_rate.rs"]
mod frame_rate;
fn main() {
    let mut args = std::env::args().skip(1).map(|s| s.parse::<u32>().unwrap());
    println!("{}", frame_rate::FrameRate::negotiated(args.next().unwrap(), args.next().unwrap()));
}
