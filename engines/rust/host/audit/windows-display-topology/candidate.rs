mod display_preparation;
use display_preparation::{prepare, Preparation};

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let [mode, requested, primary, topology] = args.as_slice() else {
        panic!("expected preparation, target, primary devices and topology");
    };
    let key = match mode.as_str() {
        "verify" => "verify_only",
        "active" => "ensure_active",
        "primary" => "ensure_primary",
        "only" => "ensure_only_display",
        _ => panic!("unknown test preparation"),
    };
    let mode = Preparation::read(Some(key)).unwrap();
    let defaults = primary.split(',').collect();
    let requested = (!requested.is_empty()).then_some(requested.as_str());
    let topology = topology.split('/').map(|group| group.split(',').collect()).collect();
    let (topology, target, additional) = prepare(mode, requested.as_ref(), &defaults, topology).unwrap();
    print!("{target}|{}", additional.into_iter().collect::<Vec<_>>().join(","));
    for group in topology {
        print!("|{}", group.join(","));
    }
    println!();
}
