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
/// Native IPv6 peers are aggregated to their `/64` prefix so addresses within
/// the same `/64` subnet share one per-peer connection budget.
fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                IpAddr::V4(v4)
            } else {
                let s = v6.segments();
                IpAddr::V6(std::net::Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
            }
        }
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

    #[test]
    fn aggregates_ipv6_peers_by_64_prefix() {
        let limiter = PeerLimiter::new(2);
        let addr1: IpAddr = "2001:db8:1:2::1".parse().unwrap();
        let addr2: IpAddr = "2001:db8:1:2:abcd:ef01:2345:6789".parse().unwrap();
        let addr3: IpAddr = "2001:db8:1:2::ffff".parse().unwrap();
        let other_subnet: IpAddr = "2001:db8:1:3::1".parse().unwrap();

        let s1 = limiter.try_acquire(addr1).expect("first slot in /64");
        let s2 = limiter.try_acquire(addr2).expect("second slot in /64");
        assert!(
            limiter.try_acquire(addr3).is_none(),
            "third address in the same /64 must share the budget"
        );
        assert_eq!(limiter.active(addr1), 2);
        assert_eq!(limiter.active(addr3), 2);

        let other = limiter
            .try_acquire(other_subnet)
            .expect("different /64 keeps its own budget");
        drop(s1);
        assert!(limiter.try_acquire(addr3).is_some());
        drop((s2, other));
    }
}
