use std::net::{Ipv4Addr, SocketAddrV4};

pub const LEASE_SECONDS: u32 = 3600;
pub const REFRESH_SECONDS: u64 = 120;
pub const DEFAULT_COMPANION_PORT: u16 = 48011;
pub const MAPPING_COUNT: usize = 8;

#[derive(Clone, Copy, Debug)]
pub struct Mapping {
    pub port: u16,
    pub protocol: &'static str,
    pub description: &'static str,
}

pub fn companion_port() -> u16 {
    std::env::var("PIULINK_COMPANION_PORT")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|&p| p > 0)
        .unwrap_or(DEFAULT_COMPANION_PORT)
}

pub fn mappings(base: u16) -> [Mapping; MAPPING_COUNT] {
    let companion = companion_port();
    [
        Mapping {
            port: base.checked_add_signed(21).expect("validated listener port"),
            protocol: "TCP",
            description: "PiuLink - RTSP",
        },
        Mapping {
            port: base.checked_add_signed(21).expect("validated listener port"),
            protocol: "UDP",
            description: "PiuLink - Mic / Aux",
        },
        Mapping {
            port: base.checked_add_signed(9).expect("validated listener port"),
            protocol: "UDP",
            description: "PiuLink - Video",
        },
        Mapping {
            port: base.checked_add_signed(11).expect("validated listener port"),
            protocol: "UDP",
            description: "PiuLink - Audio",
        },
        Mapping {
            port: base.checked_add_signed(10).expect("validated listener port"),
            protocol: "UDP",
            description: "PiuLink - Control",
        },
        Mapping {
            port: base,
            protocol: "TCP",
            description: "PiuLink - Client HTTP",
        },
        Mapping {
            port: base.checked_add_signed(-5).expect("validated listener port"),
            protocol: "TCP",
            description: "PiuLink - Client HTTPS",
        },
        Mapping {
            port: companion,
            protocol: "TCP",
            description: "PiuLink - Companion",
        },
    ]
}

pub fn refresh_pinholes(
    status: Option<(bool, bool)>,
    mappings: &[Mapping],
    mut should_stop: impl FnMut() -> bool,
    mut add: impl FnMut(Mapping, u32) -> bool,
) -> usize {
    if status != Some((true, true)) {
        return 0;
    }
    // AddPinhole renews the same tuple. Using an old UniqueID for UpdatePinhole
    // or DeletePinhole could target an unrelated rule after a gateway restart.
    let mut active = 0;
    for &mapping in mappings {
        if should_stop() {
            break;
        }
        active += usize::from(add(mapping, LEASE_SECONDS));
    }
    active
}

#[derive(Debug)]
pub struct Entry {
    pub destination: SocketAddrV4,
    pub description: String,
    pub enabled: bool,
    pub duration: u32,
}

pub trait Control {
    fn lookup(&self, mapping: Mapping) -> Result<Option<Entry>, ()>;
    fn add(&self, mapping: Mapping, destination: Ipv4Addr, duration: u32) -> bool;
    fn remove(&self, mapping: Mapping) -> bool;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Existing,
    Written,
    Unavailable,
}

pub fn update(control: &impl Control, mapping: Mapping, destination: Ipv4Addr) -> Outcome {
    match control.lookup(mapping) {
        Ok(None) => {}
        Ok(Some(entry)) if entry.destination == SocketAddrV4::new(destination, mapping.port) => {
            // Preserve static and pre-existing mappings belonging to another application.
            if entry.duration == 0 || entry.description != mapping.description {
                return if entry.enabled {
                    Outcome::Existing
                } else {
                    Outcome::Unavailable
                };
            }
        }
        // A foreign or unreadable entry must not be overwritten by opting in to UPnP.
        _ => return Outcome::Unavailable,
    }

    if control.add(mapping, destination, LEASE_SECONDS) || control.add(mapping, destination, 0) {
        Outcome::Written
    } else {
        Outcome::Unavailable
    }
}

pub fn release(control: &impl Control, mapping: Mapping, destination: Ipv4Addr) -> bool {
    match control.lookup(mapping) {
        Ok(None) => true,
        Ok(Some(entry)) => {
            if entry.destination == SocketAddrV4::new(destination, mapping.port)
                && entry.description == mapping.description
            {
                control.remove(mapping)
            } else {
                true
            }
        }
        Err(()) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p1_3_mappings_include_companion_tcp_48011_and_udp_base_plus_21() {
        let list = mappings(48989);
        assert_eq!(list.len(), MAPPING_COUNT);
        assert!(list.iter().any(|m| m.protocol == "TCP" && m.port == 49010));
        assert!(list.iter().any(|m| m.protocol == "UDP" && m.port == 49010));
        assert!(list.iter().any(|m| m.protocol == "UDP" && m.port == 48998));
        assert!(list.iter().any(|m| m.protocol == "UDP" && m.port == 48999));
        assert!(list.iter().any(|m| m.protocol == "UDP" && m.port == 49000));
        assert!(list.iter().any(|m| m.protocol == "TCP" && m.port == 48989));
        assert!(list.iter().any(|m| m.protocol == "TCP" && m.port == 48984));
        assert!(list.iter().any(|m| m.protocol == "TCP" && m.port == companion_port()));
    }
}
