//! Pure-Rust Linux evdev `FF_RUMBLE` gamepad vibration support.
//!
//! Discovers connected force-feedback capable `/dev/input/event*` gamepads without
//! requiring SDL2 or external crates, uploads a reusable `FF_RUMBLE` effect via
//! `EVIOCSFF`, and plays/stops vibration via `EV_FF` input events.

#[cfg(target_os = "linux")]
mod imp {
    use std::fs::{self, File, OpenOptions};
    use std::io::Write;
    use std::os::unix::io::AsRawFd;
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    const EV_FF: u16 = 0x15;
    const FF_RUMBLE: u16 = 0x50;
    const MAX_SLOTS: usize = 4;

    // Linux ioctl numbers for evdev on x86_64/aarch64:
    // EVIOCGBIT(EV_FF, 16) = _IOC(_IOC_READ, 'E', 0x20 + 0x15, 16) = 0x8010_4535
    // EVIOCSFF            = _IOC(_IOC_WRITE, 'E', 0x80, sizeof(ff_effect)=48) = 0x4030_4580
    // EVIOCRMFF           = _IOC(_IOC_WRITE, 'E', 0x81, sizeof(int)=4) = 0x4004_4581
    const EVIOCGBIT_FF_16: libc::c_ulong = 0x8010_4535;
    const EVIOCSFF: libc::c_ulong = 0x4030_4580;
    const EVIOCRMFF: libc::c_ulong = 0x4004_4581;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct FfTrigger {
        button: u16,
        interval: u16,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct FfReplay {
        length: u16,
        delay: u16,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct FfEffect {
        effect_type: u16,
        id: i16,
        direction: u16,
        trigger: FfTrigger,
        replay: FfReplay,
        // Union payload (32 bytes on 64-bit Linux); first 4 bytes are ff_rumble_effect:
        // strong_magnitude: u16, weak_magnitude: u16.
        strong_magnitude: u16,
        weak_magnitude: u16,
        _pad: [u8; 28],
    }

    impl Default for FfEffect {
        fn default() -> Self {
            Self {
                effect_type: FF_RUMBLE,
                id: -1,
                direction: 0,
                trigger: FfTrigger::default(),
                replay: FfReplay {
                    length: 1500,
                    delay: 0,
                },
                strong_magnitude: 0,
                weak_magnitude: 0,
                _pad: [0u8; 28],
            }
        }
    }

    struct RumbleSlot {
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
        last_scan: Option<Instant>,
    }

    impl RumbleManager {
        fn new() -> Self {
            Self {
                slots: (0..MAX_SLOTS).map(|_| None).collect(),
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
            candidates.sort();

            let mut filled = 0usize;
            for path in candidates {
                if filled >= MAX_SLOTS {
                    break;
                }
                let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) else {
                    continue;
                };
                if !supports_ff_rumble(file.as_raw_fd()) {
                    continue;
                }
                self.slots[filled] = Some(RumbleSlot {
                    file,
                    effect_id: -1,
                });
                filled += 1;
            }
        }

        fn set_rumble(&mut self, controller: u16, low_freq: u16, high_freq: u16) {
            let idx = controller as usize;
            if idx >= MAX_SLOTS {
                return;
            }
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

            let mut eff = FfEffect {
                effect_type: FF_RUMBLE,
                id: slot.effect_id,
                direction: 0,
                trigger: FfTrigger::default(),
                replay: FfReplay {
                    length: 1500,
                    delay: 0,
                },
                strong_magnitude: low_freq,
                weak_magnitude: high_freq,
                _pad: [0u8; 28],
            };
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
}

#[cfg(not(target_os = "linux"))]
mod imp {
    pub fn set_rumble(_controller: u16, _low_freq: u16, _high_freq: u16) {}
}

/// Applies low/high frequency motor vibration to the Linux evdev gamepad at `controller`.
pub fn set_rumble(controller: u16, low_freq: u16, high_freq: u16) {
    imp::set_rumble(controller, low_freq, high_freq);
}

/// Maps trigger rumble requests onto subtle high-frequency motor feedback on Linux
/// gamepads that do not expose separate trigger actuators via evdev `FF_RUMBLE`.
pub fn set_rumble_triggers(controller: u16, left: u16, right: u16) {
    let combined = left.max(right) / 2;
    imp::set_rumble(controller, 0, combined);
}

#[cfg(test)]
mod tests {
    use super::*;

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
