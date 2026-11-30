#[path = "../../../integration/wire/fec.rs"]
mod fec;
#[path = "../../../integration/wire/video_sender.rs"]
mod video_sender;
use video_sender::{pl_pacing_due, pl_pacing_end, pl_pacing_init, Pacing};
fn main() {
    let args: Vec<usize> = std::env::args()
        .skip(1)
        .map(|s| s.parse().unwrap())
        .collect();
    let mut pacing = Pacing::default();
    if !pl_pacing_init(&mut pacing, args[0]) {
        println!("invalid");
        return;
    }
    for &count in &args[1..] {
        let mut first = 0;
        for end in 1..=count {
            let mut due = -1;
            if pl_pacing_due(&mut pacing, (end - first) as u32, end == count, &mut due) {
                println!("{} {}", end - first, due);
                first = end;
            }
        }
        println!("end {}", pl_pacing_end(&pacing));
    }
}
