#[path = "../../../src/reference_frames.rs"]
mod reference_frames;

fn main() {
    let args: Vec<u64> = std::env::args()
        .skip(1)
        .map(|s| s.parse().unwrap())
        .collect();
    let [first, last, encoded, dpb, fail] = args[..] else {
        std::process::exit(2)
    };
    let mut previous = (0, 0);
    let mut pending = false;
    for attempt in 0..3 {
        let mut calls = Vec::new();
        let result = reference_frames::invalidate_references(
            first,
            last,
            encoded,
            dpb as u32,
            &mut previous,
            |i| {
                calls.push(i);
                attempt != 0 || i != fail
            },
        );
        pending |= result.unwrap_or(false);
        println!(
            "{} {} {} {} {:?}",
            result.is_some() as u8,
            previous.0,
            previous.1,
            pending as u8,
            calls
        );
        pending = false;
    }
}
