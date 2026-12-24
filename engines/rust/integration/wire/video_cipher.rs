use aes_gcm::{
    aead::{AeadInPlace, KeyInit},
    Aes128Gcm, Nonce, Tag,
};
use std::{ptr, slice};

#[allow(dead_code)]
pub(crate) fn hint_is_stale(hinted: u32, current: u32) -> bool {
    hinted != 0 && hinted != current && hinted.wrapping_sub(current) > u32::MAX / 2
}

/// Per-session 64-bit sliding replay window for authenticated packets.
/// Must ONLY be updated after AEAD authentication succeeds.
#[derive(Clone, Copy, Debug, Default)]
pub struct PlReplayWindow {
    initialized: bool,
    newest: u64,
    seen: u64,
}

impl PlReplayWindow {
    pub const fn new() -> Self {
        Self {
            initialized: false,
            newest: 0,
            seen: 0,
        }
    }

    pub fn accept(&mut self, seq: u64) -> bool {
        if !self.initialized {
            self.initialized = true;
            self.newest = seq;
            self.seen = 1;
            return true;
        }
        if seq > self.newest {
            let advance = seq - self.newest;
            self.seen = if advance >= 64 {
                1
            } else {
                (self.seen << advance) | 1
            };
            self.newest = seq;
            return true;
        }
        let behind = self.newest - seq;
        if behind >= 64 {
            return false;
        }
        let bit = 1u64 << behind;
        if (self.seen & bit) != 0 {
            return false;
        }
        self.seen |= bit;
        true
    }
}

pub struct VideoCipher {
    aes: Aes128Gcm,
    counter: u64,
}
impl VideoCipher {
    pub fn new(key: &[u8]) -> Option<Self> {
        Some(Self {
            aes: Aes128Gcm::new_from_slice(key).ok()?,
            counter: 0,
        })
    }
    pub(crate) fn seal(&mut self, frame: u32, header: &mut [u8; 32], body: &mut [u8]) -> bool {
        let seq = self.counter;
        let Some(next) = seq.checked_add(1) else {
            return false;
        };
        self.counter = next;
        let mut nonce = [0u8; 12];
        nonce[..8].copy_from_slice(&seq.to_le_bytes());
        nonce[11] = b'V';
        let Ok(tag) = self
            .aes
            .encrypt_in_place_detached(Nonce::from_slice(&nonce), b"", body)
        else {
            return false;
        };
        header[..12].copy_from_slice(&nonce);
        header[12..16].copy_from_slice(&frame.to_le_bytes());
        header[16..].copy_from_slice(&tag);
        true
    }
    pub fn open(&self, record: &mut [u8]) -> bool {
        if record.len() < 32 || record[8..12] != [0, 0, 0, b'V'] {
            return false;
        }
        let (header, body) = record.split_at_mut(32);
        self.aes
            .decrypt_in_place_detached(
                Nonce::from_slice(&header[..12]),
                b"",
                body,
                Tag::from_slice(&header[16..]),
            )
            .is_ok()
    }

    pub fn open_with_replay(&self, record: &mut [u8], replay: &mut PlReplayWindow) -> bool {
        if !self.open(record) {
            return false;
        }
        let Ok(seq_bytes) = record[..8].try_into() else {
            return false;
        };
        let seq = u64::from_le_bytes(seq_bytes);
        replay.accept(seq)
    }
}
#[no_mangle]
pub unsafe extern "C" fn pl_video_cipher_new(key: *const u8, len: usize) -> *mut VideoCipher {
    if key.is_null() || len != 16 {
        return ptr::null_mut();
    }
    VideoCipher::new(slice::from_raw_parts(key, len))
        .map_or(ptr::null_mut(), |v| Box::into_raw(Box::new(v)))
}
#[no_mangle]
pub unsafe extern "C" fn pl_video_cipher_free(cipher: *mut VideoCipher) {
    if !cipher.is_null() {
        drop(Box::from_raw(cipher));
    }
}
#[no_mangle]
pub unsafe extern "C" fn pl_video_cipher_seal(
    cipher: *mut VideoCipher,
    frame: u32,
    header: *mut [u8; 32],
    body: *mut u8,
    len: usize,
) -> bool {
    let (Some(cipher), Some(header)) = (cipher.as_mut(), header.as_mut()) else {
        return false;
    };
    if body.is_null() || len > 65535 {
        return false;
    }
    cipher.seal(frame, header, slice::from_raw_parts_mut(body, len))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_shard_gets_a_fresh_nonce_and_checks_its_tag() {
        let mut cipher = VideoCipher::new(&[8; 16]).unwrap();
        for i in 0..4 {
            let mut header = [0; 32];
            let mut data = *b"test shard";
            assert!(cipher.seal(123, &mut header, &mut data));
            assert_eq!(header[0], i);
            assert_eq!(header[11], b'V');
            assert_eq!(header[12], 123);
            let mut wire = [header.as_slice(), &data].concat();
            wire[16] ^= 1;
            assert!(!cipher.open(&mut wire));
            wire[16] ^= 1;
            assert!(cipher.open(&mut wire));
            assert_eq!(&wire[32..], b"test shard");
        }
        cipher.counter = u64::MAX;
        assert!(!cipher.seal(0, &mut [0; 32], &mut [0; 12]));
    }
    #[test]
    fn open_with_replay_rejects_duplicates_and_stale_packets_while_allowing_reorder() {
        let mut sender = VideoCipher::new(&[7; 16]).unwrap();
        let receiver = VideoCipher::new(&[7; 16]).unwrap();
        let mut replay = PlReplayWindow::new();

        let mut packets = Vec::new();
        for seq in 0..5u32 {
            let mut header = [0; 32];
            let mut data = *b"video-shard";
            assert!(sender.seal(seq, &mut header, &mut data));
            packets.push([header.as_slice(), &data].concat());
        }

        // Tampered packet fails auth and does not poison replay window for seq 0.
        let mut tampered = packets[0].clone();
        tampered[20] ^= 0xff;
        assert!(!receiver.open_with_replay(&mut tampered, &mut replay));

        assert!(receiver.open_with_replay(&mut packets[0].clone(), &mut replay));
        assert!(!receiver.open_with_replay(&mut packets[0].clone(), &mut replay));

        // Out-of-order seq 3 then seq 1, 2 accepted once; duplicates rejected.
        assert!(receiver.open_with_replay(&mut packets[3].clone(), &mut replay));
        assert!(receiver.open_with_replay(&mut packets[1].clone(), &mut replay));
        assert!(!receiver.open_with_replay(&mut packets[1].clone(), &mut replay));
        assert!(receiver.open_with_replay(&mut packets[2].clone(), &mut replay));
        assert!(receiver.open_with_replay(&mut packets[4].clone(), &mut replay));
        assert!(!receiver.open_with_replay(&mut packets[4].clone(), &mut replay));

        // Null FFI checks.
        unsafe {
            assert!(!pl_video_cipher_seal(
                ptr::null_mut(),
                0,
                &mut [0; 32],
                [0u8; 4].as_mut_ptr(),
                4,
            ));
            assert!(!pl_video_cipher_seal(
                &mut sender,
                0,
                ptr::null_mut(),
                [0u8; 4].as_mut_ptr(),
                4,
            ));
        }
    }
    #[test]
    fn frame_hint_staleness_handles_u32_wraparound() {
        assert!(!hint_is_stale(0, 100));
        assert!(!hint_is_stale(100, 100));
        assert!(hint_is_stale(99, 100));
        assert!(!hint_is_stale(101, 100));
        // Across u32::MAX -> 1 wraparound, frame 1 is newer than u32::MAX, not stale!
        assert!(!hint_is_stale(1, u32::MAX));
        assert!(!hint_is_stale(2, u32::MAX));
        assert!(hint_is_stale(u32::MAX - 5, 2));
    }
}
