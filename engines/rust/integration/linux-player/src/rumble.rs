//! Pure-Rust Linux evdev `FF_RUMBLE` gamepad vibration support.
//!
//! Discovers connected force-feedback capable `/dev/input/event*` gamepads without
//! requiring SDL2 or external crates, uploads a reusable `FF_RUMBLE` effect via
//! `EVIOCSFF`, and plays/stops vibration via `EV_FF` input events.

use std::path::Path;

/// Per-controller motor state separating normal rumble from trigger-simulated rumble
/// so trigger updates or zeroing never overwrite active normal vibration (B460-02).
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct MotorMixState {
    normal_low: u16,
    normal_high: u16,
    trigger_left: u16,
    trigger_right: u16,
}

impl MotorMixState {
    fn set_normal(&mut self, low: u16, high: u16) -> (u16, u16) {
        self.normal_low = low;
        self.normal_high = high;
        self.effective()
    }

    fn set_triggers(&mut self, left: u16, right: u16) -> (u16, u16) {
        self.trigger_left = left;
        self.trigger_right = right;
        self.effective()
    }

    fn effective(&self) -> (u16, u16) {
        let trigger_high = self.trigger_left.max(self.trigger_right) / 2;
        (self.normal_low, self.normal_high.max(trigger_high))
    }
}

/// Extracts the numeric suffix from `/dev/input/event<N>` for natural ordering
/// so `event2` sorts before `event10` (B460-04).
fn event_device_sort_key(path: &Path) -> (u32, String) {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let num = name
        .strip_prefix("event")
        .and_then(|rest| rest.parse::<u32>().ok())
        .unwrap_or(u32::MAX);
    (num, name.to_owned())
}

#[allow(dead_code)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct FfTrigger {
    button: u16,
    interval: u16,
}

#[allow(dead_code)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct FfReplay {
    length: u16,
    delay: u16,
}

#[allow(dead_code)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct FfRumbleEffect {
    strong_magnitude: u16,
    weak_magnitude: u16,
}

/// Matches Linux UAPI `struct ff_effect::u` alignment (pointer-aligned because of
/// `ff_periodic_effect::custom_data`) and size (32 bytes on 64-bit, 28 bytes on 32-bit)
/// so `strong_magnitude` / `weak_magnitude` sit at offsets 16 / 18 and `sizeof(FfEffect)`
/// equals 48 on 64-bit Linux and 44 on 32-bit Linux (B460-01).
#[allow(dead_code)]
#[repr(C)]
#[derive(Clone, Copy)]
union FfEffectUnion {
    rumble: FfRumbleEffect,
    _align: *const u8,
    #[cfg(target_pointer_width = "64")]
    _raw: [u8; 32],
    #[cfg(target_pointer_width = "32")]
    _raw: [u8; 28],
}

#[allow(dead_code)]
#[repr(C)]
#[derive(Clone, Copy)]
struct FfEffect {
    effect_type: u16,
    id: i16,
    direction: u16,
    trigger: FfTrigger,
    replay: FfReplay,
    u: FfEffectUnion,
}

impl FfEffect {
    #[allow(dead_code)]
    fn rumble(id: i16, length: u16, strong_magnitude: u16, weak_magnitude: u16) -> Self {
        let mut u = FfEffectUnion {
            #[cfg(target_pointer_width = "64")]
            _raw: [0u8; 32],
            #[cfg(target_pointer_width = "32")]
            _raw: [0u8; 28],
        };
        u.rumble = FfRumbleEffect {
            strong_magnitude,
            weak_magnitude,
        };
        Self {
            effect_type: 0x50, // FF_RUMBLE
            id,
            direction: 0,
            trigger: FfTrigger::default(),
            replay: FfReplay { length, delay: 0 },
            u,
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::{event_device_sort_key, FfEffect, MotorMixState};
    use std::fs::{self, File, OpenOptions};
    use std::io::Write;
    use std::os::unix::io::AsRawFd;
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    const EV_FF: u16 = 0x15;
    const FF_RUMBLE: u16 = 0x50;
    const MAX_SLOTS: usize = 4;

    // Linux ioctl numbers for evdev:
    // EVIOCGBIT(EV_FF, 16) = _IOC(_IOC_READ, 'E', 0x20 + 0x15, 16) = 0x8010_4535
    // EVIOCSFF            = _IOC(_IOC_WRITE, 'E', 0x80, sizeof(ff_effect))
    // EVIOCRMFF           = _IOC(_IOC_WRITE, 'E', 0x81, sizeof(int)=4) = 0x4004_4581
    const EVIOCGBIT_FF_16: libc::c_ulong = 0x8010_4535;
    const EVIOCSFF: libc::c_ulong = ((1u64 << 30)
        | ((std::mem::size_of::<FfEffect>() as u64) << 16)
        | ((b'E' as u64) << 8)
        | 0x80) as libc::c_ulong;
    const EVIOCRMFF: libc::c_ulong = 0x4004_4581;

    struct RumbleSlot {
        path: PathBuf,
        file: File,
        effect_id: i16,
    }

    impl Drop for RumbleSlot {
        fn drop(&mut self) {
            if self.effect_id >= 0 {
                let _ = write_ff_event(&mut self.file, self.effect_id as u16, 0);
                unsafe {
                    libc::ioctl(
                        self.file.as_raw_fd(),
                        EVIOCRMFF as _,
                        self.effect_id as libc::c_int,
                    );
                }
            }
        }
    }

    struct RumbleManager {
        slots: Vec<Option<RumbleSlot>>,
        mix: [MotorMixState; MAX_SLOTS],
        last_scan: Option<Instant>,
    }

    impl RumbleManager {
        fn new() -> Self {
            Self {
                slots: (0..MAX_SLOTS).map(|_| None).collect(),
                mix: [MotorMixState::default(); MAX_SLOTS],
                last_scan: None,
            }
        }

        fn ensure_scanned(&mut self, slot: usize) {
            if self.slots.get(slot).and_then(|s| s.as_ref()).is_some() {
                return;
            }
            if self
                .last_scan
                .is_some_and(|t| t.elapsed() < Duration::from_secs(3))
            {
                return;
            }
            self.last_scan = Some(Instant::now());
            let mut candidates: Vec<PathBuf> = fs::read_dir("/dev/input")
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("event"))
                })
                .collect();
            candidates.sort_by_key(|p| event_device_sort_key(p));

            // Incrementally fill empty slots with newly discovered devices while preserving
            // already-active slots and their running effect_id (B460-03).
            for path in candidates {
                if self
                    .slots
                    .iter()
                    .any(|existing| existing.as_ref().is_some_and(|s| s.path == path))
                {
                    continue;
                }
                let Some(free_idx) = self.slots.iter().position(|s| s.is_none()) else {
                    break;
                };
                let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) else {
                    continue;
                };
                if !supports_ff_rumble(file.as_raw_fd()) {
                    continue;
                }
                self.slots[free_idx] = Some(RumbleSlot {
                    path,
                    file,
                    effect_id: -1,
                });
            }
        }

        fn apply_effective(&mut self, idx: usize, low_freq: u16, high_freq: u16) {
            self.ensure_scanned(idx);
            let Some(slot) = self.slots[idx].as_mut() else {
                return;
            };

            if low_freq == 0 && high_freq == 0 {
                if slot.effect_id >= 0 {
                    if write_ff_event(&mut slot.file, slot.effect_id as u16, 0).is_err() {
                        self.slots[idx] = None;
                    }
                }
                return;
            }

            let mut eff = FfEffect::rumble(slot.effect_id, 1500, low_freq, high_freq);
            let rc = unsafe { libc::ioctl(slot.file.as_raw_fd(), EVIOCSFF as _, &mut eff) };
            if rc < 0 {
                self.slots[idx] = None;
                return;
            }
            slot.effect_id = eff.id;
            if write_ff_event(&mut slot.file, eff.id as u16, 1).is_err() {
                self.slots[idx] = None;
            }
        }

        fn set_rumble(&mut self, controller: u16, low_freq: u16, high_freq: u16) {
            let idx = controller as usize;
            if idx >= MAX_SLOTS {
                return;
            }
            let (eff_low, eff_high) = self.mix[idx].set_normal(low_freq, high_freq);
            self.apply_effective(idx, eff_low, eff_high);
        }

        fn set_rumble_triggers(&mut self, controller: u16, left: u16, right: u16) {
            let idx = controller as usize;
            if idx >= MAX_SLOTS {
                return;
            }
            let (eff_low, eff_high) = self.mix[idx].set_triggers(left, right);
            self.apply_effective(idx, eff_low, eff_high);
        }
    }

    fn supports_ff_rumble(fd: i32) -> bool {
        let mut bits = [0u8; 16];
        let rc = unsafe { libc::ioctl(fd, EVIOCGBIT_FF_16 as _, bits.as_mut_ptr()) };
        if rc < 0 {
            return false;
        }
        let bit_idx = FF_RUMBLE as usize;
        let byte_idx = bit_idx / 8;
        let bit_mask = 1u8 << (bit_idx % 8);
        byte_idx < bits.len() && (bits[byte_idx] & bit_mask) != 0
    }

    fn write_ff_event(file: &mut File, code: u16, value: i32) -> std::io::Result<()> {
        let ev = libc::input_event {
            time: libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
            type_: EV_FF,
            code,
            value,
        };
        let bytes: &[u8] = unsafe {
            std::slice::from_raw_parts(
                (&ev as *const libc::input_event).cast::<u8>(),
                std::mem::size_of::<libc::input_event>(),
            )
        };
        file.write_all(bytes)
    }

    static MANAGER: OnceLock<Mutex<RumbleManager>> = OnceLock::new();

    pub fn set_rumble(controller: u16, low_freq: u16, high_freq: u16) {
        if let Ok(mut guard) = MANAGER.get_or_init(|| Mutex::new(RumbleManager::new())).lock() {
            guard.set_rumble(controller, low_freq, high_freq);
        }
    }

    pub fn set_rumble_triggers(controller: u16, left: u16, right: u16) {
        if let Ok(mut guard) = MANAGER.get_or_init(|| Mutex::new(RumbleManager::new())).lock() {
            guard.set_rumble_triggers(controller, left, right);
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    pub fn set_rumble(_controller: u16, _low_freq: u16, _high_freq: u16) {}
    pub fn set_rumble_triggers(_controller: u16, _left: u16, _right: u16) {}
}

/// Applies low/high frequency motor vibration to the Linux evdev gamepad at `controller`.
pub fn set_rumble(controller: u16, low_freq: u16, high_freq: u16) {
    imp::set_rumble(controller, low_freq, high_freq);
}

/// Maps trigger rumble requests onto subtle high-frequency motor feedback on Linux
/// gamepads that do not expose separate trigger actuators via evdev `FF_RUMBLE`,
/// blended with any active normal rumble instead of overwriting it.
pub fn set_rumble_triggers(controller: u16, left: u16, right: u16) {
    imp::set_rumble_triggers(controller, left, right);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};
    use std::path::PathBuf;

    #[test]
    fn ff_effect_matches_linux_uapi_abi_layout() {
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(size_of::<FfEffect>(), 48);
            assert_eq!(align_of::<FfEffect>(), 8);
        }
        #[cfg(target_pointer_width = "32")]
        {
            assert_eq!(size_of::<FfEffect>(), 44);
            assert_eq!(align_of::<FfEffect>(), 4);
        }
        assert_eq!(offset_of!(FfEffect, effect_type), 0);
        assert_eq!(offset_of!(FfEffect, id), 2);
        assert_eq!(offset_of!(FfEffect, direction), 4);
        assert_eq!(offset_of!(FfEffect, trigger), 6);
        assert_eq!(offset_of!(FfEffect, replay), 10);
        assert_eq!(offset_of!(FfEffect, u), 16);

        let eff = FfEffect::rumble(3, 1500, 0x1234, 0x5678);
        let bytes = unsafe {
            std::slice::from_raw_parts((&eff as *const FfEffect).cast::<u8>(), size_of::<FfEffect>())
        };
        assert_eq!(u16::from_ne_bytes([bytes[16], bytes[17]]), 0x1234);
        assert_eq!(u16::from_ne_bytes([bytes[18], bytes[19]]), 0x5678);
    }

    #[test]
    fn trigger_rumble_blends_without_wiping_normal_rumble() {
        let mut mix = MotorMixState::default();
        assert_eq!(mix.set_normal(40_000, 20_000), (40_000, 20_000));
        assert_eq!(mix.set_triggers(20_000, 10_000), (40_000, 20_000));
        assert_eq!(mix.set_triggers(60_000, 10_000), (40_000, 30_000));
        assert_eq!(mix.set_triggers(0, 0), (40_000, 20_000));
        assert_eq!(mix.set_normal(0, 0), (0, 0));
    }

    #[test]
    fn event_device_sort_key_orders_numerically() {
        let mut paths = vec![
            PathBuf::from("/dev/input/event10"),
            PathBuf::from("/dev/input/event2"),
            PathBuf::from("/dev/input/event1"),
        ];
        paths.sort_by_key(|p| event_device_sort_key(p));
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/dev/input/event1"),
                PathBuf::from("/dev/input/event2"),
                PathBuf::from("/dev/input/event10"),
            ]
        );
    }

    #[test]
    fn rumble_calls_are_safe_without_hardware() {
        set_rumble(0, 32_768, 16_384);
        set_rumble(0, 0, 0);
        set_rumble_triggers(0, 20_000, 10_000);
        set_rumble_triggers(0, 0, 0);
        // Out-of-range controller index is ignored cleanly.
        set_rumble(99, 65_535, 65_535);
    }
}
