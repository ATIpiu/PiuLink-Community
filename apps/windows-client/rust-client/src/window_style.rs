use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::{
        Dwm::{
            DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
        },
        Gdi::*,
    },
    UI::Input::KeyboardAndMouse::GetActiveWindow,
};

pub type Color = u32;
pub const CANVAS: Color = rgb(241, 245, 244);
pub const WHITE: Color = rgb(255, 255, 255);
pub const INK: Color = rgb(21, 48, 48);
pub const MUTED: Color = rgb(84, 108, 108);
pub const BORDER: Color = rgb(216, 227, 224);
pub const RAIL: Color = rgb(19, 48, 48);
pub const RAIL_LIGHT: Color = rgb(38, 73, 71);
pub const RAIL_MUTED: Color = rgb(180, 208, 200);
pub const HERO: Color = rgb(24, 61, 59);
pub const ACCENT: Color = rgb(151, 238, 195);
pub const PALE: Color = rgb(223, 242, 233);

pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Colors {
    pub high_contrast: bool,
    pub canvas: Color,
    pub card: Color,
    pub ink: Color,
    pub muted: Color,
    pub border: Color,
    pub rail: Color,
    pub rail_text: Color,
    pub rail_light: Color,
    pub rail_muted: Color,
    pub hero: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub selected: Color,
    pub on_selected: Color,
}

impl Colors {
    pub unsafe fn load(dark: bool) -> Self {
        use windows_sys::Win32::UI::{
            Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
            WindowsAndMessaging::{SystemParametersInfoW, SPI_GETHIGHCONTRAST},
        };
        let mut contrast = HIGHCONTRASTW {
            cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        let contrast_on = SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            (&mut contrast as *mut HIGHCONTRASTW).cast(),
            0,
        ) != 0
            && contrast.dwFlags & HCF_HIGHCONTRASTON != 0;
        if contrast_on {
            let window = GetSysColor(COLOR_WINDOW);
            let text = GetSysColor(COLOR_WINDOWTEXT);
            let highlight = GetSysColor(COLOR_HIGHLIGHT);
            let highlight_text = GetSysColor(COLOR_HIGHLIGHTTEXT);
            return Self {
                high_contrast: true,
                canvas: window,
                card: window,
                ink: text,
                muted: text,
                border: text,
                rail: window,
                rail_text: text,
                rail_light: window,
                rail_muted: text,
                hero: window,
                accent: highlight,
                on_accent: highlight_text,
                selected: highlight,
                on_selected: highlight_text,
            };
        }
        let (canvas, card, ink, muted, border, selected) = if dark {
            (
                rgb(19, 32, 34),
                rgb(27, 47, 47),
                rgb(228, 245, 240),
                rgb(172, 200, 193),
                rgb(64, 92, 90),
                rgb(45, 76, 71),
            )
        } else {
            (CANVAS, WHITE, INK, MUTED, BORDER, PALE)
        };
        Self {
            high_contrast: false,
            canvas,
            card,
            ink,
            muted,
            border,
            rail: RAIL,
            rail_text: WHITE,
            rail_light: RAIL_LIGHT,
            rail_muted: RAIL_MUTED,
            hero: HERO,
            accent: ACCENT,
            on_accent: INK,
            selected,
            on_selected: ink,
        }
    }
}

const SYSTEM_CAPTION_COLOR: u32 = u32::MAX;

pub(crate) unsafe fn apply_caption(window: HWND, colors: Colors, dark: bool) {
    caption_attribute(
        window,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        u32::from(dark && !colors.high_contrast),
    );
    for (attribute, color) in [
        (DWMWA_CAPTION_COLOR, colors.rail),
        (DWMWA_TEXT_COLOR, colors.rail_text),
    ] {
        caption_attribute(
            window,
            attribute,
            if colors.high_contrast {
                SYSTEM_CAPTION_COLOR
            } else {
                color
            },
        );
    }
    apply_caption_border(window, colors, GetActiveWindow() == window);
}

pub(crate) unsafe fn apply_caption_border(window: HWND, colors: Colors, active: bool) {
    let color = if colors.high_contrast {
        SYSTEM_CAPTION_COLOR
    } else if active {
        colors.rail_light
    } else {
        colors.rail
    };
    caption_attribute(window, DWMWA_BORDER_COLOR, color);
}

unsafe fn caption_attribute(window: HWND, attribute: i32, value: u32) {
    // Older DWM versions retain their native frame when an attribute is unavailable.
    let _ = DwmSetWindowAttribute(
        window,
        attribute as u32,
        (&value as *const u32).cast(),
        std::mem::size_of_val(&value) as u32,
    );
}

#[derive(Clone, Copy)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Bounds {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn rect(self, dpi: i32) -> RECT {
        let scale = |value| value * dpi / 96;
        RECT {
            left: scale(self.x),
            top: scale(self.y),
            right: scale(self.x + self.w),
            bottom: scale(self.y + self.h),
        }
    }
}

pub struct Fonts {
    pub dpi: i32,
    pub body: HFONT,
    pub emphasis: HFONT,
    pub title: HFONT,
    pub hero: HFONT,
    pub small: HFONT,
}

impl Fonts {
    pub unsafe fn new(dpi: i32) -> Self {
        let face = super::window::wide("Microsoft YaHei UI");
        let make = |height: i32, weight| {
            CreateFontW(
                -(height * dpi / 96),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                DEFAULT_PITCH as u32,
                face.as_ptr(),
            )
        };
        Self {
            dpi,
            body: make(14, FW_NORMAL as i32),
            emphasis: make(15, FW_SEMIBOLD as i32),
            title: make(30, FW_SEMIBOLD as i32),
            hero: make(32, FW_BOLD as i32),
            small: make(12, FW_NORMAL as i32),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for font in [self.body, self.emphasis, self.title, self.hero, self.small] {
            if !font.is_null() {
                unsafe { DeleteObject(font) };
            }
        }
    }
}

pub struct Brushes {
    pub colors: Colors,
    pub canvas: HBRUSH,
    pub card: HBRUSH,
    pub rail: HBRUSH,
    pub hero: HBRUSH,
}

impl Brushes {
    pub unsafe fn new(colors: Colors) -> Self {
        Self {
            colors,
            canvas: CreateSolidBrush(colors.canvas),
            card: CreateSolidBrush(colors.card),
            rail: CreateSolidBrush(colors.rail),
            hero: CreateSolidBrush(colors.hero),
        }
    }
}

impl Drop for Brushes {
    fn drop(&mut self) {
        for brush in [self.canvas, self.card, self.rail, self.hero] {
            if !brush.is_null() {
                unsafe { DeleteObject(brush) };
            }
        }
    }
}

pub unsafe fn rounded(dc: HDC, rect: RECT, radius: i32, color: Color, outline: Option<Color>) {
    let brush = CreateSolidBrush(color);
    let pen = outline.map(|color| CreatePen(PS_SOLID, 1, color));
    let old_brush = SelectObject(dc, brush);
    let old_pen = SelectObject(dc, pen.unwrap_or_else(|| GetStockObject(NULL_PEN)));
    RoundRect(
        dc,
        rect.left,
        rect.top,
        rect.right,
        rect.bottom,
        radius,
        radius,
    );
    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
    if let Some(pen) = pen {
        DeleteObject(pen);
    }
    DeleteObject(brush);
}

pub unsafe fn label(
    dc: HDC,
    mut rect: RECT,
    text: &str,
    font: HFONT,
    color: Color,
    alignment: u32,
) {
    let old = SelectObject(dc, font);
    let prior_mode = SetBkMode(dc, TRANSPARENT as i32);
    let prior_color = SetTextColor(dc, color);
    let value = super::window::wide(text);
    DrawTextW(
        dc,
        value.as_ptr(),
        -1,
        &mut rect,
        alignment | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
    );
    SetTextColor(dc, prior_color);
    SetBkMode(dc, prior_mode);
    SelectObject(dc, old);
}

pub unsafe fn stroke(dc: HDC, from: (i32, i32), to: (i32, i32), weight: i32, color: Color) {
    let pen = CreatePen(PS_SOLID, weight, color);
    let old = SelectObject(dc, pen);
    MoveToEx(dc, from.0, from.1, std::ptr::null_mut());
    LineTo(dc, to.0, to.1);
    SelectObject(dc, old);
    DeleteObject(pen);
}

pub unsafe fn monitor(dc: HDC, bounds: Bounds, dpi: i32, base: Color, screen: Color) {
    let Bounds { x, y, w, h } = bounds;
    let px = |v| v * dpi / 96;
    rounded(dc, bounds.rect(dpi), px(11).max(2), base, Some(screen));
    let edge = (w / 15).max(2);
    rounded(
        dc,
        Bounds::new(x + edge, y + edge, w - edge * 2, h - edge * 2).rect(dpi),
        px(8).max(2),
        screen,
        None,
    );
    stroke(
        dc,
        (px(x + w / 2), px(y + h)),
        (px(x + w / 2), px(y + h + h / 8)),
        px(2).max(1),
        screen,
    );
    stroke(
        dc,
        (px(x + w / 3), px(y + h + h / 8)),
        (px(x + w * 2 / 3), px(y + h + h / 8)),
        px(2).max(1),
        screen,
    );
}
