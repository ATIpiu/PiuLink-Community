#[path = "../../src/upnp_policy.rs"]
mod policy;

use std::cell::Cell;

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let scenario = args[1].as_str();
    let cutoff = args[2].parse::<u32>().unwrap();
    let failures = args[3].parse::<u32>().unwrap();
    let base = args[4].parse().unwrap();
    println!("discover 2000 1 2");
    if matches!(scenario, "discovery-error" | "no-device") {
        return;
    }
    println!("identify");
    if matches!(scenario, "not-igd" | "no-service") {
        return;
    }
    println!("firewall-status");
    let status = match scenario {
        "status-error" => None,
        "blocked" => Some((true, false)),
        "disabled-but-allowed" => Some((false, true)),
        _ => Some((true, true)),
    };
    let writes = Cell::new(0);
    let _ = policy::refresh_pinholes(
        status,
        &policy::mappings(base),
        || writes.get() >= cutoff,
        |mapping, duration| {
            let index = writes.get();
            writes.set(index + 1);
            let result = if failures & (1 << index) != 0 { 606 } else { 0 };
            println!(
                "add * 0 2001:db8::5 {} {} {duration} {result}",
                mapping.port, mapping.protocol
            );
            result == 0
        },
    );
}
