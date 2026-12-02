use piulink_direct_wire::{channel, Received, Role};
use std::{
    env,
    io::{self, BufRead},
    time::Instant,
};

const KEY: [u8; 32] = *b"0123456789abcdef0123456789abcdef";
const LEASE: &str = "rust-go-raw-v1-fixture";
const PORTS: [u16; 2] = [47998, 48000];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let operation = args.next().ok_or("missing fixture operation")?;
    let role = match args.next().as_deref() {
        Some("source") => Role::Source,
        Some("host") => Role::Host,
        _ => return Err("invalid fixture role".into()),
    };
    let (sender, mut receiver) = channel(&KEY, LEASE, role, PORTS);
    for line in io::stdin().lock().lines() {
        let line = line?;
        match operation.as_str() {
            "encode" => {
                let (port, data) = line.split_once(':').ok_or("invalid fixture payload")?;
                for packet in sender.seal(port.parse()?, &hex::decode(data)?)? {
                    println!("{}", hex::encode(packet));
                }
            }
            "decode" => match receiver.open(&hex::decode(line)?, Instant::now()) {
                Ok(Received::Pending) => println!("pending"),
                Ok(Received::Datagram { port, payload }) => {
                    println!("{port}:{}", hex::encode(payload))
                }
                Err(_) => println!("reject"),
            },
            _ => return Err("invalid fixture operation".into()),
        }
    }
    Ok(())
}
