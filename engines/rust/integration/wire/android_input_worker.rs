//! Android input ordering and pacing. The native shim owns socket and packet storage.

use crate::input_batch::{batch, Batch};
use core::{ffi::c_void, ptr, slice};

type Holder = *mut c_void;

const HEADER_LEN: usize = 8;
const CONTROLLER_LEN: usize = 34;
const ABSOLUTE_MOUSE: u32 = 5;
const PEN: u32 = 0x55000003;
const CONTROLLER_MOTION: u32 = 0x55000006;
const UTF8_TEXT: u32 = 0x17;
const GYRO: u8 = 2;
const MAX_GAMEPADS: usize = 16;

#[repr(C)]
pub struct InputOps {
    interrupted: extern "C" fn() -> bool,
    now: extern "C" fn() -> u64,
    sleep: extern "C" fn(u32),
    flush: extern "C" fn(),
    pending_control: extern "C" fn() -> bool,
    queued: extern "C" fn() -> bool,
    wait: extern "C" fn() -> Holder,
    peek: extern "C" fn() -> Holder,
    poll: extern "C" fn() -> Holder,
    packet: unsafe extern "C" fn(Holder, *mut usize) -> *mut u8,
    release: unsafe extern "C" fn(Holder),
    send: unsafe extern "C" fn(Holder, bool) -> bool,
    relative: unsafe extern "C" fn(Holder, *mut bool) -> bool,
    absolute: unsafe extern "C" fn(Holder),
    motion: unsafe extern "C" fn(u8, u8, *mut f32),
    reliable: unsafe extern "C" fn(Holder, bool),
    text: unsafe extern "C" fn(Holder, *const u8, usize, bool) -> bool,
    invalid_text: extern "C" fn(u8),
}

struct Packet {
    data: *mut u8,
    len: usize,
}

impl Packet {
    unsafe fn prefix(&self, len: usize) -> Option<&[u8]> {
        (!self.data.is_null() && len <= self.len).then(|| slice::from_raw_parts(self.data, len))
    }

    unsafe fn magic(&self) -> Option<u32> {
        let hdr = self.prefix(HEADER_LEN)?;
        let bytes: [u8; 4] = hdr[4..8].try_into().ok()?;
        Some(u32::from_le_bytes(bytes))
    }

    unsafe fn write(&self, offset: usize, bytes: &[u8]) -> bool {
        if self.data.is_null()
            || offset
                .checked_add(bytes.len())
                .is_none_or(|end| end > self.len)
        {
            return false;
        }
        ptr::copy_nonoverlapping(bytes.as_ptr(), self.data.add(offset), bytes.len());
        true
    }
}

struct Worker<'a> {
    ops: &'a InputOps,
    controller_magic: u32,
    relative_magic: u32,
    last_controller: [u64; MAX_GAMEPADS],
    last_mouse: u64,
    last_pen: u64,
}

// Delay rapid motion by up to a millisecond so queued reports can coalesce.
fn paced_time(ops: &InputOps, previous: u64) -> u64 {
    let now = (ops.now)();
    let deadline = previous.wrapping_add(1);
    if now < deadline {
        (ops.flush)();
        (ops.sleep)((deadline - now) as u32);
        (ops.now)()
    } else {
        now
    }
}

impl Worker<'_> {
    unsafe fn packet(&self, holder: Holder) -> Option<Packet> {
        if holder.is_null() {
            return None;
        }
        let mut len = 0;
        let data = (self.ops.packet)(holder, &mut len);
        (!data.is_null() && (HEADER_LEN..=isize::MAX as usize).contains(&len))
            .then_some(Packet { data, len })
    }

    unsafe fn batch_controller(&self, packet: &Packet) {
        let Some(first_bytes) = packet.prefix(CONTROLLER_LEN) else {
            return;
        };
        let mut merged = [0; CONTROLLER_LEN];
        merged.copy_from_slice(first_bytes);
        while let Some(next) = self.packet((self.ops.peek)()) {
            // Mouse and sensor holders have uninitialized fields until dispatch.
            if next.len != CONTROLLER_LEN || next.magic() != Some(self.controller_magic) {
                break;
            }
            let Some(next_bytes) = next.prefix(CONTROLLER_LEN) else {
                break;
            };
            if batch(&mut merged, next_bytes) != Batch::Merged {
                break;
            }
            let discarded = (self.ops.poll)();
            if discarded.is_null() {
                break;
            }
            packet.write(0, &merged);
            (self.ops.release)(discarded);
        }
    }

    unsafe fn batch_pen(&self, mut holder: Holder, state: [u8; 3]) -> Holder {
        while let Some(next) = self.packet((self.ops.peek)()) {
            if next.len < 11 || next.magic() != Some(PEN) {
                break;
            }
            let Some(prefix) = next.prefix(11) else {
                break;
            };
            if prefix[8..11] != state {
                break;
            }
            let replacement = (self.ops.poll)();
            if replacement.is_null() {
                break;
            }
            (self.ops.release)(holder);
            holder = replacement;
        }
        holder
    }

    unsafe fn send_relative(&self, holder: Holder) -> bool {
        loop {
            let mut more = false;
            if !(self.ops.relative)(holder, &mut more) {
                return true;
            }
            if !(self.ops.send)(holder, more) {
                return false;
            }
        }
    }

    unsafe fn send_text(&self, holder: Holder, text: &[u8]) -> bool {
        // The legacy host has separate keyboard/text dispatch and may not order them.
        (self.ops.flush)();
        while !(self.ops.interrupted)() && (self.ops.pending_control)() {
            (self.ops.sleep)(10);
        }
        (self.ops.sleep)(50);

        let mut offset = 0;
        while offset < text.len() && !(self.ops.interrupted)() {
            let first = text[offset];
            let width = match first {
                0..=0x7f => 1,
                0xc0..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf7 => 4,
                _ => 0,
            };
            let Some(unit) = text
                .get(offset..offset + width)
                .filter(|unit| width != 0 && core::str::from_utf8(unit).is_ok())
            else {
                (self.ops.invalid_text)(first);
                break;
            };
            // The final scalar must flush even when it spans several UTF-8 bytes.
            if !(self.ops.text)(holder, unit.as_ptr(), width, offset + width < text.len()) {
                return false;
            }
            offset += width;
        }
        true
    }

    unsafe fn process(&mut self, mut holder: Holder) -> bool {
        let Some(packet) = self.packet(holder) else {
            (self.ops.release)(holder);
            return true;
        };
        let Some(magic) = packet.magic() else {
            (self.ops.release)(holder);
            return true;
        };
        match magic {
            kind if kind == self.controller_magic && packet.len == CONTROLLER_LEN => {
                let Some(bytes) = packet.prefix(12) else {
                    (self.ops.release)(holder);
                    return true;
                };
                let controller = u16::from_le_bytes([bytes[10], bytes[11]]) as usize;
                let Some(&last) = self.last_controller.get(controller) else {
                    (self.ops.release)(holder);
                    return true;
                };
                let now = paced_time(self.ops, last);
                self.batch_controller(&packet);
                self.last_controller[controller] = now;
            }
            kind if kind == self.relative_magic => {
                let now = paced_time(self.ops, self.last_mouse);
                let sent = self.send_relative(holder);
                (self.ops.release)(holder);
                self.last_mouse = now;
                return sent;
            }
            ABSOLUTE_MOUSE => {
                let now = paced_time(self.ops, self.last_mouse);
                (self.ops.absolute)(holder);
                self.last_mouse = now;
            }
            PEN if packet.len >= 11 => {
                if let Some(bytes) = packet.prefix(11) {
                    if matches!(bytes[8], 0 | 3) {
                        let now = paced_time(self.ops, self.last_pen);
                        holder = self.batch_pen(holder, [bytes[8], bytes[9], bytes[10]]);
                        self.last_pen = now;
                    }
                }
            }
            CONTROLLER_MOTION if packet.len == 24 => {
                let Some(bytes) = packet.prefix(10) else {
                    (self.ops.release)(holder);
                    return true;
                };
                let (controller, motion) = (bytes[8], bytes[9]);
                if usize::from(controller) >= MAX_GAMEPADS || !matches!(motion, 1 | GYRO) {
                    (self.ops.release)(holder);
                    return true;
                }
                let mut axes = [0.0f32; 3];
                (self.ops.motion)(controller, motion, axes.as_mut_ptr());
                (self.ops.reliable)(holder, motion == GYRO && axes == [0.0; 3]);
                for (i, value) in axes.into_iter().enumerate() {
                    packet.write(12 + 4 * i, &value.to_le_bytes());
                }
            }
            UTF8_TEXT => {
                let Some(bytes) = packet.prefix(packet.len) else {
                    (self.ops.release)(holder);
                    return true;
                };
                let sent = self.send_text(holder, &bytes[HEADER_LEN..]);
                (self.ops.release)(holder);
                return sent;
            }
            _ => {}
        }

        let sent = (self.ops.send)(holder, (self.ops.queued)());
        (self.ops.release)(holder);
        sent
    }
}

/// The sole consuming worker owns dequeued holders until it sends or releases
/// them. Peeked storage stays live while the worker is the only queue consumer.
#[no_mangle]
pub unsafe extern "C" fn pl_android_input_worker(modern: bool, ops: *const InputOps) {
    let Some(ops) = ops.as_ref() else {
        return;
    };
    let mut worker = Worker {
        ops,
        controller_magic: if modern { 12 } else { 13 },
        relative_magic: if modern { 7 } else { 6 },
        last_controller: [0; MAX_GAMEPADS],
        last_mouse: 0,
        last_pen: 0,
    };
    while !(ops.interrupted)() {
        let holder = (ops.wait)();
        if holder.is_null() || !worker.process(holder) {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_prefix_and_write_enforce_runtime_bounds_and_null_ops() {
        let mut buf = [0u8; 8];
        let pkt = Packet {
            data: buf.as_mut_ptr(),
            len: buf.len(),
        };
        unsafe {
            assert!(pkt.prefix(8).is_some());
            assert!(pkt.prefix(9).is_none());
            assert!(!pkt.write(6, &[1, 2, 3]));
            assert!(!pkt.write(usize::MAX, &[1]));
            assert!(pkt.write(4, &[1, 2, 3, 4]));
            assert_eq!(pkt.magic(), Some(u32::from_le_bytes([1, 2, 3, 4])));
            pl_android_input_worker(true, ptr::null());
        }
    }
}
