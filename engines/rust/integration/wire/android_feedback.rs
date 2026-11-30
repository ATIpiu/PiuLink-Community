use std::slice;

const RUMBLE: i32 = 6;
const HDR: i32 = 8;
const TRIGGER: i32 = 9;
const MOTION: i32 = 10;
const LED: i32 = 11;

#[repr(C)]
#[derive(Default)]
pub struct Feedback {
    pub kind: i32,
    pub controller: u16,
    pub first: u16,
    pub second: u16,
    pub motion_type: u8,
    pub rgb: [u8; 3],
}

#[no_mangle]
pub unsafe extern "C" fn pl_feedback_kind(packet_type: u16, types: *const u16) -> i32 {
    if types.is_null() {
        return -1;
    }
    let types = slice::from_raw_parts(types, 5);
    match types
        .iter()
        .position(|&t| t != u16::MAX && t == packet_type)
    {
        Some(0) => RUMBLE,
        Some(1) => TRIGGER,
        Some(2) => MOTION,
        Some(3) => LED,
        Some(4) => HDR,
        _ => -1,
    }
}

#[no_mangle]
pub extern "C" fn pl_feedback_can_collapse(
    current_kind: i32,
    current_controller: u16,
    next_kind: i32,
    next_controller: u16,
) -> bool {
    if current_kind != next_kind {
        return false;
    }
    match current_kind {
        RUMBLE | TRIGGER | LED => current_controller == next_controller,
        HDR => true,
        _ => false,
    }
}

/// Parse the little-endian body after the one-word ENet control header.
/// Rumble packets have four protocol bytes before their three values.
#[no_mangle]
pub unsafe extern "C" fn pl_feedback_parse(
    kind: i32,
    bytes: *const u8,
    length: usize,
    out: *mut Feedback,
) -> bool {
    if out.is_null() || (bytes.is_null() && length != 0) {
        return false;
    }
    let body = if length == 0 {
        &[]
    } else {
        slice::from_raw_parts(bytes, length)
    };
    let mut value = Feedback {
        kind,
        ..Feedback::default()
    };
    match kind {
        RUMBLE => {
            let p = body.get(4..10);
            let Some(p) = p else { return false };
            value.controller = u16::from_le_bytes([p[0], p[1]]);
            value.first = u16::from_le_bytes([p[2], p[3]]);
            value.second = u16::from_le_bytes([p[4], p[5]]);
        }
        TRIGGER => {
            let Some(p) = body.get(..6) else { return false };
            value.controller = u16::from_le_bytes([p[0], p[1]]);
            value.first = u16::from_le_bytes([p[2], p[3]]);
            value.second = u16::from_le_bytes([p[4], p[5]]);
        }
        MOTION => {
            let Some(p) = body.get(..5) else { return false };
            value.controller = u16::from_le_bytes([p[0], p[1]]);
            value.first = u16::from_le_bytes([p[2], p[3]]);
            value.motion_type = p[4];
        }
        LED => {
            let Some(p) = body.get(..5) else { return false };
            value.controller = u16::from_le_bytes([p[0], p[1]]);
            value.rgb.copy_from_slice(&p[2..5]);
        }
        // The receive thread owns HDR enable/metadata decoding. This queued
        // event intentionally carries no payload and only signals the callback.
        HDR => {}
        _ => return false,
    }
    *out = value;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_runtime_packet_ids_and_parses_feedback() {
        let ids = [0x1401, 0x1402, 0x1403, 0x1404, 0x1405];
        unsafe {
            assert_eq!(pl_feedback_kind(ids[0], ids.as_ptr()), RUMBLE);
            assert_eq!(pl_feedback_kind(ids[4], ids.as_ptr()), HDR);
            assert_eq!(pl_feedback_kind(0xffff, ids.as_ptr()), -1);
            let unused = [0xffff; 5];
            assert_eq!(pl_feedback_kind(0xffff, unused.as_ptr()), -1);
            let payload = [9, 8, 7, 6, 0x34, 0x12, 0x78, 0x56, 0xbc, 0x9a];
            let mut decoded = Feedback::default();
            assert!(pl_feedback_parse(
                RUMBLE,
                payload.as_ptr(),
                payload.len(),
                &mut decoded
            ));
            assert_eq!(
                (decoded.controller, decoded.first, decoded.second),
                (0x1234, 0x5678, 0x9abc)
            );
            assert!(!pl_feedback_parse(
                RUMBLE,
                payload.as_ptr(),
                9,
                &mut decoded
            ));
            assert!(pl_feedback_can_collapse(RUMBLE, 2, RUMBLE, 2));
            assert!(!pl_feedback_can_collapse(RUMBLE, 2, RUMBLE, 3));
            assert!(pl_feedback_can_collapse(HDR, 0, HDR, 0xffff));
            assert!(!pl_feedback_can_collapse(MOTION, 2, MOTION, 2));
            assert!(!pl_feedback_can_collapse(RUMBLE, 2, TRIGGER, 2));
        }
    }

    #[test]
    fn parses_each_feedback_shape_and_rejects_unknown_kind() {
        unsafe {
            let mut decoded = Feedback::default();
            let trigger = [1, 0, 2, 0, 3, 0];
            assert!(pl_feedback_parse(
                TRIGGER,
                trigger.as_ptr(),
                trigger.len(),
                &mut decoded
            ));
            assert_eq!(
                (decoded.controller, decoded.first, decoded.second),
                (1, 2, 3)
            );
            let motion = [4, 0, 5, 0, 6];
            assert!(pl_feedback_parse(
                MOTION,
                motion.as_ptr(),
                motion.len(),
                &mut decoded
            ));
            assert_eq!(
                (decoded.controller, decoded.first, decoded.motion_type),
                (4, 5, 6)
            );
            let led = [7, 0, 11, 12, 13];
            assert!(pl_feedback_parse(
                LED,
                led.as_ptr(),
                led.len(),
                &mut decoded
            ));
            assert_eq!(decoded.rgb, [11, 12, 13]);
            let hdr = [1, 2, 3, 4];
            assert!(pl_feedback_parse(
                HDR,
                hdr.as_ptr(),
                hdr.len(),
                &mut decoded
            ));
            assert!(!pl_feedback_parse(42, std::ptr::null(), 0, &mut decoded));
        }
    }
}
