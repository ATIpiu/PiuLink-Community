#[path = "../../src/upnp_policy.rs"]
mod policy;

use policy::{Control, Entry, Mapping, Outcome};
use std::net::{Ipv4Addr, SocketAddrV4};

struct Gateway {
    mode: String,
    lease_error: u16,
    static_error: u16,
}

impl Control for Gateway {
    fn lookup(&self, mapping: Mapping) -> Result<Option<Entry>, ()> {
        println!("lookup");
        let local = Ipv4Addr::new(192, 0, 2, 2);
        match self.mode.as_str() {
            "missing" => Ok(None),
            "unknown" | "unauthorized" => Err(()),
            mode => Ok(Some(Entry {
                destination: SocketAddrV4::new(
                    if mode == "foreign" {
                        Ipv4Addr::new(192, 0, 2, 3)
                    } else {
                        local
                    },
                    mapping.port,
                ),
                description: mapping.description.to_owned(),
                enabled: true,
                duration: if mode == "static" { 0 } else { 3550 },
            })),
        }
    }

    fn add(&self, mapping: Mapping, _: Ipv4Addr, lease: u32) -> bool {
        println!(
            "add {} {} {} {lease}",
            mapping.protocol, mapping.port, mapping.port
        );
        (if lease == 0 {
            self.static_error
        } else {
            self.lease_error
        }) == 0
    }

    fn remove(&self, _: Mapping) -> bool {
        panic!("a conflict must not delete an unrelated port")
    }
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let gateway = Gateway {
        mode: args[1].clone(),
        lease_error: args[2].parse().unwrap(),
        static_error: args[3].parse().unwrap(),
    };
    let mapping = policy::mappings(47989)
        .into_iter()
        .find(|mapping| mapping.port.to_string() == args[5])
        .unwrap();
    assert_eq!(mapping.protocol, args[4]);
    assert_eq!(mapping.description, args[6]);
    let ready =
        policy::update(&gateway, mapping, Ipv4Addr::new(192, 0, 2, 2)) != Outcome::Unavailable;
    println!("ready={}", u8::from(ready));
}
