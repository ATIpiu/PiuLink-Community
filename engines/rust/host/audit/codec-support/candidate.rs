#[path = "../../src/codec_support.rs"]
mod codec_support;

fn main() {
    let args: Vec<i32> = std::env::args()
        .skip(1)
        .map(|s| s.parse().unwrap())
        .collect();
    let [hevc, av1] = args.as_slice() else {
        std::process::exit(2)
    };
    for mask in 0..16 {
        let caps = codec_support::CodecSupport {
            hevc: *hevc,
            av1: *av1,
            yuv444: [mask & 1 != 0, mask & 2 != 0, mask & 4 != 0],
            invalidate: mask & 8 != 0,
        };
        println!("{} {}", caps.max_hevc_luma(), caps.flags());
        let mut sdp = String::new();
        caps.describe(&mut sdp);
        print!("{sdp}--\n");
    }
}
