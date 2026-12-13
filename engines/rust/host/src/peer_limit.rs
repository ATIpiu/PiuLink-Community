//! Per-peer concurrent connection limit shared by the Windows and macOS hosts.
//!
//! The listeners also enforce a global connection cap. Without a per-peer limit,
//! one unauthenticated LAN peer holding half-open sockets could consume every
//! global slot and lock out discovery, pairing and already-paired clients.

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex},
};

type Counts = Arc<Mutex<HashMap<IpAddr, usize>>>;

#[derive(Clone)]
pub(crate) struct PeerLimiter {
    limit: usize,
    active: Counts,
}

/// Holds one connection slot for a peer until dropped.
pub(crate) struct PeerSlot {
    ip: IpAddr,
    active: Counts,
}

impl PeerLimiter {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            limit: limit.max(1),
            active: Arc::default(),
        }
    }

    pub(crate) fn try_acquire(&self, ip: IpAddr) -> Option<PeerSlot> {
        let ip = canonical(ip);
        let mut active = self.active.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let count = active.entry(ip).or_insert(0);
        if *count >= self.limit {
            return None;
        }
        *count += 1;
        Some(PeerSlot {
            ip,
            active: self.active.clone(),
        })
    }

    #[cfg(test)]
    fn active(&self, ip: IpAddr) -> usize {
        self.active
            .lock()
            .unwrap()
            .get(&canonical(ip))
            .copied()
            .unwrap_or(0)
    }
}

impl Drop for PeerSlot {
    fn drop(&mut self) {
        let mut active = self.active.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(count) = active.get_mut(&self.ip) {
            *count -= 1;
            if *count == 0 {
                active.remove(&self.ip);
            }
        }
    }
}

/// Dual-stack sockets report IPv4 peers as IPv4-mapped IPv6 addresses.
fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        IpAddr::V4(_) => ip,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_one_peer_without_affecting_others_and_releases_on_drop() {
        let limiter = PeerLimiter::new(3);
        let attacker: IpAddr = "192.0.2.10".parse().unwrap();
        let other: IpAddr = "192.0.2.11".parse().unwrap();
        let slots: Vec<_> = (0..3).map(|_| limiter.try_acquire(attacker).unwrap()).collect();
        assert!(limiter.try_acquire(attacker).is_none());
        // The same peer over a dual-stack socket shares the IPv4 budget.
        assert!(limiter.try_acquire("::ffff:192.0.2.10".parse().unwrap()).is_none());
        let other_slot = limiter.try_acquire(other).expect("other peers keep their own budget");
        let loopback = limiter.try_acquire("127.0.0.1".parse().unwrap());
        assert!(loopback.is_some());
        assert_eq!(limiter.active(attacker), 3);
        drop(slots);
        assert_eq!(limiter.active(attacker), 0);
        assert!(limiter.active.lock().unwrap().get(&attacker).is_none());
        assert!(limiter.try_acquire(attacker).is_some());
        drop(other_slot);
        assert_eq!(limiter.active(other), 0);
    }

    #[test]
    fn concurrent_acquire_never_exceeds_the_limit() {
        let limiter = PeerLimiter::new(4);
        let peer: IpAddr = "2001:db8::1".parse().unwrap();
        let held = Arc::new(Mutex::new(Vec::new()));
        let threads: Vec<_> = (0..16)
            .map(|_| {
                let limiter = limiter.clone();
                let held = held.clone();
                std::thread::spawn(move || {
                    if let Some(slot) = limiter.try_acquire(peer) {
                        held.lock().unwrap().push(slot);
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(held.lock().unwrap().len(), 4);
        assert_eq!(limiter.active(peer), 4);
        held.lock().unwrap().clear();
        assert_eq!(limiter.active(peer), 0);
    }
}
