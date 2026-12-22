use crate::dynlib::DynLib;
use crate::keymap::{
    detect_hotkey, encode_moonlight_key, map_x11_button, x11_keysym_to_vk, x11_state_to_modifiers,
    PlayerHotkey, X11ButtonAction, BUTTON_ACTION_PRESS, BUTTON_ACTION_RELEASE, KEY_ACTION_DOWN,
    KEY_ACTION_UP,
};
use crate::yuv::{compute_video_viewport, normalize_pointer_to_viewport, VideoViewportRect};
use serde::Serialize;
use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CString};
use std::ptr::{null, null_mut};

pub const X11_CANDIDATES: &[&str] = &["libX11.so.6", "libX11.so"];

const Z_PIXMAP: c_int = 2;
const KEY_PRESS: c_int = 2;
const KEY_RELEASE: c_int = 3;
const BUTTON_PRESS: c_int = 4;
const BUTTON_RELEASE: c_int = 5;
const MOTION_NOTIFY: c_int = 6;
const FOCUS_OUT: c_int = 10;
const CONFIGURE_NOTIFY: c_int = 22;
const CLIENT_MESSAGE: c_int = 33;

const KEY_PRESS_MASK: c_long = 1 << 0;
const KEY_RELEASE_MASK: c_long = 1 << 1;
const BUTTON_PRESS_MASK: c_long = 1 << 2;
const BUTTON_RELEASE_MASK: c_long = 1 << 3;
const POINTER_MOTION_MASK: c_long = 1 << 6;
const STRUCTURE_NOTIFY_MASK: c_long = 1 << 17;
const SUBSTRUCTURE_NOTIFY_MASK: c_long = 1 << 19;
const SUBSTRUCTURE_REDIRECT_MASK: c_long = 1 << 20;
const FOCUS_CHANGE_MASK: c_long = 1 << 21;

const GRAB_MODE_ASYNC: c_int = 1;
const CURRENT_TIME: c_ulong = 0;

#[repr(C)]
#[derive(Clone, Copy)]
struct XEventRaw {
    pad: [c_long; 24],
}

#[repr(C)]
struct XKeyEvent {
    r#type: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut c_void,
    window: c_ulong,
    root: c_ulong,
    subwindow: c_ulong,
    time: c_ulong,
    x: c_int,
    y: c_int,
    x_root: c_int,
    y_root: c_int,
    state: c_uint,
    keycode: c_uint,
    same_screen: c_int,
}

#[repr(C)]
struct XButtonEvent {
    r#type: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut c_void,
    window: c_ulong,
    root: c_ulong,
    subwindow: c_ulong,
    time: c_ulong,
    x: c_int,
    y: c_int,
    x_root: c_int,
    y_root: c_int,
    state: c_uint,
    button: c_uint,
    same_screen: c_int,
}

#[repr(C)]
struct XMotionEvent {
    r#type: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut c_void,
    window: c_ulong,
    root: c_ulong,
    subwindow: c_ulong,
    time: c_ulong,
    x: c_int,
    y: c_int,
    x_root: c_int,
    y_root: c_int,
    state: c_uint,
    is_hint: c_char,
    same_screen: c_int,
}

#[repr(C)]
struct XConfigureEvent {
    r#type: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut c_void,
    event: c_ulong,
    window: c_ulong,
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
    border_width: c_int,
    above: c_ulong,
    override_redirect: c_int,
}

#[repr(C)]
struct XClientMessageEvent {
    r#type: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut c_void,
    window: c_ulong,
    message_type: c_ulong,
    format: c_int,
    data: [c_long; 5],
}

type FnXOpenDisplay = unsafe extern "C" fn(*const c_char) -> *mut c_void;
type FnXCloseDisplay = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnXDefaultScreen = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnXRootWindow = unsafe extern "C" fn(*mut c_void, c_int) -> c_ulong;
type FnXDefaultVisual = unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_void;
type FnXDefaultDepth = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type FnXBlackPixel = unsafe extern "C" fn(*mut c_void, c_int) -> c_ulong;
type FnXCreateSimpleWindow = unsafe extern "C" fn(
    *mut c_void,
    c_ulong,
    c_int,
    c_int,
    c_uint,
    c_uint,
    c_uint,
    c_ulong,
    c_ulong,
) -> c_ulong;
type FnXDestroyWindow = unsafe extern "C" fn(*mut c_void, c_ulong) -> c_int;
type FnXStoreName = unsafe extern "C" fn(*mut c_void, c_ulong, *const c_char) -> c_int;
type FnXSelectInput = unsafe extern "C" fn(*mut c_void, c_ulong, c_long) -> c_int;
type FnXMapWindow = unsafe extern "C" fn(*mut c_void, c_ulong) -> c_int;
type FnXFlush = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnXCreateGC = unsafe extern "C" fn(*mut c_void, c_ulong, c_ulong, *mut c_void) -> *mut c_void;
type FnXFreeGC = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;
type FnXCreateImage = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    c_uint,
    c_int,
    c_int,
    *mut c_char,
    c_uint,
    c_uint,
    c_int,
    c_int,
) -> *mut c_void;
type FnXPutImage = unsafe extern "C" fn(
    *mut c_void,
    c_ulong,
    *mut c_void,
    *mut c_void,
    c_int,
    c_int,
    c_int,
    c_int,
    c_uint,
    c_uint,
) -> c_int;
type FnXFree = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnXPending = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnXNextEvent = unsafe extern "C" fn(*mut c_void, *mut XEventRaw) -> c_int;
type FnXLookupKeysym = unsafe extern "C" fn(*mut XKeyEvent, c_int) -> c_ulong;
type FnXInternAtom = unsafe extern "C" fn(*mut c_void, *const c_char, c_int) -> c_ulong;
type FnXSetWMProtocols = unsafe extern "C" fn(*mut c_void, c_ulong, *mut c_ulong, c_int) -> c_int;
type FnXSendEvent =
    unsafe extern "C" fn(*mut c_void, c_ulong, c_int, c_long, *mut XEventRaw) -> c_int;
type FnXGrabPointer = unsafe extern "C" fn(
    *mut c_void,
    c_ulong,
    c_int,
    c_uint,
    c_int,
    c_int,
    c_ulong,
    c_ulong,
    c_ulong,
) -> c_int;
type FnXUngrabPointer = unsafe extern "C" fn(*mut c_void, c_ulong) -> c_int;
type FnXWarpPointer = unsafe extern "C" fn(
    *mut c_void,
    c_ulong,
    c_ulong,
    c_int,
    c_int,
    c_uint,
    c_uint,
    c_int,
    c_int,
) -> c_int;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct X11ProbeReport {
    pub x11_loaded: bool,
    pub soname: Option<String>,
    pub display_available: bool,
    pub error: Option<String>,
}

struct X11Api {
    _lib: DynLib,
    x_open_display: FnXOpenDisplay,
    x_close_display: FnXCloseDisplay,
    x_default_screen: FnXDefaultScreen,
    x_root_window: FnXRootWindow,
    x_default_visual: FnXDefaultVisual,
    x_default_depth: FnXDefaultDepth,
    x_black_pixel: FnXBlackPixel,
    x_create_simple_window: FnXCreateSimpleWindow,
    x_destroy_window: FnXDestroyWindow,
    x_store_name: FnXStoreName,
    x_select_input: FnXSelectInput,
    x_map_window: FnXMapWindow,
    x_flush: FnXFlush,
    x_create_gc: FnXCreateGC,
    x_free_gc: FnXFreeGC,
    x_create_image: FnXCreateImage,
    x_put_image: FnXPutImage,
    x_free: FnXFree,
    x_pending: FnXPending,
    x_next_event: FnXNextEvent,
    x_lookup_keysym: FnXLookupKeysym,
    x_intern_atom: FnXInternAtom,
    x_set_wm_protocols: FnXSetWMProtocols,
    x_send_event: FnXSendEvent,
    x_grab_pointer: FnXGrabPointer,
    x_ungrab_pointer: FnXUngrabPointer,
    x_warp_pointer: FnXWarpPointer,
}

impl X11Api {
    fn load() -> Result<Self, String> {
        let lib = DynLib::open_first(X11_CANDIDATES)?;
        unsafe {
            Ok(Self {
                x_open_display: lib.symbol("XOpenDisplay")?,
                x_close_display: lib.symbol("XCloseDisplay")?,
                x_default_screen: lib.symbol("XDefaultScreen")?,
                x_root_window: lib.symbol("XRootWindow")?,
                x_default_visual: lib.symbol("XDefaultVisual")?,
                x_default_depth: lib.symbol("XDefaultDepth")?,
                x_black_pixel: lib.symbol("XBlackPixel")?,
                x_create_simple_window: lib.symbol("XCreateSimpleWindow")?,
                x_destroy_window: lib.symbol("XDestroyWindow")?,
                x_store_name: lib.symbol("XStoreName")?,
                x_select_input: lib.symbol("XSelectInput")?,
                x_map_window: lib.symbol("XMapWindow")?,
                x_flush: lib.symbol("XFlush")?,
                x_create_gc: lib.symbol("XCreateGC")?,
                x_free_gc: lib.symbol("XFreeGC")?,
                x_create_image: lib.symbol("XCreateImage")?,
                x_put_image: lib.symbol("XPutImage")?,
                x_free: lib.symbol("XFree")?,
                x_pending: lib.symbol("XPending")?,
                x_next_event: lib.symbol("XNextEvent")?,
                x_lookup_keysym: lib.symbol("XLookupKeysym")?,
                x_intern_atom: lib.symbol("XInternAtom")?,
                x_set_wm_protocols: lib.symbol("XSetWMProtocols")?,
                x_send_event: lib.symbol("XSendEvent")?,
                x_grab_pointer: lib.symbol("XGrabPointer")?,
                x_ungrab_pointer: lib.symbol("XUngrabPointer")?,
                x_warp_pointer: lib.symbol("XWarpPointer")?,
                _lib: lib,
            })
        }
    }
}

pub fn probe_x11() -> X11ProbeReport {
    match X11Api::load() {
        Ok(api) => {
            let dpy = unsafe { (api.x_open_display)(null()) };
            let display_available = !dpy.is_null();
            if display_available {
                unsafe {
                    (api.x_close_display)(dpy);
                }
            }
            X11ProbeReport {
                x11_loaded: true,
                soname: Some(api._lib.name().to_string()),
                display_available,
                error: None,
            }
        }
        Err(err) => X11ProbeReport {
            x11_loaded: false,
            soname: None,
            display_available: false,
            error: Some(err),
        },
    }
}

#[derive(Clone, Debug)]
pub enum WindowEvent {
    CloseRequested,
    FocusOut,
    Resized { width: usize, height: usize },
    Hotkey(PlayerHotkey),
    Key {
        vk_moonlight: i16,
        action: i8,
        modifiers: u8,
    },
    MouseButton {
        button: i8,
        action: i8,
        x: i32,
        y: i32,
    },
    MouseAbsolute {
        x: i16,
        y: i16,
        ref_w: i16,
        ref_h: i16,
        win_x: i32,
        win_y: i32,
    },
    MouseRelative {
        dx: i16,
        dy: i16,
    },
    ScrollVertical(i16),
    ScrollHorizontal(i16),
}

pub struct X11Window {
    api: X11Api,
    display: *mut c_void,
    root: c_ulong,
    visual: *mut c_void,
    depth: c_int,
    window: c_ulong,
    gc: *mut c_void,
    wm_delete: c_ulong,
    net_wm_state: c_ulong,
    net_wm_state_fullscreen: c_ulong,
    width: usize,
    height: usize,
    video_width: usize,
    video_height: usize,
    fullscreen: bool,
    relative_mouse: bool,
    pointer_grabbed: bool,
    suppress_next_warp: bool,
}

impl X11Window {
    pub fn open(
        title: &str,
        width: usize,
        height: usize,
        fullscreen: bool,
        desktop_mouse_mode: bool,
    ) -> Result<Self, String> {
        let api = X11Api::load()?;
        let display = unsafe { (api.x_open_display)(null()) };
        if display.is_null() {
            return Err("XOpenDisplay(NULL) failed (check DISPLAY/XAUTHORITY)".to_string());
        }
        let screen = unsafe { (api.x_default_screen)(display) };
        let root = unsafe { (api.x_root_window)(display, screen) };
        let visual = unsafe { (api.x_default_visual)(display, screen) };
        let depth = unsafe { (api.x_default_depth)(display, screen) };
        let black = unsafe { (api.x_black_pixel)(display, screen) };

        let w = width.clamp(320, 7680);
        let h = height.clamp(240, 4320);

        let window = unsafe {
            (api.x_create_simple_window)(
                display,
                root,
                0,
                0,
                w as c_uint,
                h as c_uint,
                0,
                black,
                black,
            )
        };
        if window == 0 {
            unsafe { (api.x_close_display)(display) };
            return Err("XCreateSimpleWindow failed".to_string());
        }

        let c_title = CString::new(title).unwrap_or_else(|_| CString::new("PiuLink").unwrap());
        unsafe {
            (api.x_store_name)(display, window, c_title.as_ptr());
            (api.x_select_input)(
                display,
                window,
                KEY_PRESS_MASK
                    | KEY_RELEASE_MASK
                    | BUTTON_PRESS_MASK
                    | BUTTON_RELEASE_MASK
                    | POINTER_MOTION_MASK
                    | STRUCTURE_NOTIFY_MASK
                    | FOCUS_CHANGE_MASK,
            );
        }

        let wm_delete = intern(&api, display, "WM_DELETE_WINDOW");
        let net_wm_state = intern(&api, display, "_NET_WM_STATE");
        let net_wm_state_fullscreen = intern(&api, display, "_NET_WM_STATE_FULLSCREEN");
        let mut proto = wm_delete;
        unsafe {
            (api.x_set_wm_protocols)(display, window, &mut proto, 1);
        }

        let gc = unsafe { (api.x_create_gc)(display, window, 0, null_mut()) };
        if gc.is_null() {
            unsafe {
                (api.x_destroy_window)(display, window);
                (api.x_close_display)(display);
            }
            return Err("XCreateGC failed".to_string());
        }

        unsafe {
            (api.x_map_window)(display, window);
            (api.x_flush)(display);
        }

        let mut win = Self {
            api,
            display,
            root,
            visual,
            depth,
            window,
            gc,
            wm_delete,
            net_wm_state,
            net_wm_state_fullscreen,
            width: w,
            height: h,
            video_width: w,
            video_height: h,
            fullscreen: false,
            relative_mouse: !desktop_mouse_mode,
            pointer_grabbed: false,
            suppress_next_warp: false,
        };
        if fullscreen {
            win.set_fullscreen(true);
        }
        Ok(win)
    }

    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    pub fn set_video_size(&mut self, width: usize, height: usize) {
        if width > 0 && height > 0 {
            self.video_width = width;
            self.video_height = height;
        }
    }

    pub fn video_viewport(&self) -> VideoViewportRect {
        compute_video_viewport(self.video_width, self.video_height, self.width, self.height)
    }

    pub fn is_fullscreen(&self) -> bool {
        self.fullscreen
    }

    pub fn is_pointer_grabbed(&self) -> bool {
        self.pointer_grabbed
    }

    pub fn set_title(&self, title: &str) {
        if let Ok(c) = CString::new(title) {
            unsafe {
                (self.api.x_store_name)(self.display, self.window, c.as_ptr());
                (self.api.x_flush)(self.display);
            }
        }
    }

    pub fn toggle_fullscreen(&mut self) {
        self.set_fullscreen(!self.fullscreen);
    }

    pub fn set_fullscreen(&mut self, enable: bool) {
        if self.net_wm_state == 0 || self.net_wm_state_fullscreen == 0 {
            return;
        }
        self.fullscreen = enable;
        let mut ev = XEventRaw { pad: [0; 24] };
        let cm = unsafe { &mut *(&mut ev as *mut XEventRaw as *mut XClientMessageEvent) };
        cm.r#type = CLIENT_MESSAGE;
        cm.window = self.window;
        cm.message_type = self.net_wm_state;
        cm.format = 32;
        cm.data[0] = if enable { 1 } else { 0 };
        cm.data[1] = self.net_wm_state_fullscreen as c_long;
        cm.data[2] = 0;
        cm.data[3] = 1; // normal application source
        unsafe {
            (self.api.x_send_event)(
                self.display,
                self.root,
                0,
                SUBSTRUCTURE_REDIRECT_MASK | SUBSTRUCTURE_NOTIFY_MASK,
                &mut ev,
            );
            (self.api.x_flush)(self.display);
        }
    }

    pub fn toggle_mouse_capture(&mut self) {
        self.relative_mouse = !self.relative_mouse;
        if self.relative_mouse {
            self.grab_pointer();
        } else {
            self.ungrab_pointer();
        }
    }

    fn grab_pointer(&mut self) {
        if self.pointer_grabbed {
            return;
        }
        let mask = (BUTTON_PRESS_MASK | BUTTON_RELEASE_MASK | POINTER_MOTION_MASK) as c_uint;
        let rc = unsafe {
            (self.api.x_grab_pointer)(
                self.display,
                self.window,
                1,
                mask,
                GRAB_MODE_ASYNC,
                GRAB_MODE_ASYNC,
                self.window,
                0,
                CURRENT_TIME,
            )
        };
        if rc == 0 {
            self.pointer_grabbed = true;
            self.warp_to_center();
        }
    }

    fn ungrab_pointer(&mut self) {
        if !self.pointer_grabbed {
            return;
        }
        unsafe {
            (self.api.x_ungrab_pointer)(self.display, CURRENT_TIME);
            (self.api.x_flush)(self.display);
        }
        self.pointer_grabbed = false;
    }

    fn warp_to_center(&mut self) {
        let cx = (self.width / 2) as c_int;
        let cy = (self.height / 2) as c_int;
        self.suppress_next_warp = true;
        unsafe {
            (self.api.x_warp_pointer)(self.display, 0, self.window, 0, 0, 0, 0, cx, cy);
            (self.api.x_flush)(self.display);
        }
    }

    /// Blits a tightly-packed BGRX32 frame (`width * height * 4` bytes) onto the window.
    pub fn present_bgrx(&self, bgrx: &[u8], width: usize, height: usize) {
        if width == 0 || height == 0 || bgrx.len() < width * height * 4 {
            return;
        }
        let img = unsafe {
            (self.api.x_create_image)(
                self.display,
                self.visual,
                self.depth as c_uint,
                Z_PIXMAP,
                0,
                bgrx.as_ptr() as *mut c_char,
                width as c_uint,
                height as c_uint,
                32,
                (width * 4) as c_int,
            )
        };
        if img.is_null() {
            return;
        }
        unsafe {
            (self.api.x_put_image)(
                self.display,
                self.window,
                self.gc,
                img,
                0,
                0,
                0,
                0,
                width as c_uint,
                height as c_uint,
            );
            // XFree frees only the XImage header, NOT our Rust slice buffer!
            (self.api.x_free)(img);
            (self.api.x_flush)(self.display);
        }
    }

    /// Drains all pending X11 events without blocking.
    pub fn poll_events(&mut self) -> Vec<WindowEvent> {
        let mut out = Vec::new();
        while unsafe { (self.api.x_pending)(self.display) } > 0 {
            let mut raw = XEventRaw { pad: [0; 24] };
            unsafe {
                (self.api.x_next_event)(self.display, &mut raw);
            }
            let ev_type = unsafe { *(&raw as *const XEventRaw as *const c_int) };
            match ev_type {
                CLIENT_MESSAGE => {
                    let cm = unsafe { &*(&raw as *const XEventRaw as *const XClientMessageEvent) };
                    if cm.data[0] as c_ulong == self.wm_delete {
                        out.push(WindowEvent::CloseRequested);
                    }
                }
                CONFIGURE_NOTIFY => {
                    let ce = unsafe { &*(&raw as *const XEventRaw as *const XConfigureEvent) };
                    let w = (ce.width.max(1)) as usize;
                    let h = (ce.height.max(1)) as usize;
                    if w != self.width || h != self.height {
                        self.width = w;
                        self.height = h;
                        out.push(WindowEvent::Resized {
                            width: w,
                            height: h,
                        });
                    }
                }
                FOCUS_OUT => {
                    self.ungrab_pointer();
                    out.push(WindowEvent::FocusOut);
                }
                KEY_PRESS | KEY_RELEASE => {
                    let ke = unsafe { &mut *(&mut raw as *mut XEventRaw as *mut XKeyEvent) };
                    let keysym = unsafe { (self.api.x_lookup_keysym)(ke, 0) } as u32;
                    let modifiers = x11_state_to_modifiers(ke.state);
                    if ev_type == KEY_PRESS {
                        if let Some(hotkey) = detect_hotkey(keysym, modifiers) {
                            out.push(WindowEvent::Hotkey(hotkey));
                            continue;
                        }
                    }
                    if let Some(vk) = x11_keysym_to_vk(keysym) {
                        out.push(WindowEvent::Key {
                            vk_moonlight: encode_moonlight_key(vk),
                            action: if ev_type == KEY_PRESS {
                                KEY_ACTION_DOWN
                            } else {
                                KEY_ACTION_UP
                            },
                            modifiers,
                        });
                    }
                }
                BUTTON_PRESS | BUTTON_RELEASE => {
                    let be = unsafe { &*(&raw as *const XEventRaw as *const XButtonEvent) };
                    if ev_type == BUTTON_PRESS && self.relative_mouse && !self.pointer_grabbed {
                        self.grab_pointer();
                    }
                    if let Some(mapped) = map_x11_button(be.button) {
                        match mapped {
                            X11ButtonAction::MouseButton(btn) => out.push(WindowEvent::MouseButton {
                                button: btn,
                                action: if ev_type == BUTTON_PRESS {
                                    BUTTON_ACTION_PRESS
                                } else {
                                    BUTTON_ACTION_RELEASE
                                },
                                x: be.x,
                                y: be.y,
                            }),
                            X11ButtonAction::ScrollVertical(delta) if ev_type == BUTTON_PRESS => {
                                out.push(WindowEvent::ScrollVertical(delta));
                            }
                            X11ButtonAction::ScrollHorizontal(delta) if ev_type == BUTTON_PRESS => {
                                out.push(WindowEvent::ScrollHorizontal(delta));
                            }
                            _ => {}
                        }
                    }
                }
                MOTION_NOTIFY => {
                    let me = unsafe { &*(&raw as *const XEventRaw as *const XMotionEvent) };
                    if self.relative_mouse && self.pointer_grabbed {
                        let cx = (self.width / 2) as i32;
                        let cy = (self.height / 2) as i32;
                        if self.suppress_next_warp && me.x == cx && me.y == cy {
                            self.suppress_next_warp = false;
                            continue;
                        }
                        let dx = (me.x - cx).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                        let dy = (me.y - cy).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                        if dx != 0 || dy != 0 {
                            out.push(WindowEvent::MouseRelative { dx, dy });
                            self.warp_to_center();
                        }
                    } else {
                        let (x, y, ref_w, ref_h) = normalize_pointer_to_viewport(
                            me.x,
                            me.y,
                            self.video_viewport(),
                        );
                        out.push(WindowEvent::MouseAbsolute {
                            x,
                            y,
                            ref_w,
                            ref_h,
                            win_x: me.x,
                            win_y: me.y,
                        });
                    }
                }
                _ => {}
            }
        }
        out
    }
}

fn intern(api: &X11Api, display: *mut c_void, name: &str) -> c_ulong {
    let Ok(c) = CString::new(name) else {
        return 0;
    };
    unsafe { (api.x_intern_atom)(display, c.as_ptr(), 0) }
}

impl Drop for X11Window {
    fn drop(&mut self) {
        self.ungrab_pointer();
        unsafe {
            if !self.gc.is_null() {
                (self.api.x_free_gc)(self.display, self.gc);
            }
            if self.window != 0 {
                (self.api.x_destroy_window)(self.display, self.window);
            }
            if !self.display.is_null() {
                (self.api.x_close_display)(self.display);
            }
        }
    }
}
