use crate::rtsp_record::{self, OpenError, HEADER};
use std::{ffi::c_void, ptr, slice, sync::Mutex};
use zeroize::Zeroize;

type Allocate = unsafe extern "C" fn(usize) -> *mut c_void;
type Free = unsafe extern "C" fn(*mut c_void);

struct RtspOpenReplayState {
    key: [u8; 16],
    last_seq: u32,
    active: bool,
}

impl Drop for RtspOpenReplayState {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

impl RtspOpenReplayState {
    const fn new() -> Self {
        Self {
            key: [0u8; 16],
            last_seq: 0,
            active: false,
        }
    }
}

static RTSP_OPEN_REPLAY: Mutex<RtspOpenReplayState> = Mutex::new(RtspOpenReplayState::new());

fn ct_eq_16(a: &[u8; 16], b: &[u8; 16]) -> bool {
    let mut diff = 0u8;
    for i in 0..16 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// Resets the incoming RTSP sequence watermark explicitly on session reset.
#[no_mangle]
pub extern "C" fn pl_client_rtsp_open_reset() {
    let mut state = RTSP_OPEN_REPLAY.lock().unwrap_or_else(|e| e.into_inner());
    state.key.zeroize();
    state.last_seq = 0;
    state.active = false;
}

/// The key and plaintext must be readable for their respective lengths.
/// The allocator must return distinct writable storage compatible with `free`.
#[no_mangle]
pub unsafe extern "C" fn pl_client_rtsp_seal(
    key: *const u8,
    key_len: usize,
    sequence: *mut u32,
    plaintext: *const u8,
    plaintext_len: i32,
    sealed_len: *mut i32,
    allocate: Option<Allocate>,
    free: Option<Free>,
) -> *mut u8 {
    let (
        Some(sequence),
        Some(sealed_len),
        Some(allocate),
        Some(free),
    ) = (sequence.as_mut(), sealed_len.as_mut(), allocate, free)
    else {
        return ptr::null_mut();
    };
    if key.is_null()
        || key_len != 16
        || plaintext.is_null()
        || plaintext_len <= 0
        || plaintext_len > i32::MAX - HEADER as i32
    {
        return ptr::null_mut();
    }
    let Some(next) = sequence.checked_add(1) else {
        return ptr::null_mut();
    };
    let length = HEADER + plaintext_len as usize;
    let record = allocate(length).cast::<u8>();
    if record.is_null() {
        return record;
    }
    ptr::write_bytes(record, 0, HEADER);
    ptr::copy_nonoverlapping(plaintext, record.add(HEADER), plaintext_len as usize);
    let key = slice::from_raw_parts(key, key_len);
    let bytes = slice::from_raw_parts_mut(record, length);
    if rtsp_record::seal(key, false, next, bytes) {
        *sequence = next;
        *sealed_len = length as i32;
        record
    } else {
        free(record.cast());
        ptr::null_mut()
    }
}

/// The key must be readable and the record writable for their given lengths.
/// Success returns the offset of the decrypted payload in the same buffer.
#[no_mangle]
pub unsafe extern "C" fn pl_client_rtsp_open(
    key: *const u8,
    key_len: usize,
    record: *mut u8,
    len: i32,
) -> i32 {
    if record.is_null() || len <= HEADER as i32 {
        return -1;
    }
    if key.is_null() || key_len != 16 {
        return -5;
    }
    let key_arr: &[u8; 16] = &*key.cast::<[u8; 16]>();
    let record = slice::from_raw_parts_mut(record, len as usize);
    // Perform stateless AEAD decryption and tag verification FIRST so unauthenticated
    // packets or wrong-key probes cannot reset or poison RTSP_OPEN_REPLAY.
    let seq = match rtsp_record::open_checked_inner(key_arr, true, record) {
        Ok(seq) => seq,
        Err(OpenError::ShortHeader) => return -1,
        Err(OpenError::Unencrypted) => return -2,
        Err(OpenError::Partial) => return -3,
        Err(OpenError::Excess) => return -4,
        Err(OpenError::Authentication) => return -5,
    };
    let mut replay = RTSP_OPEN_REPLAY.lock().unwrap_or_else(|e| e.into_inner());
    if !replay.active || !ct_eq_16(&replay.key, key_arr) {
        replay.key = *key_arr;
        replay.last_seq = seq;
        replay.active = true;
        return HEADER as i32;
    }
    if seq <= replay.last_seq {
        record[HEADER..].zeroize();
        return -5;
    }
    replay.last_seq = seq;
    HEADER as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" fn test_alloc(size: usize) -> *mut c_void {
        let mut buf = Vec::<u8>::with_capacity(size + std::mem::size_of::<usize>());
        let cap = buf.capacity();
        let ptr = buf.as_mut_ptr();
        std::mem::forget(buf);
        ptr::write(ptr.cast::<usize>(), cap);
        ptr.add(std::mem::size_of::<usize>()).cast()
    }

    unsafe extern "C" fn test_free(p: *mut c_void) {
        if !p.is_null() {
            let base = p.cast::<u8>().sub(std::mem::size_of::<usize>());
            let cap = ptr::read(base.cast::<usize>());
            drop(Vec::from_raw_parts(base, 0, cap));
        }
    }

    #[test]
    fn seal_only_advances_sequence_on_success_and_open_enforces_monotonic_seq() {
        pl_client_rtsp_open_reset();
        let key = [0x33u8; 16];
        let mut seq = u32::MAX;
        let mut sealed_len = 0;
        unsafe {
            assert!(pl_client_rtsp_seal(
                key.as_ptr(),
                16,
                &mut seq,
                b"OPTIONS".as_ptr(),
                7,
                &mut sealed_len,
                Some(test_alloc),
                Some(test_free),
            )
            .is_null());
            assert_eq!(seq, u32::MAX);
            assert!(pl_client_rtsp_seal(
                key.as_ptr(),
                16,
                ptr::null_mut(),
                b"OPTIONS".as_ptr(),
                7,
                &mut sealed_len,
                Some(test_alloc),
                Some(test_free),
            )
            .is_null());
        }

        let mut r1 = vec![0u8; HEADER];
        r1.extend_from_slice(b"RTSP/1.0 200 OK\r\n\r\n");
        assert!(rtsp_record::seal(&key, true, 1, &mut r1));
        let mut r2 = vec![0u8; HEADER];
        r2.extend_from_slice(b"RTSP/1.0 200 OK\r\n\r\n");
        assert!(rtsp_record::seal(&key, true, 2, &mut r2));

        unsafe {
            assert_eq!(
                pl_client_rtsp_open(key.as_ptr(), 16, r1.clone().as_mut_ptr(), r1.len() as i32),
                HEADER as i32
            );
            // Replay of seq 1 rejected.
            assert_eq!(
                pl_client_rtsp_open(key.as_ptr(), 16, r1.clone().as_mut_ptr(), r1.len() as i32),
                -5
            );
            // Newer seq 2 accepted.
            assert_eq!(
                pl_client_rtsp_open(key.as_ptr(), 16, r2.clone().as_mut_ptr(), r2.len() as i32),
                HEADER as i32
            );
            // Failed AEAD open with a different key must NOT reset replay state for `key`.
            let wrong_key = [0x99u8; 16];
            assert_eq!(
                pl_client_rtsp_open(
                    wrong_key.as_ptr(),
                    16,
                    r1.clone().as_mut_ptr(),
                    r1.len() as i32
                ),
                -5
            );
            // Replay of seq 1 under `key` must STILL be rejected and its payload zeroized.
            let mut replay_r1 = r1.clone();
            assert_eq!(
                pl_client_rtsp_open(key.as_ptr(), 16, replay_r1.as_mut_ptr(), replay_r1.len() as i32),
                -5
            );
            assert!(replay_r1[HEADER..].iter().all(|&b| b == 0));

            // Key rotation with a valid authenticated record resets replay state.
            let key2 = [0x44u8; 16];
            let mut r3 = vec![0u8; HEADER];
            r3.extend_from_slice(b"RTSP/1.0 200 OK\r\n\r\n");
            assert!(rtsp_record::seal(&key2, true, 1, &mut r3));
            assert_eq!(
                pl_client_rtsp_open(key2.as_ptr(), 16, r3.as_mut_ptr(), r3.len() as i32),
                HEADER as i32
            );
        }
    }
}
