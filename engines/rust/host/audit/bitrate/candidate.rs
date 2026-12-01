#[path = "../../src/video_control.rs"]
mod video_control;
use video_control::{extension, Extension, RateRequest, VideoRequest};
fn main() {
    let args: Vec<u32> = std::env::args().skip(1).map(|s| s.parse().unwrap()).collect();
    let [protocol, op, value, length] = args[..] else { std::process::exit(2) };
    let mut bytes = [0; 12];
    bytes[..4].copy_from_slice(&op.to_le_bytes());
    bytes[4..8].copy_from_slice(&value.to_le_bytes());
    if protocol == 13 {
        if let Some(VideoRequest::Extension { operation, value }) =
            VideoRequest::decode(0x55a0, &bytes[..length as usize])
        {
            match extension(operation, value) {
                Some(Extension::Reply(result)) => println!("ack {operation} {result}"),
                Some(Extension::Capabilities) => println!("ack 0 5"),
                Some(Extension::CurrentBitrate) => println!("query {operation}"),
                Some(Extension::Change(RateRequest::Manual(target))) => println!("request {target}"),
                Some(Extension::Change(RateRequest::Adaptive(on))) => println!("adaptive {}", u8::from(on)),
                None => {}
            }
        }
    }
}
