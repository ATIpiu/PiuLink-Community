#[path = "../../../integration/sunshine/announce.rs"]
mod announce;
#[path = "../../src/stream_budget.rs"]
mod stream_budget;

fn main() {
    let mut args = std::env::args().skip(1);
    let bytes = std::fs::read(args.next().unwrap()).unwrap();
    let header = args.next().unwrap();
    if let Some(offer) = announce::parse(&bytes) {
        let host = (header != "absent").then_some(header.as_str());
        let budget = stream_budget::StreamBudget::from_offer(&offer, host, None).unwrap();
        println!("{} {} {} {}", budget.video_kbps, budget.audio_bps, offer.refresh, offer.fec_min);
    } else {
        println!("invalid");
    }
}
