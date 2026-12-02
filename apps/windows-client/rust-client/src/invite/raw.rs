use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use hkdf::Hkdf;
use sha2::Sha256;
use std::{
    collections::HashMap,
    sync::atomic::{AtomicU32, AtomicU64, Ordering},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub(super) const MAGIC: u8 = 0x21;
pub(super) const PORTS: [u16; 4] = [47998, 47999, 48000, 48010];
const HEADER_LEN: usize = 20;
const MAX_PART: usize = 1100;
const MAX_PARTS: usize = 60;
const MAX_DATAGRAM: usize = 65_507;
const MAX_PENDING: usize = 256;
const TTL: Duration = Duration::from_secs(2);

pub(super) struct Sender {
    cipher: Aes256Gcm,
    nonce: [u8; 4],
    sequence: AtomicU64,
    message_id: AtomicU32,
}

pub(super) struct Receiver {
    cipher: Aes256Gcm,
    nonce: [u8; 4],
    reassembly: HashMap<(u16, u32), Pending>,
    replay: Replay,
}

pub(super) fn source(secret: &[u8; 32], lease: &str) -> (Sender, Receiver) {
    let key = Hkdf::<Sha256>::new(Some(lease.as_bytes()), secret);
    let (send, send_nonce) = direction(&key, b"piulink-raw-v1/source-to-host");
    let (receive, receive_nonce) = direction(&key, b"piulink-raw-v1/host-to-source");
    (
        Sender {
            cipher: send,
            nonce: send_nonce,
            sequence: 0.into(),
            message_id: 0.into(),
        },
        Receiver {
            cipher: receive,
            nonce: receive_nonce,
            reassembly: HashMap::new(),
            replay: Replay::new(),
        },
    )
}

fn direction(key: &Hkdf<Sha256>, tag: &[u8]) -> (Aes256Gcm, [u8; 4]) {
    let mut bytes = Zeroizing::new([0; 36]);
    key.expand(tag, bytes.as_mut())
        .expect("36 bytes is a valid HKDF output");
    (
        Aes256Gcm::new_from_slice(&bytes[..32]).expect("32 byte AES key"),
        bytes[32..].try_into().unwrap(),
    )
}

impl Sender {
    pub(super) fn encode(&self, port: u16, data: &[u8]) -> Option<Vec<Vec<u8>>> {
        if !PORTS.contains(&port) || data.len() > MAX_DATAGRAM {
            return None;
        }
        let count = data.len().div_ceil(MAX_PART).max(1);
        let message = self
            .message_id
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        (0..count)
            .map(|index| {
                let seq = self
                    .sequence
                    .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
                    .ok()?
                    + 1;
                let mut header = [0; HEADER_LEN];
                header[..2].copy_from_slice(&[MAGIC, 1]);
                header[2..4].copy_from_slice(&port.to_be_bytes());
                header[4..12].copy_from_slice(&seq.to_be_bytes());
                header[12..16].copy_from_slice(&message.to_be_bytes());
                header[16..18].copy_from_slice(&(index as u16).to_be_bytes());
                header[18..20].copy_from_slice(&(count as u16).to_be_bytes());
                let start = index * MAX_PART;
                let data = &data[start..data.len().min(start + MAX_PART)];
                let payload = self
                    .cipher
                    .encrypt(
                        Nonce::from_slice(&nonce(self.nonce, seq)),
                        Payload {
                            msg: data,
                            aad: &header,
                        },
                    )
                    .ok()?;
                let mut wire = Vec::with_capacity(HEADER_LEN + payload.len());
                wire.extend_from_slice(&header);
                wire.extend_from_slice(&payload);
                Some(wire)
            })
            .collect()
    }
}

impl Receiver {
    pub(super) fn decode(&mut self, wire: &[u8]) -> Option<(u16, Vec<u8>)> {
        if !(HEADER_LEN + 16..=HEADER_LEN + 16 + MAX_PART).contains(&wire.len())
            || wire[..2] != [MAGIC, 1]
        {
            return None;
        }
        let port = u16::from_be_bytes(wire[2..4].try_into().unwrap());
        let seq = u64::from_be_bytes(wire[4..12].try_into().unwrap());
        let id = u32::from_be_bytes(wire[12..16].try_into().unwrap());
        let index = u16::from_be_bytes(wire[16..18].try_into().unwrap()) as usize;
        let count = u16::from_be_bytes(wire[18..20].try_into().unwrap()) as usize;
        if !PORTS.contains(&port) || !(1..=MAX_PARTS).contains(&count) || index >= count {
            return None;
        }
        let data = self
            .cipher
            .decrypt(
                Nonce::from_slice(&nonce(self.nonce, seq)),
                Payload {
                    msg: &wire[HEADER_LEN..],
                    aad: &wire[..HEADER_LEN],
                },
            )
            .ok()?;
        if !self.replay.add(seq) {
            return None;
        }
        if count == 1 {
            return Some((port, data));
        }
        let message = (port, id);
        let now = Instant::now();
        if self.reassembly.len() >= MAX_PENDING && !self.reassembly.contains_key(&message) {
            self.reassembly
                .retain(|_, set| now.duration_since(set.started) < TTL);
            if self.reassembly.len() >= MAX_PENDING {
                return None;
            }
        }
        let set = self.reassembly.entry(message).or_insert_with(|| Pending {
            parts: vec![None; count],
            started: now,
            filled: 0,
        });
        if set.parts.len() != count || now.duration_since(set.started) >= TTL {
            self.reassembly.remove(&message);
            return None;
        }
        if set.parts[index].is_none() {
            set.parts[index] = Some(data);
            set.filled += 1;
        }
        if set.filled != count {
            return None;
        }
        let set = self.reassembly.remove(&message)?;
        let joined: Vec<u8> = set.parts.into_iter().flatten().flatten().collect();
        (joined.len() <= MAX_DATAGRAM).then_some((port, joined))
    }
}

struct Pending {
    started: Instant,
    filled: usize,
    parts: Vec<Option<Vec<u8>>>,
}

struct Replay {
    highest: u64,
    seen: [u64; 4096],
}

impl Replay {
    fn new() -> Self {
        Self {
            highest: 0,
            seen: [0; 4096],
        }
    }

    fn add(&mut self, seq: u64) -> bool {
        if seq == 0 || self.highest.saturating_sub(seq) >= self.seen.len() as u64 {
            return false;
        }
        let slot = seq as usize % self.seen.len();
        if self.seen[slot] == seq {
            return false;
        }
        self.seen[slot] = seq;
        self.highest = self.highest.max(seq);
        true
    }
}

fn nonce(prefix: [u8; 4], seq: u64) -> [u8; 12] {
    let mut nonce = [0; 12];
    nonce[..4].copy_from_slice(&prefix);
    nonce[4..].copy_from_slice(&seq.to_be_bytes());
    nonce
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protects_header_and_reassembles_out_of_order() {
        let key = [5; 32];
        let (send, _) = source(&key, "lease");
        let (cipher, nonce) = direction(
            &Hkdf::<Sha256>::new(Some(b"lease"), &key),
            b"piulink-raw-v1/source-to-host",
        );
        let mut peer = Receiver {
            cipher,
            nonce,
            reassembly: HashMap::new(),
            replay: Replay::new(),
        };
        let clear = vec![17; 5000];
        let frames = send.encode(48000, &clear).unwrap();
        let mut changed = frames[0].clone();
        changed[3] = changed[3].wrapping_sub(1);
        assert!(peer.decode(&changed).is_none());
        for frame in frames[1..].iter().rev() {
            assert!(peer.decode(frame).is_none());
        }
        assert_eq!(peer.decode(&frames[0]), Some((48000, clear)));
        assert!(peer.decode(&frames[0]).is_none());
    }
}
