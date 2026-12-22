use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr;

use windows::core::PCWSTR;
use windows::Win32::Graphics::Gdi::HDC;
use windows::Win32::Graphics::GdiPlus::{
    FillModeAlternate, FontStyleBold, FontStyleRegular, GdipAddPathArc, GdipAddPathLine,
    GdipClosePathFigure, GdipCreateFont, GdipCreateFontFamilyFromName, GdipCreateFromHDC,
    GdipCreateLineBrushFromRect, GdipCreatePath, GdipCreatePen1, GdipCreateSolidFill,
    GdipCreateStringFormat, GdipDeleteBrush, GdipDeleteFont, GdipDeleteFontFamily,
    GdipDeleteGraphics, GdipDeletePath, GdipDeletePen, GdipDeleteStringFormat, GdipDrawLine,
    GdipDrawPath, GdipDrawString, GdipFillEllipse, GdipFillPath, GdipFillRectangle,
    GdipMeasureString,
    GdipSetSmoothingMode, GdipSetStringFormatAlign, GdipSetStringFormatLineAlign,
    GdipSetTextRenderingHint, GpBrush, GpFont, GpFontFamily, GpGraphics, GpLineGradient, GpPath,
    GpPen, GpSolidFill, GpStringFormat, LinearGradientModeVertical, RectF, SmoothingModeAntiAlias,
    StringAlignmentCenter, StringAlignmentNear, TextRenderingHintClearTypeGridFit, UnitPixel,
    WrapModeTileFlipXY,
};

#[derive(Clone, Copy, Debug, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

pub fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub struct Graphics {
    ptr: *mut GpGraphics,
}

impl Graphics {
    pub fn from_hdc(hdc: HDC) -> Option<Self> {
        let mut ptr: *mut GpGraphics = ptr::null_mut();
        unsafe {
            if GdipCreateFromHDC(hdc, &mut ptr) == windows::Win32::Graphics::GdiPlus::Ok
                && !ptr.is_null()
            {
                let _ = GdipSetSmoothingMode(ptr, SmoothingModeAntiAlias);
                let _ = GdipSetTextRenderingHint(ptr, TextRenderingHintClearTypeGridFit);
                Some(Self { ptr })
            } else {
                None
            }
        }
    }

    pub fn fill_rect_solid(&self, rect: Rect, color: u32) {
        unsafe {
            let mut brush: *mut GpSolidFill = ptr::null_mut();
            if GdipCreateSolidFill(color, &mut brush) == windows::Win32::Graphics::GdiPlus::Ok {
                let _ = GdipFillRectangle(
                    self.ptr,
                    brush as *mut GpBrush,
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                );
                let _ = GdipDeleteBrush(brush as *mut GpBrush);
            }
        }
    }

    pub fn fill_rect_vertical_gradient(&self, rect: Rect, top_color: u32, bottom_color: u32) {
        unsafe {
            let r = RectF {
                X: rect.x,
                Y: rect.y,
                Width: rect.w,
                Height: rect.h,
            };
            let mut brush: *mut GpLineGradient = ptr::null_mut();
            if GdipCreateLineBrushFromRect(
                &r,
                top_color,
                bottom_color,
                LinearGradientModeVertical,
                WrapModeTileFlipXY,
                &mut brush,
            ) == windows::Win32::Graphics::GdiPlus::Ok
            {
                let _ = GdipFillRectangle(
                    self.ptr,
                    brush as *mut GpBrush,
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                );
                let _ = GdipDeleteBrush(brush as *mut GpBrush);
            }
        }
    }

    pub fn fill_rounded_rect(&self, rect: Rect, radius: f32, color: u32) {
        let Some(path) = create_round_rect_path(rect, radius) else {
            return;
        };
        unsafe {
            let mut brush: *mut GpSolidFill = ptr::null_mut();
            if GdipCreateSolidFill(color, &mut brush) == windows::Win32::Graphics::GdiPlus::Ok {
                let _ = GdipFillPath(self.ptr, brush as *mut GpBrush, path);
                let _ = GdipDeleteBrush(brush as *mut GpBrush);
            }
            let _ = GdipDeletePath(path);
        }
    }

    pub fn stroke_rounded_rect(&self, rect: Rect, radius: f32, color: u32, width: f32) {
        let Some(path) = create_round_rect_path(rect, radius) else {
            return;
        };
        unsafe {
            let mut pen: *mut GpPen = ptr::null_mut();
            if GdipCreatePen1(color, width, UnitPixel, &mut pen)
                == windows::Win32::Graphics::GdiPlus::Ok
            {
                let _ = GdipDrawPath(self.ptr, pen, path);
                let _ = GdipDeletePen(pen);
            }
            let _ = GdipDeletePath(path);
        }
    }

    pub fn fill_circle(&self, cx: f32, cy: f32, radius: f32, color: u32) {
        unsafe {
            let mut brush: *mut GpSolidFill = ptr::null_mut();
            if GdipCreateSolidFill(color, &mut brush) == windows::Win32::Graphics::GdiPlus::Ok {
                let _ = GdipFillEllipse(
                    self.ptr,
                    brush as *mut GpBrush,
                    cx - radius,
                    cy - radius,
                    radius * 2.0,
                    radius * 2.0,
                );
                let _ = GdipDeleteBrush(brush as *mut GpBrush);
            }
        }
    }

    pub fn draw_text(
        &self,
        text: &str,
        rect: Rect,
        font_family: &str,
        font_size_px: f32,
        bold: bool,
        color: u32,
        center_h: bool,
        center_v: bool,
    ) {
        let wide_family = to_wide(font_family);
        let wide_text = to_wide(text);
        let text_len = wide_text.len().saturating_sub(1) as i32;

        unsafe {
            let mut family: *mut GpFontFamily = ptr::null_mut();
            if GdipCreateFontFamilyFromName(
                PCWSTR(wide_family.as_ptr()),
                ptr::null_mut(),
                &mut family,
            ) != windows::Win32::Graphics::GdiPlus::Ok
                || family.is_null()
            {
                return;
            }

            let style = if bold {
                FontStyleBold.0
            } else {
                FontStyleRegular.0
            };
            let mut font: *mut GpFont = ptr::null_mut();
            if GdipCreateFont(family, font_size_px, style, UnitPixel, &mut font)
                == windows::Win32::Graphics::GdiPlus::Ok
                && !font.is_null()
            {
                let mut fmt: *mut GpStringFormat = ptr::null_mut();
                if GdipCreateStringFormat(0, 0, &mut fmt) == windows::Win32::Graphics::GdiPlus::Ok
                    && !fmt.is_null()
                {
                    let _ = GdipSetStringFormatAlign(
                        fmt,
                        if center_h {
                            StringAlignmentCenter
                        } else {
                            StringAlignmentNear
                        },
                    );
                    let _ = GdipSetStringFormatLineAlign(
                        fmt,
                        if center_v {
                            StringAlignmentCenter
                        } else {
                            StringAlignmentNear
                        },
                    );

                    let mut brush: *mut GpSolidFill = ptr::null_mut();
                    if GdipCreateSolidFill(color, &mut brush)
                        == windows::Win32::Graphics::GdiPlus::Ok
                    {
                        let layout = RectF {
                            X: rect.x,
                            Y: rect.y,
                            Width: rect.w,
                            Height: rect.h,
                        };
                        let _ = GdipDrawString(
                            self.ptr,
                            PCWSTR(wide_text.as_ptr()),
                            text_len,
                            font,
                            &layout,
                            fmt,
                            brush as *mut GpBrush,
                        );
                        let _ = GdipDeleteBrush(brush as *mut GpBrush);
                    }
                    let _ = GdipDeleteStringFormat(fmt);
                }
                let _ = GdipDeleteFont(font);
            }
            let _ = GdipDeleteFontFamily(family);
        }
    }

    pub fn measure_text_width(&self, text: &str, font_family: &str, font_size_px: f32, bold: bool) -> f32 {
        let wide_family = to_wide(font_family);
        let wide_text = to_wide(text);
        let text_len = wide_text.len().saturating_sub(1) as i32;

        unsafe {
            let mut family: *mut GpFontFamily = ptr::null_mut();
            if GdipCreateFontFamilyFromName(
                PCWSTR(wide_family.as_ptr()),
                ptr::null_mut(),
                &mut family,
            ) != windows::Win32::Graphics::GdiPlus::Ok
                || family.is_null()
            {
                return 0.0;
            }

            let style = if bold {
                FontStyleBold.0
            } else {
                FontStyleRegular.0
            };
            let mut width = 0.0;
            let mut font: *mut GpFont = ptr::null_mut();
            if GdipCreateFont(family, font_size_px, style, UnitPixel, &mut font)
                == windows::Win32::Graphics::GdiPlus::Ok
                && !font.is_null()
            {
                let mut fmt: *mut GpStringFormat = ptr::null_mut();
                if GdipCreateStringFormat(0, 0, &mut fmt) == windows::Win32::Graphics::GdiPlus::Ok
                    && !fmt.is_null()
                {
                    let layout = RectF {
                        X: 0.0,
                        Y: 0.0,
                        Width: 2000.0,
                        Height: 200.0,
                    };
                    let mut bound = RectF::default();
                    if GdipMeasureString(
                        self.ptr,
                        PCWSTR(wide_text.as_ptr()),
                        text_len,
                        font,
                        &layout,
                        fmt,
                        &mut bound,
                        ptr::null_mut(),
                        ptr::null_mut(),
                    ) == windows::Win32::Graphics::GdiPlus::Ok
                    {
                        width = bound.Width;
                    }
                    let _ = GdipDeleteStringFormat(fmt);
                }
                let _ = GdipDeleteFont(font);
            }
            let _ = GdipDeleteFontFamily(family);
            width
        }
    }
    pub fn draw_line(&self, x1: f32, y1: f32, x2: f32, y2: f32, color: u32, width: f32) {
        unsafe {
            let mut pen: *mut GpPen = ptr::null_mut();
            if GdipCreatePen1(color, width, UnitPixel, &mut pen) == windows::Win32::Graphics::GdiPlus::Ok {
                let _ = GdipDrawLine(self.ptr, pen, x1, y1, x2, y2);
                let _ = GdipDeletePen(pen);
            }
        }
    }

    pub fn draw_card_glass(&self, rect: Rect, radius: f32, fill: u32, border: u32, highlight: u32, scale: f32) {
        self.fill_rounded_rect(rect, radius, fill);
        // Subtle top specular highlight matching PiuLink Plan B Matte Glass
        let inset = radius.min(rect.w * 0.25);
        self.draw_line(
            rect.x + inset,
            rect.y + 1.0,
            rect.x + rect.w - inset,
            rect.y + 1.0,
            highlight,
            1.0 * scale.max(1.0),
        );
        self.stroke_rounded_rect(rect, radius, border, 1.0 * scale.max(1.0));
    }

    pub fn draw_shield_terminal_icon(&self, x: f32, y: f32, size: f32, accent: u32, surface: u32, scale: f32) {
        let box_rect = Rect::new(x, y, size, size);
        self.fill_rounded_rect(box_rect, 11.0 * scale, surface);
        self.stroke_rounded_rect(box_rect, 11.0 * scale, accent, 1.2 * scale.max(1.0));
        // Terminal ">_" glyph inside icon box
        let cx = x + size * 0.28;
        let cy = y + size * 0.36;
        let cw = size * 0.22;
        let ch = size * 0.28;
        let stroke = 2.0 * scale.max(1.2);
        self.draw_line(cx, cy, cx + cw, cy + ch * 0.5, accent, stroke);
        self.draw_line(cx + cw, cy + ch * 0.5, cx, cy + ch, accent, stroke);
        self.draw_line(
            cx + cw + 4.0 * scale,
            cy + ch,
            x + size * 0.74,
            cy + ch,
            accent,
            stroke,
        );
    }

    pub fn draw_step_badge(&self, x: f32, y: f32, diameter: f32, num: &str, font_family: &str, fg: u32, bg: u32, border: u32, scale: f32) {
        let cx = x + diameter * 0.5;
        let cy = y + diameter * 0.5;
        self.fill_circle(cx, cy, diameter * 0.5, bg);
        self.stroke_rounded_rect(Rect::new(x, y, diameter, diameter), diameter * 0.5, border, 1.0);
        self.draw_text(
            num,
            Rect::new(x, y - 0.5 * scale, diameter, diameter),
            font_family,
            11.0 * scale,
            true,
            fg,
            true,
            true,
        );
    }

    pub fn draw_chip(&self, x: f32, y: f32, h: f32, text: &str, font_family: &str, font_px: f32, fg: u32, bg: u32, border: u32, scale: f32) -> f32 {
        let tw = self.measure_text_width(text, font_family, font_px, false);
        let w = tw + 20.0 * scale;
        let r = Rect::new(x, y, w, h);
        self.fill_rounded_rect(r, 8.0 * scale, bg);
        self.stroke_rounded_rect(r, 8.0 * scale, border, 1.0);
        self.draw_text(text, r, font_family, font_px, false, fg, true, true);
        w
    }
}

impl Drop for Graphics {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                let _ = GdipDeleteGraphics(self.ptr);
            }
        }
    }
}

fn create_round_rect_path(rect: Rect, radius: f32) -> Option<*mut GpPath> {
    if rect.w <= 0.0 || rect.h <= 0.0 {
        return None;
    }
    let max_r = (rect.w.min(rect.h)) * 0.5;
    let r = radius.clamp(0.0, max_r);
    let d = r * 2.0;

    unsafe {
        let mut path: *mut GpPath = ptr::null_mut();
        if GdipCreatePath(FillModeAlternate, &mut path) != windows::Win32::Graphics::GdiPlus::Ok
            || path.is_null()
        {
            return None;
        }
        if r <= 0.5 {
            let _ = GdipAddPathLine(path, rect.x, rect.y, rect.x + rect.w, rect.y);
            let _ = GdipAddPathLine(
                path,
                rect.x + rect.w,
                rect.y,
                rect.x + rect.w,
                rect.y + rect.h,
            );
            let _ = GdipAddPathLine(path, rect.x + rect.w, rect.y + rect.h, rect.x, rect.y + rect.h);
            let _ = GdipAddPathLine(path, rect.x, rect.y + rect.h, rect.x, rect.y);
        } else {
            let _ = GdipAddPathArc(path, rect.x, rect.y, d, d, 180.0, 90.0);
            let _ = GdipAddPathArc(path, rect.x + rect.w - d, rect.y, d, d, 270.0, 90.0);
            let _ = GdipAddPathArc(
                path,
                rect.x + rect.w - d,
                rect.y + rect.h - d,
                d,
                d,
                0.0,
                90.0,
            );
            let _ = GdipAddPathArc(path, rect.x, rect.y + rect.h - d, d, d, 90.0, 90.0);
        }
        let _ = GdipClosePathFigure(path);
        Some(path)
    }
}
