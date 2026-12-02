use crate::{control::Control, gamepad, keyboard, pointer};
use std::io;

const INPUT_DATA: u16 = 0x0206;
const KEYBOARD: u8 = 2;
const MOUSE: u8 = 3;

pub enum Input {
    Key { code: u8, released: bool, modifiers: u8, flags: u8 },
    Button { button: u8, released: bool },
    Position { x: i32, y: i32, width: i32, height: i32 },
    Relative { x: i32, y: i32 },
    Scroll { amount: i16, horizontal: bool },
    Extension { operation: u32, value: u32 },
    Gamepad { slot: u8, mask: u16, buttons: u16, left: u8, right: u8, axes: [i16; 4] },
}

impl Input {
    pub(crate) fn send(self, control: &mut Control, sunshine: bool, modern: bool) -> io::Result<()> {
        match self {
            Self::Extension { operation, value } => {
                let mut data = [0; 8];
                data[..4].copy_from_slice(&operation.to_le_bytes());
                data[4..].copy_from_slice(&value.to_le_bytes());
                control.send(0x55a0, &data, 0, true)
            }
            Self::Gamepad { slot, mask, buttons, left, right, axes } => {
                let pad = gamepad::Pad { slot: i16::from(slot), mask, buttons: u32::from(buttons), lt: left, rt: right, axes };
                let mut packet = [0; 34];
                let slot = unsafe { gamepad::pl_pad_write(packet.as_mut_ptr(), packet.len(), 7, sunshine, &pad) };
                if slot < 0 { return Err(io::Error::other("Invalid gamepad slot")); }
                control.send(INPUT_DATA, &packet, 16 + slot as u8, true)
            }
            Self::Key { code, released, modifiers, flags } => {
                let mut data = [0; 14];
                keyboard::pl_write_key(&mut data, 0x8000 | u16::from(code), if released { 4 } else { 3 }, modifiers, flags, sunshine);
                control.send(INPUT_DATA, &data, KEYBOARD, true)
            }
            Self::Button { button, released } => {
                let mut data = [0; 9];
                pointer::pl_pointer_button(&mut data, if released { 8 } else { 7 }, button, modern);
                control.send(INPUT_DATA, &data, MOUSE, true)
            }
            Self::Position { x, y, width, height } => {
                let mut data = [0; 18];
                pointer::pl_pointer_absolute(&mut data, x, y, width, height);
                control.send(INPUT_DATA, &data, MOUSE, true)
            }
            Self::Relative { mut x, mut y } => {
                let mut data = [0; 12];
                loop {
                    let more = pointer::pl_pointer_relative(&mut data, &mut x, &mut y, modern);
                    control.send(INPUT_DATA, &data, MOUSE, true)?;
                    if !more { break; }
                }
                Ok(())
            }
            Self::Scroll { amount, horizontal } => {
                if horizontal && sunshine {
                    let mut data = [0; 10];
                    pointer::pl_pointer_hscroll(&mut data, amount);
                    control.send(INPUT_DATA, &data, MOUSE, true)
                } else if !horizontal {
                    let mut data = [0; 14];
                    pointer::pl_pointer_scroll(&mut data, amount, modern);
                    control.send(INPUT_DATA, &data, MOUSE, true)
                } else { Ok(()) }
            }
        }
    }
}
