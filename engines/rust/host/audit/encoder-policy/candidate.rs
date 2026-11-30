#[path = "../../src/codec_support.rs"]
mod codec_support;
#[path = "../../src/encoder_policy.rs"]
mod encoder_policy;

use encoder_policy::{Backend, Probe};

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let input = args[4].as_bytes();
    let selected = encoder_policy::select(
        Some(&args[1]),
        args[2].parse().unwrap(),
        args[3].parse().unwrap(),
        |backend| {
            let index = Backend::ORDER.iter().position(|&item| item == backend).unwrap() * 3;
            Probe {
                avc: input[index] == b'1',
                hevc: i32::from(input[index + 1] - b'0'),
                av1: i32::from(input[index + 2] - b'0'),
                ..Probe::default()
            }
        },
    );
    match selected {
        Some(selected) => println!(
            "{} {} {}",
            selected.backend.name(),
            selected.support.hevc,
            selected.support.av1
        ),
        None => println!("unavailable"),
    }
}
