#[path = "../../../integration/sunshine/announce.rs"]
mod announce;
#[path = "../../src/stream_budget.rs"]
mod stream_budget;

fn main() {
    let mut args = std::env::args().skip(1);
    let custom = stream_budget::AudioLayout::custom(&args.next().unwrap());
    let row = args.next().unwrap().parse().unwrap();
    let mut description = String::new();
    stream_budget::AudioLayout::describe_all(custom, &mut description);
    println!("{}", description.lines().nth(row).unwrap());
}
