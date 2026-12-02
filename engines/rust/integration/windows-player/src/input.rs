use crate::{control::Control, gamepad, keyboard, pointer};
use std::io;

const KEYBOARD: u8 = 2;
const MOUSE: u8 = 3;

pub enum Input {
    Key {
        code: u8,
        released: bool,
        modifiers: u8,
        flags: u8,
    },
    Button {
        button: u8,
        released: bool,
    },
    Position {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    },
    Relative {
        x: i32,
        y: i32,
    },
    Scroll {
        amount: i16,
        horizontal: bool,
    },
    Extension {
        operation: u32,
        value: u32,
    },
    Gamepad {
        slot: u8,
        mask: u16,
        buttons: u16,
        left: u8,
        right: u8,
        axes: [i16; 4],
    },
}

impl Input {
    pub(crate) fn send(
        self,
        control: &mut Control,
        sunshine: bool,
        generation: i32,
    ) -> io::Result<()> {
        let modern = generation >= 5;
        match self {
            Self::Extension { operation, value } => {
                let mut data = [0; 8];
                data[..4].copy_from_slice(&operation.to_le_bytes());
                data[4..].copy_from_slice(&value.to_le_bytes());
                control.send_extension(&data)
            }
            Self::Gamepad {
                slot,
                mask,
                buttons,
                left,
                right,
                axes,
            } => {
                let pad = gamepad::Pad {
                    slot: i16::from(slot),
                    mask,
                    buttons: u32::from(buttons),
                    lt: left,
                    rt: right,
                    axes,
                };
                let mut packet = [0; 34];
                let slot = unsafe {
                    gamepad::pl_pad_write(
                        packet.as_mut_ptr(),
                        packet.len(),
                        generation,
                        sunshine,
                        &pad,
                    )
                };
                if slot < 0 {
                    return Err(io::Error::other("Invalid gamepad slot"));
                }
                control.send_input(&packet, 16 + slot as u8)
            }
            Self::Key {
                code,
                released,
                modifiers,
                flags,
            } => {
                let mut data = [0; 14];
                keyboard::pl_write_key(
                    &mut data,
                    0x8000 | u16::from(code),
                    if released { 4 } else { 3 },
                    modifiers,
                    flags,
                    sunshine,
                );
                control.send_input(&data, KEYBOARD)
            }
            Self::Button { button, released } => {
                let mut data = [0; 9];
                pointer::pl_pointer_button(&mut data, if released { 8 } else { 7 }, button, modern);
                control.send_input(&data, MOUSE)
            }
            Self::Position {
                x,
                y,
                width,
                height,
            } => {
                let mut data = [0; 18];
                pointer::pl_pointer_absolute(&mut data, x, y, width, height);
                control.send_input(&data, MOUSE)
            }
            Self::Relative { mut x, mut y } => {
                let mut data = [0; 12];
                loop {
                    let more = pointer::pl_pointer_relative(&mut data, &mut x, &mut y, modern);
                    control.send_input(&data, MOUSE)?;
                    if !more {
                        break;
                    }
                }
                Ok(())
            }
            Self::Scroll { amount, horizontal } => {
                if horizontal && sunshine {
                    let mut data = [0; 10];
                    pointer::pl_pointer_hscroll(&mut data, amount);
                    control.send_input(&data, MOUSE)
                } else if !horizontal {
                    let mut data = [0; 14];
                    if let Some(clicks) = control.scroll_clicks(amount) {
                        pointer::pl_pointer_scroll(&mut data, clicks.signum() as i16 * 120, modern);
                        for _ in 0..clicks.unsigned_abs() {
                            control.send_input(&data, MOUSE)?;
                        }
                        Ok(())
                    } else {
                        pointer::pl_pointer_scroll(&mut data, amount, modern);
                        control.send_input(&data, MOUSE)
                    }
                } else {
                    Ok(())
                }
            }
        }
    }
}
