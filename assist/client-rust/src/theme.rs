//! Plan B Matte Glass theme tokens matching `crates/piulink-matte-ui/src/theme/tokens.rs`.

pub const COLOR_CANVAS_START: u32 = argb(255, 0x16, 0x22, 0x2B); // #16222B
pub const COLOR_CANVAS_END: u32 = argb(255, 0x0E, 0x15, 0x1B); // #0E151B

pub const COLOR_CARD_BG: u32 = argb(255, 0x16, 0x22, 0x2B); // #16222B
pub const COLOR_CARD_SURFACE: u32 = argb(255, 0x1C, 0x2A, 0x33); // #1C2A33
pub const COLOR_BORDER_HAIRLINE: u32 = argb(255, 0x30, 0x41, 0x4D); // #30414D
pub const COLOR_BORDER_ELEVATED: u32 = argb(255, 0x3E, 0x54, 0x63);

pub const COLOR_ACCENT_GLACIER: u32 = argb(255, 0x8E, 0xC5, 0xD0); // #8EC5D0
pub const COLOR_ACCENT_GLACIER_HOVER: u32 = argb(255, 0xA4, 0xD4, 0xDE);
pub const COLOR_ACCENT_GLACIER_PRESSED: u32 = argb(255, 0x77, 0xB2, 0xBE);
pub const COLOR_ON_ACCENT: u32 = argb(255, 0x0F, 0x1C, 0x22); // #0F1C22

pub const COLOR_BTN_DISABLED_BG: u32 = argb(255, 0x21, 0x31, 0x3B);
pub const COLOR_BTN_DISABLED_TEXT: u32 = argb(255, 0x6E, 0x85, 0x94);

pub const COLOR_BTN_SECONDARY_BG: u32 = argb(255, 0x1C, 0x2A, 0x33);
pub const COLOR_BTN_SECONDARY_HOVER: u32 = argb(255, 0x25, 0x36, 0x42);
pub const COLOR_BTN_SECONDARY_PRESSED: u32 = argb(255, 0x15, 0x20, 0x27);

pub const COLOR_TEXT_PRIMARY: u32 = argb(255, 0xF1, 0xF5, 0xF9); // #F1F5F9
pub const COLOR_TEXT_SECONDARY: u32 = argb(255, 0xB8, 0xCB, 0xD9); // #B8CBD9
pub const COLOR_TEXT_MUTED: u32 = argb(255, 0x7E, 0x95, 0xA6); // #7E95A6

pub const COLOR_CHIP_BG: u32 = argb(255, 0x13, 0x1E, 0x26);
pub const COLOR_GLASS_HIGHLIGHT: u32 = argb(24, 0xFF, 0xFF, 0xFF);

pub const COLOR_OK: u32 = argb(255, 0x4A, 0xDE, 0x80); // #4ADE80
pub const COLOR_OK_BG: u32 = argb(255, 0x14, 0x33, 0x26); // #143326
pub const COLOR_OK_BORDER: u32 = argb(255, 0x24, 0x59, 0x40);

pub const COLOR_WARN: u32 = argb(255, 0xFB, 0xBF, 0x24); // #FBBF24
pub const COLOR_WARN_BG: u32 = argb(255, 0x33, 0x2B, 0x14); // #332B14
pub const COLOR_WARN_BORDER: u32 = argb(255, 0x59, 0x4B, 0x22);

pub const COLOR_DANGER: u32 = argb(255, 0xF8, 0x71, 0x71); // #F87171
pub const COLOR_DANGER_BG: u32 = argb(255, 0x38, 0x1C, 0x20); // #381C20
pub const COLOR_DANGER_HOVER: u32 = argb(255, 0x4B, 0x24, 0x2A);
pub const COLOR_DANGER_PRESSED: u32 = argb(255, 0x2B, 0x14, 0x18);
pub const COLOR_DANGER_BORDER: u32 = argb(255, 0x6A, 0x31, 0x39);

pub const COLOR_MODAL_BACKDROP: u32 = argb(208, 0x0A, 0x10, 0x15);

pub const RADIUS_CARD: f32 = 18.0;
pub const RADIUS_MODAL: f32 = 20.0;
pub const RADIUS_BUTTON: f32 = 12.0;

pub const FONT_FAMILY: &str = "Microsoft YaHei UI";

pub const fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}
