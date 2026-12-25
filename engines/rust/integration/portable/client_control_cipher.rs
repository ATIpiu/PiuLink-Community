use crate::media_crypto::control_packet;
use std::{slice, sync::Mutex};
use zeroize::Zeroize;

const HEADER: usize = 28;
const V1_OFFSET: usize = HEADER - 2;
const MAX_PACKET: usize = u16::MAX as usize + 4;

struct ControlReplayState {
    key: [u8; 16],
    initialized: bool,
    newest: u32,
    seen: u64,
    active: bool,
}

impl Drop for ControlReplayState {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

impl ControlReplayState {
    const fn new() -> Self {
        Self {
            key: [0u8; 16],
            initialized: false,
            newest: 0,
            seen: 0,
            active: false,
        }
    }

    fn reset_for_key(&mut self, key: &[u8; 16]) {
        self.key = *key;
        self.initialized = false;
        self.newest = 0;
        self.seen = 0;
        self.active = true;
    }

    fn accept(&mut self, seq: u32) -> bool {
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

static CONTROL_OPEN_REPLAY: Mutex<ControlReplayState> = Mutex::new(ControlReplayState::new());

fn ct_eq_16(a: &[u8; 16], b: &[u8; 16]) -> bool {
    let mut diff = 0u8;
    for i in 0..16 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// Resets the incoming control replay window explicitly (e.g. if a session
/// reconnects with the same key). Key changes also reset automatically.
#[no_mangle]
pub extern "C" fn pl_client_control_open_reset() {
    let mut state = CONTROL_OPEN_REPLAY
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    state.key.zeroize();
    state.initialized = false;
    state.newest = 0;
    state.seen = 0;
    state.active = false;
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_control_seal(
    key: *const u8,
    modern: bool,
    sequence: *mut u64,
    kind: u16,
    data: *mut u8,
    len: usize,
) -> bool {
    let (Some(sequence), false) = (sequence.as_mut(), key.is_null()) else {
        return false;
    };
    if data.is_null() || !(HEADER..=MAX_PACKET).contains(&len) {
        return false;
    }
    let Ok(seq) = u32::try_from(*sequence) else {
        return false;
    };
    let key = slice::from_raw_parts(key, 16);
    let wire = slice::from_raw_parts_mut(data, len);
    wire[24..26].copy_from_slice(&kind.to_le_bytes());
    wire[26..HEADER].copy_from_slice(&((len - HEADER) as u16).to_le_bytes());
    if !control_packet(key, modern, false, true, seq, wire) {
        return false;
    }
    *sequence += 1;
    true
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_control_open(
    key: *const u8,
    modern: bool,
    data: *mut u8,
    len: usize,
) -> usize {
    if key.is_null() || data.is_null() || !(HEADER..=MAX_PACKET).contains(&len) {
        return 0;
    }
    let key_arr: &[u8; 16] = &*key.cast::<[u8; 16]>();
    let wire = slice::from_raw_parts_mut(data, len);
    if !control_packet(key_arr, modern, true, false, 0, wire) {
        return 0;
    }
    let seq = u32::from_le_bytes([wire[4], wire[5], wire[6], wire[7]]);
    {
        let mut replay = CONTROL_OPEN_REPLAY
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !replay.active || !ct_eq_16(&replay.key, key_arr) {
            replay.reset_for_key(key_arr);
        }
        if !replay.accept(seq) {
            wire[24..].zeroize();
            return 0;
        }
    }
    // The original V1 dispatcher reads the type followed by payload bytes.
    wire.copy_within(24..26, V1_OFFSET);
    len - V1_OFFSET
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;

    #[test]
    fn outgoing_sequence_does_not_wrap_and_new_sessions_start_at_zero() {
        let key = [0x65; 16];
        let mut wire = [0; HEADER];
        let mut sequence = u32::MAX as u64;
        let mut send = |number: &mut u64| unsafe {
            pl_client_control_seal(key.as_ptr(), true, number, 5, wire.as_mut_ptr(), wire.len())
        };
        assert!(send(&mut sequence));
        assert!(!send(&mut sequence));
        assert_eq!(sequence, u32::MAX as u64 + 1);
        assert!(send(&mut 0));
        assert_eq!(&wire[4..8], &[0; 4]);

        // Failed seal (e.g. modern=false or null data) must NOT increment sequence.
        let mut seq_fail = 7;
        assert!(unsafe {
            !pl_client_control_seal(key.as_ptr(), false, &mut seq_fail, 5, wire.as_mut_ptr(), wire.len())
        });
        assert_eq!(seq_fail, 7);
        assert!(unsafe {
            !pl_client_control_seal(ptr::null(), true, &mut seq_fail, 5, wire.as_mut_ptr(), wire.len())
        });
        assert!(unsafe {
            !pl_client_control_seal(key.as_ptr(), true, ptr::null_mut(), 5, wire.as_mut_ptr(), wire.len())
        });
    }

    #[test]
    fn incoming_record_rejects_trailing_bytes_and_replays_while_resetting_on_key_change() {
        pl_client_control_open_reset();
        let key = [0x41; 16];
        let mut wire = vec![0; HEADER + 1];
        wire[24..].copy_from_slice(&[0x15, 0x55, 1, 0, 0x22]);
        assert!(control_packet(&key, true, true, true, 15, &mut wire));
        let valid_wire = wire.clone();
        wire.push(0);
        let open = |k: &[u8; 16], w: &mut Vec<u8>| unsafe {
            pl_client_control_open(k.as_ptr(), true, w.as_mut_ptr(), w.len())
        };
        // Failed auth must not advance replay window.
        assert_eq!(open(&key, &mut wire), 0);
        wire.pop();
        assert_eq!(open(&key, &mut wire), 3);
        assert_eq!(&wire[V1_OFFSET..], &[0x15, 0x55, 0x22]);

        // Replaying the same authenticated packet must be rejected and decrypted bytes zeroized.
        let mut replay_wire = valid_wire.clone();
        assert_eq!(open(&key, &mut replay_wire), 0);
        assert!(replay_wire[24..].iter().all(|&b| b == 0));

        // Explicit reset allows same-key reconnects starting back at seq=0.
        pl_client_control_open_reset();
        let mut wire_same_key_reset = vec![0; HEADER + 1];
        wire_same_key_reset[24..].copy_from_slice(&[0x15, 0x55, 1, 0, 0x44]);
        assert!(control_packet(&key, true, true, true, 0, &mut wire_same_key_reset));
        assert_eq!(open(&key, &mut wire_same_key_reset), 3);
        assert_eq!(&wire_same_key_reset[V1_OFFSET..], &[0x15, 0x55, 0x44]);

        // New session with a new key starting at seq=0 must be accepted.
        let key2 = [0x42; 16];
        let mut wire2 = vec![0; HEADER + 1];
        wire2[24..].copy_from_slice(&[0x15, 0x55, 1, 0, 0x33]);
        assert!(control_packet(&key2, true, true, true, 0, &mut wire2));
        assert_eq!(open(&key2, &mut wire2), 3);
        assert_eq!(&wire2[V1_OFFSET..], &[0x15, 0x55, 0x33]);
    }
}
