#[path = "../../src/video_fec.rs"]
mod video_fec;
use video_fec::FrameLayout;

fn main() {
    let args: Vec<usize> = std::env::args()
        .skip(1)
        .map(|s| s.parse().unwrap())
        .collect();
    if args.len() < 5 {
        std::process::exit(2);
    }
    for &count in &args[4..] {
        let l = FrameLayout::new(count, args[1] as u32).unwrap();
        print!("{count}");
        let mut left = count;
        for _ in 0..l.blocks {
            let sources = left.min(l.source_per_block);
            let (parity, percent) = l.repair(sources as u32, args[2] as u32);
            print!(" {sources}/{parity}/{percent}");
            left -= sources;
        }
        println!();
    }
}
