use std::net::{Ipv4Addr, SocketAddrV4};

pub const LEASE_SECONDS: u32 = 3600;
pub const REFRESH_SECONDS: u64 = 120;

#[derive(Clone, Copy, Debug)]
pub struct Mapping {
    pub port: u16,
    pub protocol: &'static str,
    pub description: &'static str,
}

pub fn mappings(base: u16) -> [Mapping; 6] {
    [
        (21, "TCP", "Sunshine - RTSP"),
        (9, "UDP", "Sunshine - Video"),
        (11, "UDP", "Sunshine - Audio"),
        (10, "UDP", "Sunshine - Control"),
        (0, "TCP", "Sunshine - Client HTTP"),
        (-5, "TCP", "Sunshine - Client HTTPS"),
    ]
    .map(|(offset, protocol, description)| Mapping {
        port: base
            .checked_add_signed(offset)
            .expect("validated listener port"),
        protocol,
        description,
    })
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
