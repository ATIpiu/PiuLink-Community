#[path = "../../src/pointer_packet.rs"]
mod pointer_packet;
#[path = "../../src/input_policy.rs"]
mod policy;

fn main() {
    let mut args = std::env::args().skip(1);
    let flags = args.next().unwrap().into_bytes();
    let settings = policy::Settings {
        keyboard: flags[0] == b'1',
        mouse: flags[1] == b'1',
        high_resolution_scrolling: flags[2] == b'1',
    };
    let mut input = policy::Policy::new(settings);
    for (index, magic) in [3, 0x17, 7, 5, 8, pointer_packet::TOUCH, pointer_packet::PEN]
        .into_iter()
        .enumerate()
    {
        if input.allows(magic) {
            println!("g{index}");
        }
    }
    for action in args {
        if action == "r" {
            input = policy::Policy::new(settings);
            continue;
        }
        let (axis, amount) = action.split_at(1);
        if let Some(delta) = input.wheel_distance(axis == "h", amount.parse().unwrap()) {
            println!("{axis}{delta}");
        }
    }
}
