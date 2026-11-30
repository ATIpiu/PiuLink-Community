mod client_opus_sdp;

use client_opus_sdp::{pl_client_opus_sdp, OpusConfiguration};
use std::ffi::CString;

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [channels, payload] = &args[..] else {
        std::process::exit(1);
    };
    let payload = CString::new(payload.replace('|', "\n")).unwrap();
    let mut normal = OpusConfiguration {
        sample_rate: 0,
        channel_count: 0,
        streams: 0,
        coupled_streams: 0,
        samples_per_frame: 0,
        mapping: [0; 8],
    };
    let mut high = normal;
    let mut high_supported = false;
    let result = unsafe {
        pl_client_opus_sdp(
            payload.as_ptr(),
            channels.parse().unwrap(),
            &mut normal,
            &mut high,
            &mut high_supported,
        )
    };
    println!("{result} {}", u8::from(high_supported));
    for config in [normal, high] {
        print!(
            "{} {} {} {} {}",
            config.sample_rate,
            config.channel_count,
            config.streams,
            config.coupled_streams,
            config.samples_per_frame
        );
        for channel in config.mapping {
            print!(" {channel}");
        }
        println!();
    }
}
