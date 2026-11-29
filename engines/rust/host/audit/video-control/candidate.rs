#[path = "../../src/video_control.rs"]
mod video_control;
use video_control::VideoRequest;

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [kind, first, last, bytes] = args.as_slice() else {
        std::process::exit(2)
    };
    let kind: u16 = kind.parse().unwrap();
    let bytes: usize = bytes.parse().unwrap();
    if bytes > 24 || (kind == 0x0301 && bytes < 16) {
        std::process::exit(2);
    }
    let mut payload = [0u8; 24];
    payload[..8].copy_from_slice(&first.parse::<i64>().unwrap().to_le_bytes());
    payload[8..16].copy_from_slice(&last.parse::<i64>().unwrap().to_le_bytes());
    match VideoRequest::decode(kind, &payload[..bytes]) {
        Some(VideoRequest::Keyframe) => println!("idr"),
        Some(VideoRequest::Invalidate { first, last }) => println!("invalidate {first} {last}"),
        Some(VideoRequest::Extension { .. }) | None => {}
    }
}
