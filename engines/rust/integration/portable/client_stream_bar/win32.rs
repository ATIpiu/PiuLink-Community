use std::{cell::Cell, ffi::c_void};

#[repr(C)]
pub(super) struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
pub(super) struct BitmapInfo {
    pub size: u32,
    pub width: i32,
    pub height: i32,
    pub planes: u16,
    pub bits_per_pixel: u16,
    pub compression: u32,
    pub image_size: u32,
    pub horizontal_resolution: i32,
    pub vertical_resolution: i32,
    pub colors_used: u32,
    pub important_colors: u32,
    pub first_color: u32,
}

pub(super) type Handle = *mut c_void;
pub(super) type MenuTick = unsafe extern "C" fn(*mut c_void) -> bool;
pub(super) type TimerProc = unsafe extern "system" fn(Handle, u32, usize, u32);

thread_local! {
    pub(super) static MENU_TICK: Cell<Option<(MenuTick, *mut c_void)>> = const { Cell::new(None) };
}

#[repr(C)]
pub(super) struct Point {
    pub x: i32,
    pub y: i32,
}

#[link(name = "gdi32")]
extern "system" {
    pub(super) fn CreateCompatibleDC(dc: Handle) -> Handle;
    pub(super) fn CreateDIBSection(
        dc: Handle,
        info: *const BitmapInfo,
        usage: u32,
        pixels: *mut *mut c_void,
        section: Handle,
        offset: u32,
    ) -> Handle;
    pub(super) fn SelectObject(dc: Handle, object: Handle) -> Handle;
    pub(super) fn GetStockObject(index: i32) -> Handle;
    pub(super) fn SetBkMode(dc: Handle, mode: i32) -> i32;
    pub(super) fn SetTextColor(dc: Handle, color: u32) -> u32;
    pub(super) fn GdiFlush() -> i32;
    pub(super) fn DeleteObject(object: Handle) -> i32;
    pub(super) fn DeleteDC(dc: Handle) -> i32;
}

#[link(name = "user32")]
extern "system" {
    pub(super) fn DrawTextW(
        dc: Handle,
        text: *const u16,
        count: i32,
        rect: *mut Rect,
        format: u32,
    ) -> i32;
    pub(super) fn CreatePopupMenu() -> Handle;
    pub(super) fn DestroyMenu(menu: Handle) -> i32;
    pub(super) fn AppendMenuW(menu: Handle, flags: u32, item: usize, text: *const u16) -> i32;
    pub(super) fn TrackPopupMenuEx(
        menu: Handle,
        flags: u32,
        x: i32,
        y: i32,
        window: Handle,
        params: Handle,
    ) -> u32;
    pub(super) fn GetClientRect(window: Handle, rect: *mut Rect) -> i32;
    pub(super) fn ClientToScreen(window: Handle, point: *mut Point) -> i32;
    pub(super) fn SetForegroundWindow(window: Handle) -> i32;
    pub(super) fn PostMessageW(window: Handle, message: u32, wparam: usize, lparam: isize)
        -> i32;
    pub(super) fn SetTimer(
        window: Handle,
        id: usize,
        interval_ms: u32,
        callback: Option<TimerProc>,
    ) -> usize;
    pub(super) fn KillTimer(window: Handle, id: usize) -> i32;
    pub(super) fn EndMenu() -> i32;
}

pub(super) unsafe extern "system" fn menu_timer_tick(_: Handle, _: u32, _: usize, _: u32) {
    if let Some((tick, context)) = MENU_TICK.get() {
        if !tick(context) {
            EndMenu();
        }
    }
}

pub(super) struct Menu(pub(super) Handle);

impl Menu {
    pub(super) fn new() -> Option<Self> {
        let handle = unsafe { CreatePopupMenu() };
        (!handle.is_null()).then_some(Self(handle))
    }

    pub(super) fn append(&self, flags: u32, item: usize, text: &str) -> bool {
        let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
        unsafe { AppendMenuW(self.0, flags, item, text.as_ptr()) != 0 }
    }

    pub(super) fn submenu(&self, menu: Self, label: &str) {
        // The parent owns an attached submenu and will destroy it.
        if self.append(0x10, menu.0 as usize, label) {
            std::mem::forget(menu);
        }
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        unsafe { DestroyMenu(self.0) };
    }
}
