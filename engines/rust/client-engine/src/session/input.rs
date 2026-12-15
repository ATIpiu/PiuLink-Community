use std::sync::{atomic::Ordering, Mutex};

use piulink_wire::{gamepad, keyboard, pointer};

use super::{state::AbsolutePointerInput, with_session, SessionCommand, LI_ERR_UNSUPPORTED};

/// Session-local counts of observed frame numbers (including gaps) and assembled pictures.
/// An idle scene produces no increments. Sampling after teardown returns None.
pub fn video_frame_progress() -> Option<(u64, u64)> {
    with_session(None, |_, telemetry| *telemetry.video_progress.lock().ok()?)
}

pub fn host_feature_flags() -> u32 {
    with_session(0, |_, telemetry| telemetry.feature_flags)
}

pub fn estimated_rtt_info() -> i64 {
    with_session(-1i64, |_, tel| tel.rtt_packed.load(Ordering::Relaxed) as i64)
}

pub fn request_idr() {
    with_session((), |tx, tel| {
        tel.decode_needs_idr.store(true, Ordering::Release);
        let _ = tx.enqueue(SessionCommand::RequestIdr, true);
    });
}

pub fn send_piulink_control(op: i32, value: i32) -> i32 {
    if !(0..=6).contains(&op) {
        return -1;
    }
    with_session(-2, |tx, tel| {
        if !tel.sunshine {
            return LI_ERR_UNSUPPORTED;
        }
        tel.piulink_acks[op as usize].store(-1, Ordering::Release);
        if tx
            .enqueue(SessionCommand::PiuLink { op, value }, true)
            .is_ok()
        {
            0
        } else {
            -1
        }
    })
}

pub fn get_piulink_ack(op: i32) -> i32 {
    if !(0..=6).contains(&op) {
        return -1;
    }
    with_session(-1, |_, tel| tel.piulink_acks[op as usize].load(Ordering::Acquire))
}

pub fn send_mouse_move(dx: i16, dy: i16) {
    if dx == 0 && dy == 0 {
        return;
    }
    with_session((), |tx, tel| {
        let mut x = i32::from(dx);
        let mut y = i32::from(dy);
        let mut buf = [0u8; 12];
        loop {
            let more = pointer::pl_pointer_relative(&mut buf, &mut x, &mut y, tel.modern_gen5);
            let _ = tx.try_send(SessionCommand::Input {
                bytes: buf.to_vec(),
                channel: 3,
                reliable: true,
            });
            if !more {
                break;
            }
        }
    });
}

pub fn send_mouse_position(x: i16, y: i16, ref_w: i16, ref_h: i16) {
    send_absolute_pointer(AbsolutePointerInput::Position([x, y]), [ref_w, ref_h]);
}

pub fn send_mouse_move_as_position(dx: i16, dy: i16, ref_w: i16, ref_h: i16) {
    send_absolute_pointer(AbsolutePointerInput::Delta([dx, dy]), [ref_w, ref_h]);
}

fn send_absolute_pointer(input: AbsolutePointerInput, reference: [i16; 2]) {
    with_session((), |tx, telemetry| {
        let Ok(mut pointer) = telemetry.absolute_pointer.lock() else {
            return;
        };
        let Some(packet) = pointer.packet(input, reference) else {
            return;
        };
        let _ = tx.try_send(SessionCommand::Input {
            bytes: packet.to_vec(),
            channel: 3,
            reliable: true,
        });
    });
}

pub fn send_mouse_button(button_event: i8, mouse_button: i8) {
    with_session((), |tx, tel| {
        let mut buf = [0u8; 9];
        pointer::pl_pointer_button(
            &mut buf,
            button_event as u8,
            mouse_button as u8,
            tel.modern_gen5,
        );
        let _ = tx.enqueue(SessionCommand::Input {
            bytes: buf.to_vec(),
            channel: 3,
            reliable: true,
        }, true);
    });
}

pub fn send_keyboard_input(key_code: i16, key_action: i8, modifiers: i8, flags: i8) {
    with_session((), |tx, tel| {
        let mut buf = [0u8; 14];
        keyboard::pl_write_key(
            &mut buf,
            key_code as u16,
            key_action as u8,
            modifiers as u8,
            flags as u8,
            tel.sunshine,
        );
        let _ = tx.enqueue(SessionCommand::Input {
            bytes: buf.to_vec(),
            channel: 2,
            reliable: true,
        }, true);
    });
}

pub fn send_high_res_scroll(amount: i16) {
    if amount == 0 {
        return;
    }
    with_session((), |tx, tel| {
        let mut buf = [0u8; 14];
        pointer::pl_pointer_scroll(&mut buf, amount, tel.modern_gen5);
        let _ = tx.try_send(SessionCommand::Input {
            bytes: buf.to_vec(),
            channel: 3,
            reliable: true,
        });
    });
}

pub fn send_high_res_hscroll(amount: i16) {
    if amount == 0 {
        return;
    }
    with_session((), |tx, tel| {
        if !tel.sunshine {
            return;
        }
        let mut buf = [0u8; 10];
        pointer::pl_pointer_hscroll(&mut buf, amount);
        let _ = tx.try_send(SessionCommand::Input {
            bytes: buf.to_vec(),
            channel: 3,
            reliable: true,
        });
    });
}

pub(super) fn utf8_input_packet(text: &str, cursor: &mut usize) -> Vec<u8> {
    let mut end = (*cursor + 32).min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let bytes = &text.as_bytes()[*cursor..end];
    let mut packet = Vec::with_capacity(8 + bytes.len());
    packet.extend_from_slice(&(4 + bytes.len() as u32).to_be_bytes());
    packet.extend_from_slice(&0x17u32.to_le_bytes());
    packet.extend_from_slice(bytes);
    *cursor = end;
    packet
}

pub fn send_utf8_text(bytes: &[u8]) {
    if let Ok(text) = std::str::from_utf8(bytes) {
        if !text.is_empty() {
            with_session((), |tx, _| {
                let _ = tx.enqueue(SessionCommand::Utf8Text(text.to_owned()), true);
            });
        }
    }
}

pub(super) fn pad_state_transition(
    pad_state: &Mutex<[(u16, u32, bool); 16]>,
    slot: usize,
    pad: &gamepad::Pad,
) -> bool {
    let any_analog = pad.lt != 0 || pad.rt != 0 || pad.axes != [0, 0, 0, 0];
    if let Ok(mut prev) = pad_state.lock() {
        let idx = slot % prev.len();
        let (prev_mask, prev_buttons, prev_analog) = prev[idx];
        let transition =
            prev_mask != pad.mask || prev_buttons != pad.buttons || (prev_analog && !any_analog);
        prev[idx] = (pad.mask, pad.buttons, any_analog);
        transition
    } else {
        true
    }
}

#[allow(clippy::too_many_arguments)]
pub fn send_multi_controller(
    controller_number: i16,
    active_mask: i16,
    button_flags: i32,
    lt: u8,
    rt: u8,
    lx: i16,
    ly: i16,
    rx: i16,
    ry: i16,
) {
    with_session((), |tx, tel| {
        let pad = gamepad::Pad {
            slot: controller_number,
            mask: active_mask as u16,
            buttons: button_flags as u32,
            lt,
            rt,
            axes: [lx, ly, rx, ry],
        };
        let mut pkt = [0u8; 34];
        let gen = if tel.modern_gen5 { 7 } else { 4 };
        let slot = unsafe {
            gamepad::pl_pad_write(pkt.as_mut_ptr(), pkt.len(), gen, tel.sunshine, &pad)
        };
        if slot >= 0 {
            let len = if gen >= 5 { 34 } else { 28 };
            let transition = pad_state_transition(&tel.pad_state, slot as usize, &pad);
            let _ = tx.enqueue(
                SessionCommand::Input {
                    bytes: pkt[..len].to_vec(),
                    channel: 0x10 + slot as u8,
                    reliable: true,
                },
                transition,
            );
        }
    });
}

#[allow(clippy::too_many_arguments)]
pub fn send_touch_event(
    event_type: u8,
    pointer_id: u32,
    x: f32,
    y: f32,
    pressure: f32,
    major: f32,
    minor: f32,
    rotation: u16,
) -> i32 {
    with_session(-2, |tx, tel| {
        if tel.feature_flags & 0x01 == 0 {
            return LI_ERR_UNSUPPORTED;
        }
        let mut pkt = [0u8; 36];
        pkt[0..4].copy_from_slice(&32u32.to_be_bytes());
        pkt[4..8].copy_from_slice(&0x5500_0002u32.to_le_bytes());
        pkt[8] = event_type;
        pkt[9] = 0;
        pkt[10..12].copy_from_slice(&rotation.to_le_bytes());
        pkt[12..16].copy_from_slice(&pointer_id.to_le_bytes());
        pkt[16..20].copy_from_slice(&x.to_le_bytes());
        pkt[20..24].copy_from_slice(&y.to_le_bytes());
        pkt[24..28].copy_from_slice(&pressure.to_le_bytes());
        pkt[28..32].copy_from_slice(&major.to_le_bytes());
        pkt[32..36].copy_from_slice(&minor.to_le_bytes());
        let reliable = !matches!(event_type, 0x00 | 0x03); // HOVER or MOVE
        if tx
            .enqueue(
                SessionCommand::Input {
                    bytes: pkt.to_vec(),
                    channel: 4, // CTRL_CHANNEL_TOUCH
                    reliable,
                },
                reliable,
            )
            .is_ok()
        {
            0
        } else {
            -1
        }
    })
}

#[allow(clippy::too_many_arguments)]
pub fn send_pen_event(
    event_type: u8,
    tool_type: u8,
    pen_buttons: u8,
    x: f32,
    y: f32,
    pressure: f32,
    major: f32,
    minor: f32,
    rotation: u16,
    tilt: u8,
) -> i32 {
    with_session(-2, |tx, tel| {
        if tel.feature_flags & 0x01 == 0 {
            return LI_ERR_UNSUPPORTED;
        }
        let buttons_changed = tel
            .pen_buttons
            .lock()
            .map(|prev| *prev != pen_buttons)
            .unwrap_or(true);
        let mut pkt = [0u8; 36];
        pkt[0..4].copy_from_slice(&32u32.to_be_bytes());
        pkt[4..8].copy_from_slice(&0x5500_0003u32.to_le_bytes());
        pkt[8] = event_type;
        pkt[9] = tool_type;
        pkt[10] = pen_buttons;
        pkt[11] = 0;
        pkt[12..16].copy_from_slice(&x.to_le_bytes());
        pkt[16..20].copy_from_slice(&y.to_le_bytes());
        pkt[20..24].copy_from_slice(&pressure.to_le_bytes());
        pkt[24..26].copy_from_slice(&rotation.to_le_bytes());
        pkt[26] = tilt;
        pkt[27] = 0;
        pkt[28..32].copy_from_slice(&major.to_le_bytes());
        pkt[32..36].copy_from_slice(&minor.to_le_bytes());
        let reliable = !matches!(event_type, 0x00 | 0x03) || buttons_changed;
        if tx
            .enqueue(
                SessionCommand::Input {
                    bytes: pkt.to_vec(),
                    channel: 5, // CTRL_CHANNEL_PEN
                    reliable,
                },
                reliable,
            )
            .is_ok()
        {
            if let Ok(mut prev) = tel.pen_buttons.lock() {
                *prev = pen_buttons;
            }
            0
        } else {
            -1
        }
    })
}

pub fn send_controller_arrival(
    controller_number: u8,
    active_mask: u16,
    ctype: u8,
    supported_buttons: u32,
    capabilities: u16,
) -> i32 {
    let slot = controller_number % 16;
    let rc = with_session(-2, |tx, tel| {
        if tel.sunshine {
            let mut pkt = [0u8; 16];
            pkt[0..4].copy_from_slice(&12u32.to_be_bytes());
            pkt[4..8].copy_from_slice(&0x5500_0004u32.to_le_bytes());
            pkt[8] = slot;
            pkt[9] = ctype;
            pkt[10..12].copy_from_slice(&capabilities.to_le_bytes());
            pkt[12..16].copy_from_slice(&supported_buttons.to_le_bytes());
            if tx
                .enqueue(
                    SessionCommand::Input {
                        bytes: pkt.to_vec(),
                        channel: 0x10 + slot,
                        reliable: true,
                    },
                    true,
                )
                .is_err()
            {
                return -1;
            }
        }
        0
    });
    if rc == 0 {
        send_multi_controller(i16::from(slot), active_mask as i16, 0, 0, 0, 0, 0, 0, 0);
    }
    rc
}

pub fn send_controller_touch(
    controller_number: u8,
    event_type: u8,
    pointer_id: u32,
    x: f32,
    y: f32,
    pressure: f32,
) -> i32 {
    let slot = controller_number % 16;
    with_session(-2, |tx, tel| {
        if tel.feature_flags & 0x02 == 0 {
            return LI_ERR_UNSUPPORTED;
        }
        let mut pkt = [0u8; 28];
        pkt[0..4].copy_from_slice(&24u32.to_be_bytes());
        pkt[4..8].copy_from_slice(&0x5500_0005u32.to_le_bytes());
        pkt[8] = slot;
        pkt[9] = event_type;
        pkt[12..16].copy_from_slice(&pointer_id.to_le_bytes());
        pkt[16..20].copy_from_slice(&x.to_le_bytes());
        pkt[20..24].copy_from_slice(&y.to_le_bytes());
        pkt[24..28].copy_from_slice(&pressure.to_le_bytes());
        let reliable = !matches!(event_type, 0x00 | 0x03);
        if tx
            .enqueue(
                SessionCommand::Input {
                    bytes: pkt.to_vec(),
                    channel: 0x10 + slot,
                    reliable,
                },
                reliable,
            )
            .is_ok()
        {
            0
        } else {
            -1
        }
    })
}

pub fn send_controller_motion(
    controller_number: u8,
    motion_type: u8,
    x: f32,
    y: f32,
    z: f32,
) -> i32 {
    if !(1..=2).contains(&motion_type) {
        return -3;
    }
    let slot = controller_number % 16;
    with_session(-2, |tx, tel| {
        if tel.feature_flags & 0x02 == 0 {
            return LI_ERR_UNSUPPORTED;
        }
        let mut pkt = [0u8; 24];
        pkt[0..4].copy_from_slice(&20u32.to_be_bytes());
        pkt[4..8].copy_from_slice(&0x5500_0006u32.to_le_bytes());
        pkt[8] = slot;
        pkt[9] = motion_type;
        pkt[12..16].copy_from_slice(&x.to_le_bytes());
        pkt[16..20].copy_from_slice(&y.to_le_bytes());
        pkt[20..24].copy_from_slice(&z.to_le_bytes());
        // Zero-gyro stop packets must be delivered reliably so host gyro drift halts.
        let reliable = motion_type == 2 && x == 0.0 && y == 0.0 && z == 0.0;
        let cmd = SessionCommand::Input {
            bytes: pkt.to_vec(),
            channel: 0x20 + slot, // CTRL_CHANNEL_SENSOR_BASE + slot
            reliable,
        };
        let sent = if reliable {
            tx.enqueue(cmd, true)
        } else {
            tx.try_send(cmd)
        };
        if sent.is_ok() {
            0
        } else {
            -1
        }
    })
}

pub fn send_controller_battery(
    controller_number: u8,
    battery_state: u8,
    battery_percentage: u8,
) -> i32 {
    let slot = controller_number % 16;
    with_session(-2, |tx, tel| {
        if !tel.sunshine {
            return LI_ERR_UNSUPPORTED;
        }
        let mut pkt = [0u8; 12];
        pkt[0..4].copy_from_slice(&8u32.to_be_bytes());
        pkt[4..8].copy_from_slice(&0x5500_0007u32.to_le_bytes());
        pkt[8] = slot;
        pkt[9] = battery_state;
        pkt[10] = battery_percentage;
        if tx
            .enqueue(
                SessionCommand::Input {
                    bytes: pkt.to_vec(),
                    channel: 0x10 + slot,
                    reliable: true,
                },
                true,
            )
            .is_ok()
        {
            0
        } else {
            -1
        }
    })
}
