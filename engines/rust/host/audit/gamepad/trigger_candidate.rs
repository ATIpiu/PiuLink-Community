fn decode(hex: &str) -> [u8; 10] {
    std::array::from_fn(|index| u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).unwrap())
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let index = args[1].parse().unwrap();
    let feedback = match args[0].as_str() {
        "rumble" => Feedback::RumbleTriggers {
            index,
            left: args[2].parse().unwrap(),
            right: args[3].parse().unwrap(),
        },
        "adaptive" => Feedback::AdaptiveTriggers {
            index,
            event_flags: args[2].parse().unwrap(),
            type_left: args[3].parse().unwrap(),
            type_right: args[4].parse().unwrap(),
            left: decode(&args[5]),
            right: decode(&args[6]),
        },
        _ => panic!("unexpected feedback type"),
    };
    let (kind, bytes, length) = feedback.payload();
    let header = kind
        .to_le_bytes()
        .into_iter()
        .chain((length as u16).to_le_bytes());
    for byte in header.chain(bytes[..length].iter().copied()) {
        print!("{byte:02x}");
    }
    println!();
}
