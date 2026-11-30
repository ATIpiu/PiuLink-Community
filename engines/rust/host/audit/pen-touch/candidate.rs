#[path = "../../src/pointer_packet.rs"]
mod pointer_packet;
#[path = "../../src/pointer_geometry.rs"]
mod pointer_geometry;

use pointer_geometry::Viewport;
use pointer_packet::{Contact, Packet, IN_CONTACT, IN_RANGE, TOUCH};

fn main() {
    let args: Vec<_> = std::env::args().collect();
    if args[1] == "tilt" {
        let [x, y] = pointer_packet::pen_tilt(args[2].parse().unwrap(), args[3].parse().unwrap());
        println!("{x} {y}");
        return;
    }
    let view = Viewport {
        origin: [340, 16],
        display: [1280, 960],
        desktop: [1900, 1080],
        video: [1280, 960],
    };
    let mut state = Contact::default();
    for (i, token) in args[2].bytes().enumerate() {
        let x = (32 + i) as f32 / 64.0;
        let y = (48 - i) as f32 / 64.0;
        let mut wire = [0; 36];
        wire[4..8].copy_from_slice(&TOUCH.to_le_bytes());
        wire[8] = token - b'0';
        wire[16..20].copy_from_slice(&x.to_le_bytes());
        wire[20..24].copy_from_slice(&y.to_le_bytes());
        let packet = Packet::decode(&wire).unwrap();
        assert!(state.apply(packet.event, view.pointer_pixel(packet.point).unwrap()));
        println!("{} {} {}", state.flags, state.point[0], state.point[1]);
        state.flags &= IN_RANGE | IN_CONTACT;
    }
}
