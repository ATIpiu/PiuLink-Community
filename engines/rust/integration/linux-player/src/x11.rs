use crate::dynlib::DynLib;
use crate::keymap::{
    detect_hotkey, encode_moonlight_key, map_x11_button, x11_keysym_to_vk, x11_state_to_modifiers,
    PlayerHotkey, X11ButtonAction, BUTTON_ACTION_PRESS, BUTTON_ACTION_RELEASE, KEY_ACTION_DOWN,
    KEY_ACTION_UP,
};
use crate::yuv::{
    compute_video_viewport_with_top_bar, compute_zoomed_video_viewport_with_top_bar,
    normalize_pointer_to_zoomed_viewport, VideoViewportRect, ViewportZoom, ZoomedViewportRect,
};
use serde::Serialize;
use std::collections::HashSet;
use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CString};
use std::ptr::{null, null_mut};

pub const X11_CANDIDATES: &[&str] = &["libX11.so.6", "libX11.so"];
pub const XFIXES_CANDIDATES: &[&str] = &["libXfixes.so.3", "libXfixes.so"];

const Z_PIXMAP: c_int = 2;
const KEY_PRESS: c_int = 2;
const KEY_RELEASE: c_int = 3;
const BUTTON_PRESS: c_int = 4;
const BUTTON_RELEASE: c_int = 5;
const MOTION_NOTIFY: c_int = 6;
const FOCUS_IN: c_int = 9;
const FOCUS_OUT: c_int = 10;
const MAP_NOTIFY: c_int = 19;
const CONFIGURE_NOTIFY: c_int = 22;
const SELECTION_NOTIFY: c_int = 31;
const CLIENT_MESSAGE: c_int = 33;

const XA_ATOM: c_ulong = 4;
const PROP_MODE_REPLACE: c_int = 0;
const ANY_PROPERTY_TYPE: c_ulong = 0;
const XDND_VERSION: c_ulong = 5;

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

#[repr(C)]
struct XSelectionEvent {
    r#type: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut c_void,
    requestor: c_ulong,
    selection: c_ulong,
    target: c_ulong,
    property: c_ulong,
    time: c_ulong,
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
type FnXGrabKeyboard = unsafe extern "C" fn(
    *mut c_void,
    c_ulong,
    c_int,
    c_int,
    c_int,
    c_ulong,
) -> c_int;
type FnXUngrabKeyboard = unsafe extern "C" fn(*mut c_void, c_ulong) -> c_int;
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
type FnXChangeProperty = unsafe extern "C" fn(
    *mut c_void,
    c_ulong,
    c_ulong,
    c_ulong,
    c_int,
    c_int,
    *const u8,
    c_int,
) -> c_int;
type FnXConvertSelection = unsafe extern "C" fn(
    *mut c_void,
    c_ulong,
    c_ulong,
    c_ulong,
    c_ulong,
    c_ulong,
) -> c_int;
type FnXGetWindowProperty = unsafe extern "C" fn(
    *mut c_void,
    c_ulong,
    c_ulong,
    c_long,
    c_long,
    c_int,
    c_ulong,
    *mut c_ulong,
    *mut c_int,
    *mut c_ulong,
    *mut c_ulong,
    *mut *mut u8,
) -> c_int;
type FnXTranslateCoordinates = unsafe extern "C" fn(
    *mut c_void,
    c_ulong,
    c_ulong,
    c_int,
    c_int,
    *mut c_int,
    *mut c_int,
    *mut c_ulong,
) -> c_int;
type FnXGetGeometry = unsafe extern "C" fn(
    *mut c_void,
    c_ulong,
    *mut c_ulong,
    *mut c_int,
    *mut c_int,
    *mut c_uint,
    *mut c_uint,
    *mut c_uint,
    *mut c_uint,
) -> c_int;

#[repr(C)]
struct XColor {
    pixel: c_ulong,
    red: u16,
    green: u16,
    blue: u16,
    flags: c_char,
    pad: c_char,
}

type FnXCreateBitmapFromData =
    unsafe extern "C" fn(*mut c_void, c_ulong, *const c_char, c_uint, c_uint) -> c_ulong;
type FnXCreatePixmapCursor = unsafe extern "C" fn(
    *mut c_void,
    c_ulong,
    c_ulong,
    *mut XColor,
    *mut XColor,
    c_uint,
    c_uint,
) -> c_ulong;
type FnXDefineCursor = unsafe extern "C" fn(*mut c_void, c_ulong, c_ulong) -> c_int;
type FnXUndefineCursor = unsafe extern "C" fn(*mut c_void, c_ulong) -> c_int;
type FnXFreeCursor = unsafe extern "C" fn(*mut c_void, c_ulong) -> c_int;
type FnXFreePixmap = unsafe extern "C" fn(*mut c_void, c_ulong) -> c_int;
type FnXChangeActivePointerGrab =
    unsafe extern "C" fn(*mut c_void, c_uint, c_ulong, c_ulong) -> c_int;
type FnXFixesQueryExtension =
    unsafe extern "C" fn(*mut c_void, *mut c_int, *mut c_int) -> c_int;
type FnXFixesHideCursor = unsafe extern "C" fn(*mut c_void, c_ulong);
type FnXFixesShowCursor = unsafe extern "C" fn(*mut c_void, c_ulong);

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
    _xfixes_lib: Option<DynLib>,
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
    x_grab_keyboard: FnXGrabKeyboard,
    x_ungrab_keyboard: FnXUngrabKeyboard,
    x_warp_pointer: FnXWarpPointer,
    x_change_property: FnXChangeProperty,
    x_convert_selection: FnXConvertSelection,
    x_get_window_property: FnXGetWindowProperty,
    x_translate_coordinates: FnXTranslateCoordinates,
    x_get_geometry: Option<FnXGetGeometry>,
    x_create_bitmap_from_data: Option<FnXCreateBitmapFromData>,
    x_create_pixmap_cursor: Option<FnXCreatePixmapCursor>,
    x_define_cursor: Option<FnXDefineCursor>,
    x_undefine_cursor: Option<FnXUndefineCursor>,
    x_free_cursor: Option<FnXFreeCursor>,
    x_free_pixmap: Option<FnXFreePixmap>,
    x_change_active_pointer_grab: Option<FnXChangeActivePointerGrab>,
    xfixes_query_extension: Option<FnXFixesQueryExtension>,
    xfixes_hide_cursor: Option<FnXFixesHideCursor>,
    xfixes_show_cursor: Option<FnXFixesShowCursor>,
}

impl X11Api {
    fn load() -> Result<Self, String> {
        let lib = DynLib::open_first(X11_CANDIDATES)?;
        let xfixes_lib = DynLib::open_first(XFIXES_CANDIDATES).ok();
        unsafe {
            let xfixes_query_extension = xfixes_lib
                .as_ref()
                .and_then(|xf| xf.symbol("XFixesQueryExtension").ok());
            let xfixes_hide_cursor = xfixes_lib
                .as_ref()
                .and_then(|xf| xf.symbol("XFixesHideCursor").ok());
            let xfixes_show_cursor = xfixes_lib
                .as_ref()
                .and_then(|xf| xf.symbol("XFixesShowCursor").ok());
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
                x_grab_keyboard: lib.symbol("XGrabKeyboard")?,
                x_ungrab_keyboard: lib.symbol("XUngrabKeyboard")?,
                x_warp_pointer: lib.symbol("XWarpPointer")?,
                x_change_property: lib.symbol("XChangeProperty")?,
                x_convert_selection: lib.symbol("XConvertSelection")?,
                x_get_window_property: lib.symbol("XGetWindowProperty")?,
                x_translate_coordinates: lib.symbol("XTranslateCoordinates")?,
                x_get_geometry: lib.symbol("XGetGeometry").ok(),
                x_create_bitmap_from_data: lib.symbol("XCreateBitmapFromData").ok(),
                x_create_pixmap_cursor: lib.symbol("XCreatePixmapCursor").ok(),
                x_define_cursor: lib.symbol("XDefineCursor").ok(),
                x_undefine_cursor: lib.symbol("XUndefineCursor").ok(),
                x_free_cursor: lib.symbol("XFreeCursor").ok(),
                x_free_pixmap: lib.symbol("XFreePixmap").ok(),
                x_change_active_pointer_grab: lib.symbol("XChangeActivePointerGrab").ok(),
                xfixes_query_extension,
                xfixes_hide_cursor,
                xfixes_show_cursor,
                _lib: lib,
                _xfixes_lib: xfixes_lib,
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
    ScrollVertical {
        delta: i16,
        x: i32,
        y: i32,
    },
    ScrollHorizontal {
        delta: i16,
        x: i32,
        y: i32,
    },
    FilesDropped {
        paths: Vec<String>,
        drop_nx: f32,
        drop_ny: f32,
    },
}

struct XdndAtoms {
    aware: c_ulong,
    enter: c_ulong,
    position: c_ulong,
    status: c_ulong,
    leave: c_ulong,
    drop: c_ulong,
    finished: c_ulong,
    selection: c_ulong,
    action_copy: c_ulong,
    uri_list: c_ulong,
    data_prop: c_ulong,
}

#[derive(Default)]
struct XdndState {
    source_window: c_ulong,
    has_uri_list: bool,
    last_root_x: i32,
    last_root_y: i32,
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
    xdnd: XdndAtoms,
    xdnd_state: XdndState,
    width: usize,
    height: usize,
    video_width: usize,
    video_height: usize,
    top_bar_height: usize,
    viewport_zoom: ViewportZoom,
    fullscreen: bool,
    desktop_mouse_mode: bool,
    relative_mouse: bool,
    auto_relative_grab: bool,
    auto_capture_escaped: bool,
    remote_cursor_locked: bool,
    pointer_grabbed: bool,
    capture_system_keys: bool,
    keyboard_grabbed: bool,
    has_focus: bool,
    view_only: bool,
    suppress_next_warp: bool,
    consumed_hotkey_keycodes: HashSet<u32>,
    cursor_scale_percent: u16,
    custom_cursor: c_ulong,
    invisible_cursor: c_ulong,
    xfixes_available: bool,
    xfixes_cursor_hidden: bool,
}

impl X11Window {
    pub fn open(
        title: &str,
        width: usize,
        height: usize,
        fullscreen: bool,
        desktop_mouse_mode: bool,
        capture_system_keys: bool,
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

        let c_title = sanitize_x11_title(title);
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
        let xdnd = XdndAtoms {
            aware: intern(&api, display, "XdndAware"),
            enter: intern(&api, display, "XdndEnter"),
            position: intern(&api, display, "XdndPosition"),
            status: intern(&api, display, "XdndStatus"),
            leave: intern(&api, display, "XdndLeave"),
            drop: intern(&api, display, "XdndDrop"),
            finished: intern(&api, display, "XdndFinished"),
            selection: intern(&api, display, "XdndSelection"),
            action_copy: intern(&api, display, "XdndActionCopy"),
            uri_list: intern(&api, display, "text/uri-list"),
            data_prop: intern(&api, display, "PIULINK_XDND_DATA"),
        };
        let mut proto = wm_delete;
        unsafe {
            (api.x_set_wm_protocols)(display, window, &mut proto, 1);
            if xdnd.aware != 0 {
                let version = XDND_VERSION;
                (api.x_change_property)(
                    display,
                    window,
                    xdnd.aware,
                    XA_ATOM,
                    32,
                    PROP_MODE_REPLACE,
                    (&version as *const c_ulong).cast::<u8>(),
                    1,
                );
            }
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

        let xfixes_available = if let (Some(query_ext), Some(_), Some(_)) = (
            api.xfixes_query_extension,
            api.xfixes_hide_cursor,
            api.xfixes_show_cursor,
        ) {
            let mut ev_base: c_int = 0;
            let mut err_base: c_int = 0;
            unsafe { query_ext(display, &mut ev_base, &mut err_base) != 0 }
        } else {
            false
        };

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
            xdnd,
            xdnd_state: XdndState::default(),
            width: w,
            height: h,
            video_width: w,
            video_height: h,
            top_bar_height: 0,
            viewport_zoom: ViewportZoom::default(),
            fullscreen: false,
            desktop_mouse_mode,
            relative_mouse: !desktop_mouse_mode,
            auto_relative_grab: false,
            auto_capture_escaped: false,
            remote_cursor_locked: false,
            pointer_grabbed: false,
            capture_system_keys,
            keyboard_grabbed: false,
            has_focus: true,
            view_only: false,
            suppress_next_warp: false,
            consumed_hotkey_keycodes: HashSet::new(),
            cursor_scale_percent: 100,
            custom_cursor: 0,
            invisible_cursor: 0,
            xfixes_available,
            xfixes_cursor_hidden: false,
        };
        win.invisible_cursor = win.create_invisible_x11_cursor();
        if fullscreen {
            win.set_fullscreen(true);
        }
        if !desktop_mouse_mode {
            let _ = win.grab_pointer();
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

    pub fn set_top_bar_height(&mut self, top_bar_height: usize) {
        self.top_bar_height = top_bar_height;
    }

    pub fn set_viewport_zoom(&mut self, zoom: ViewportZoom) {
        self.viewport_zoom = zoom;
    }

    pub fn viewport_zoom(&self) -> ViewportZoom {
        self.viewport_zoom
    }

    pub fn effective_top_bar_height(&self) -> usize {
        if self.fullscreen {
            0
        } else {
            self.top_bar_height
        }
    }

    pub fn video_viewport(&self) -> VideoViewportRect {
        compute_video_viewport_with_top_bar(
            self.video_width,
            self.video_height,
            self.width,
            self.height,
            self.effective_top_bar_height(),
        )
    }

    pub fn zoomed_video_viewport(&self) -> ZoomedViewportRect {
        compute_zoomed_video_viewport_with_top_bar(
            self.video_width,
            self.video_height,
            self.width,
            self.height,
            self.effective_top_bar_height(),
            self.viewport_zoom.percent(),
        )
    }

    fn drawable_zoomed_viewport(&self) -> ZoomedViewportRect {
        if let Some(get_geom) = self.api.x_get_geometry {
            let mut root_ret: c_ulong = 0;
            let mut x_ret: c_int = 0;
            let mut y_ret: c_int = 0;
            let mut w_ret: c_uint = 0;
            let mut h_ret: c_uint = 0;
            let mut bw_ret: c_uint = 0;
            let mut depth_ret: c_uint = 0;
            let rc = unsafe {
                get_geom(
                    self.display,
                    self.window,
                    &mut root_ret,
                    &mut x_ret,
                    &mut y_ret,
                    &mut w_ret,
                    &mut h_ret,
                    &mut bw_ret,
                    &mut depth_ret,
                )
            };
            if rc != 0 && w_ret > 0 && h_ret > 0 {
                return compute_zoomed_video_viewport_with_top_bar(
                    self.video_width,
                    self.video_height,
                    w_ret as usize,
                    h_ret as usize,
                    self.effective_top_bar_height(),
                    self.viewport_zoom.percent(),
                );
            }
        }
        self.zoomed_video_viewport()
    }

    pub fn is_fullscreen(&self) -> bool {
        self.fullscreen
    }

    pub fn is_pointer_grabbed(&self) -> bool {
        self.pointer_grabbed
    }

    pub fn set_cursor_scale_percent(&mut self, percent: u16) {
        let clamped = percent.clamp(1, 200);
        if self.cursor_scale_percent == clamped && (clamped == 100 || self.custom_cursor != 0) {
            self.sync_scaled_cursor();
            return;
        }
        self.cursor_scale_percent = clamped;
        self.free_custom_cursor();
        self.sync_scaled_cursor();
    }

    fn free_custom_cursor(&mut self) {
        if self.custom_cursor != 0 {
            if !should_hide_local_cursor(self.pointer_grabbed, self.remote_cursor_locked) {
                if let Some(undef) = self.api.x_undefine_cursor {
                    unsafe {
                        undef(self.display, self.window);
                    }
                }
            }
            if let Some(free_cursor) = self.api.x_free_cursor {
                unsafe {
                    free_cursor(self.display, self.custom_cursor);
                }
            }
            self.custom_cursor = 0;
        }
    }

    fn free_invisible_cursor(&mut self) {
        if self.invisible_cursor != 0 {
            if let Some(free_cursor) = self.api.x_free_cursor {
                unsafe {
                    free_cursor(self.display, self.invisible_cursor);
                }
            }
            self.invisible_cursor = 0;
        }
    }

    fn ensure_invisible_cursor(&mut self) -> c_ulong {
        if self.invisible_cursor == 0 {
            self.invisible_cursor = self.create_invisible_x11_cursor();
        }
        self.invisible_cursor
    }

    fn set_xfixes_cursor_hidden(&mut self, hidden: bool) {
        if !self.xfixes_available || self.xfixes_cursor_hidden == hidden {
            return;
        }
        if hidden {
            if let Some(hide_fn) = self.api.xfixes_hide_cursor {
                unsafe {
                    hide_fn(self.display, self.window);
                }
                self.xfixes_cursor_hidden = true;
            }
        } else if let Some(show_fn) = self.api.xfixes_show_cursor {
            unsafe {
                show_fn(self.display, self.window);
            }
            self.xfixes_cursor_hidden = false;
        }
    }

    fn sync_scaled_cursor(&mut self) {
        let hide_local = should_hide_local_cursor(self.pointer_grabbed, self.remote_cursor_locked);
        if hide_local {
            // Wayland + Xwayland only activates `xwl_pointer_warp_emulator` (`zwp_locked_pointer_v1`
            // + `zwp_relative_pointer_v1`) when the X11 cursor is hidden (`xwl_seat->x_cursor == NULL`),
            // i.e. via a 1x1 zero-mask blank Pixmap cursor and/or `XFixesHideCursor`.
            // Never call `XUndefineCursor` here because it restores the parent/root arrow cursor.
            let blank = self.ensure_invisible_cursor();
            if blank != 0 {
                if let Some(define) = self.api.x_define_cursor {
                    unsafe {
                        define(self.display, self.window, blank);
                    }
                }
                if self.pointer_grabbed {
                    if let Some(change_grab) = self.api.x_change_active_pointer_grab {
                        let mask = (BUTTON_PRESS_MASK | BUTTON_RELEASE_MASK | POINTER_MOTION_MASK)
                            as c_uint;
                        unsafe {
                            change_grab(self.display, mask, blank, CURRENT_TIME);
                        }
                    }
                }
            }
            self.set_xfixes_cursor_hidden(true);
            unsafe {
                (self.api.x_flush)(self.display);
            }
            return;
        }

        self.set_xfixes_cursor_hidden(false);
        if self.cursor_scale_percent == 100 {
            if let Some(undef) = self.api.x_undefine_cursor {
                unsafe {
                    undef(self.display, self.window);
                    (self.api.x_flush)(self.display);
                }
            }
            return;
        }
        if self.custom_cursor == 0 {
            self.custom_cursor = self.create_scaled_x11_cursor(self.cursor_scale_percent);
        }
        if self.custom_cursor != 0 {
            if let Some(define) = self.api.x_define_cursor {
                unsafe {
                    define(self.display, self.window, self.custom_cursor);
                    (self.api.x_flush)(self.display);
                }
            }
        }
    }

    fn create_invisible_x11_cursor(&self) -> c_ulong {
        let (width, height, source_bits, mask_bits) = build_invisible_cursor_bitmaps();
        self.create_pixmap_cursor_from_bitmaps(width, height, &source_bits, &mask_bits)
    }

    fn create_scaled_x11_cursor(&self, scale_percent: u16) -> c_ulong {
        let (width, height, source_bits, mask_bits) = build_scaled_cursor_bitmaps(scale_percent);
        self.create_pixmap_cursor_from_bitmaps(width, height, &source_bits, &mask_bits)
    }

    fn create_pixmap_cursor_from_bitmaps(
        &self,
        width: usize,
        height: usize,
        source_bits: &[u8],
        mask_bits: &[u8],
    ) -> c_ulong {
        let (Some(create_bitmap), Some(create_pixmap_cursor), Some(free_pixmap)) = (
            self.api.x_create_bitmap_from_data,
            self.api.x_create_pixmap_cursor,
            self.api.x_free_pixmap,
        ) else {
            return 0;
        };
        let source_pm = unsafe {
            create_bitmap(
                self.display,
                self.window,
                source_bits.as_ptr().cast::<c_char>(),
                width as c_uint,
                height as c_uint,
            )
        };
        if source_pm == 0 {
            return 0;
        }
        let mask_pm = unsafe {
            create_bitmap(
                self.display,
                self.window,
                mask_bits.as_ptr().cast::<c_char>(),
                width as c_uint,
                height as c_uint,
            )
        };
        if mask_pm == 0 {
            unsafe {
                free_pixmap(self.display, source_pm);
            }
            return 0;
        }
        let mut fg = XColor {
            pixel: 0,
            red: u16::MAX,
            green: u16::MAX,
            blue: u16::MAX,
            flags: 0,
            pad: 0,
        };
        let mut bg = XColor {
            pixel: 0,
            red: 0,
            green: 0,
            blue: 0,
            flags: 0,
            pad: 0,
        };
        let cursor = unsafe {
            create_pixmap_cursor(
                self.display,
                source_pm,
                mask_pm,
                &mut fg,
                &mut bg,
                0,
                0,
            )
        };
        unsafe {
            free_pixmap(self.display, source_pm);
            free_pixmap(self.display, mask_pm);
        }
        cursor
    }

    pub fn set_title(&self, title: &str) {
        let c = sanitize_x11_title(title);
        unsafe {
            (self.api.x_store_name)(self.display, self.window, c.as_ptr());
            (self.api.x_flush)(self.display);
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
        self.sync_keyboard_grab();
    }

    pub fn set_view_only(&mut self, view_only: bool) {
        self.view_only = view_only;
        if view_only {
            self.auto_relative_grab = false;
            self.relative_mouse = false;
            self.desktop_mouse_mode = true;
            self.ungrab_pointer();
            self.sync_keyboard_grab();
        } else {
            self.sync_keyboard_grab();
            if self.desktop_mouse_mode
                && self.remote_cursor_locked
                && self.has_focus
                && !self.auto_capture_escaped
                && !self.pointer_grabbed
                && self.grab_pointer()
            {
                self.relative_mouse = true;
                self.auto_relative_grab = true;
            }
        }
    }

    pub fn maybe_recapture_pointer_on_canvas_click(&mut self) {
        if self.view_only || !self.has_focus {
            return;
        }
        if self.desktop_mouse_mode && self.remote_cursor_locked {
            self.auto_capture_escaped = false;
            if !self.pointer_grabbed && self.grab_pointer() {
                self.relative_mouse = true;
                self.auto_relative_grab = true;
            }
        } else if self.relative_mouse && !self.pointer_grabbed {
            let _ = self.grab_pointer();
        }
    }

    pub fn toggle_mouse_capture(&mut self) {
        if self.view_only {
            self.auto_relative_grab = false;
            self.relative_mouse = false;
            self.ungrab_pointer();
            return;
        }
        if self.auto_relative_grab && self.pointer_grabbed {
            // Manual ungrab chord (`Ctrl+Alt+Shift+Z`) while auto-captured by a 3D game:
            // release pointer until the user clicks back inside the stream window.
            self.auto_relative_grab = false;
            self.auto_capture_escaped = true;
            self.relative_mouse = false;
            self.ungrab_pointer();
            return;
        }
        self.auto_capture_escaped = false;
        self.auto_relative_grab = false;
        let want_relative = !self.relative_mouse;
        if want_relative {
            if self.grab_pointer() {
                self.relative_mouse = true;
                self.desktop_mouse_mode = false;
            }
        } else {
            self.relative_mouse = false;
            self.desktop_mouse_mode = true;
            self.ungrab_pointer();
        }
    }

    pub fn set_remote_cursor_shape(&mut self, shape: i32, view_only: bool) {
        self.view_only = view_only;
        let locked = shape == 14;
        self.remote_cursor_locked = locked;
        if !self.desktop_mouse_mode {
            return;
        }
        if locked {
            if self.has_focus && !self.view_only && !self.auto_capture_escaped && !self.pointer_grabbed {
                if self.grab_pointer() {
                    self.relative_mouse = true;
                    self.auto_relative_grab = true;
                }
            }
        } else {
            self.auto_capture_escaped = false;
            if self.auto_relative_grab {
                self.auto_relative_grab = false;
                self.relative_mouse = false;
                self.ungrab_pointer();
            }
        }
        self.sync_scaled_cursor();
    }

    fn maybe_restore_relative_grab(&mut self) {
        if self.pointer_grabbed {
            return;
        }
        if should_grab_relative_pointer(
            self.has_focus,
            self.view_only,
            self.desktop_mouse_mode,
            self.relative_mouse,
            self.remote_cursor_locked,
            self.auto_capture_escaped,
        ) && self.grab_pointer()
        {
            self.relative_mouse = true;
            if self.desktop_mouse_mode && self.remote_cursor_locked {
                self.auto_relative_grab = true;
            }
        }
    }

    fn grab_pointer(&mut self) -> bool {
        if self.pointer_grabbed {
            return true;
        }
        // Hide the X11 cursor BEFORE XGrabPointer + XWarpPointer so Xwayland immediately sees
        // `xwl_seat->x_cursor == NULL` and creates `xwl_pointer_warp_emulator` (`zwp_locked_pointer_v1`).
        let blank = self.ensure_invisible_cursor();
        if blank != 0 {
            if let Some(define) = self.api.x_define_cursor {
                unsafe {
                    define(self.display, self.window, blank);
                }
            }
        }
        self.set_xfixes_cursor_hidden(true);
        unsafe {
            (self.api.x_flush)(self.display);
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
                blank,
                CURRENT_TIME,
            )
        };
        if rc == 0 {
            self.pointer_grabbed = true;
            self.sync_scaled_cursor();
            self.warp_to_center();
            true
        } else {
            self.sync_scaled_cursor();
            false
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
        self.sync_scaled_cursor();
    }

    fn grab_keyboard(&mut self) {
        if self.keyboard_grabbed {
            return;
        }
        let rc = unsafe {
            (self.api.x_grab_keyboard)(
                self.display,
                self.window,
                1,
                GRAB_MODE_ASYNC,
                GRAB_MODE_ASYNC,
                CURRENT_TIME,
            )
        };
        if rc == 0 {
            self.keyboard_grabbed = true;
        }
    }

    fn ungrab_keyboard(&mut self) {
        if !self.keyboard_grabbed {
            return;
        }
        unsafe {
            (self.api.x_ungrab_keyboard)(self.display, CURRENT_TIME);
            (self.api.x_flush)(self.display);
        }
        self.keyboard_grabbed = false;
    }

    fn sync_keyboard_grab(&mut self) {
        if !self.view_only
            && should_grab_system_keys(self.capture_system_keys, self.fullscreen, self.has_focus)
        {
            self.grab_keyboard();
        } else {
            self.ungrab_keyboard();
        }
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
                    } else if cm.message_type == self.xdnd.enter {
                        self.handle_xdnd_enter(cm);
                    } else if cm.message_type == self.xdnd.position {
                        self.handle_xdnd_position(cm);
                    } else if cm.message_type == self.xdnd.leave {
                        self.xdnd_state = XdndState::default();
                    } else if cm.message_type == self.xdnd.drop {
                        self.handle_xdnd_drop(cm);
                    }
                }
                SELECTION_NOTIFY => {
                    let se = unsafe { &*(&raw as *const XEventRaw as *const XSelectionEvent) };
                    if let Some(event) = self.handle_xdnd_selection(se) {
                        out.push(event);
                    }
                }
                MAP_NOTIFY => {
                    self.maybe_restore_relative_grab();
                }
                CONFIGURE_NOTIFY => {
                    let ce = unsafe { &*(&raw as *const XEventRaw as *const XConfigureEvent) };
                    let w = (ce.width.max(1)) as usize;
                    let h = (ce.height.max(1)) as usize;
                    if w != self.width || h != self.height {
                        self.width = w;
                        self.height = h;
                        if self.relative_mouse && self.pointer_grabbed {
                            self.warp_to_center();
                        }
                        out.push(WindowEvent::Resized {
                            width: w,
                            height: h,
                        });
                    }
                    self.maybe_restore_relative_grab();
                }
                FOCUS_IN => {
                    self.has_focus = true;
                    self.sync_keyboard_grab();
                    self.maybe_restore_relative_grab();
                }
                FOCUS_OUT => {
                    self.has_focus = false;
                    self.consumed_hotkey_keycodes.clear();
                    self.ungrab_keyboard();
                    if self.auto_relative_grab {
                        self.auto_relative_grab = false;
                        self.relative_mouse = false;
                    }
                    self.ungrab_pointer();
                    self.sync_scaled_cursor();
                    out.push(WindowEvent::FocusOut);
                }
                KEY_PRESS | KEY_RELEASE => {
                    let ke = unsafe { &mut *(&mut raw as *mut XEventRaw as *mut XKeyEvent) };
                    let keysym = unsafe { (self.api.x_lookup_keysym)(ke, 0) } as u32;
                    let modifiers = x11_state_to_modifiers(ke.state);
                    if let Some(event) = process_x11_key_event(
                        ev_type == KEY_PRESS,
                        ke.keycode,
                        keysym,
                        modifiers,
                        &mut self.consumed_hotkey_keycodes,
                    ) {
                        out.push(event);
                    }
                }
                BUTTON_PRESS | BUTTON_RELEASE => {
                    let be = unsafe { &*(&raw as *const XEventRaw as *const XButtonEvent) };
                    if let Some(event) = process_x11_button_event(
                        ev_type == BUTTON_PRESS,
                        be.button as u32,
                        be.x as i32,
                        be.y as i32,
                    ) {
                        out.push(event);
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
                        let (x, y, ref_w, ref_h) = normalize_pointer_to_zoomed_viewport(
                            me.x,
                            me.y,
                            self.zoomed_video_viewport(),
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

    fn handle_xdnd_enter(&mut self, cm: &XClientMessageEvent) {
        let source = cm.data[0] as c_ulong;
        let more_than_three = (cm.data[1] & 1) != 0;
        let mut has_uri = more_than_three;
        if !has_uri {
            for idx in 2..=4 {
                if cm.data[idx] as c_ulong == self.xdnd.uri_list {
                    has_uri = true;
                    break;
                }
            }
        }
        self.xdnd_state = XdndState {
            source_window: source,
            has_uri_list: has_uri,
            last_root_x: 0,
            last_root_y: 0,
        };
    }

    fn handle_xdnd_position(&mut self, cm: &XClientMessageEvent) {
        let source = cm.data[0] as c_ulong;
        let packed_xy = cm.data[2] as u64;
        self.xdnd_state.source_window = source;
        self.xdnd_state.last_root_x = ((packed_xy >> 16) & 0xFFFF) as i16 as i32;
        self.xdnd_state.last_root_y = (packed_xy & 0xFFFF) as i16 as i32;

        let accepted = self.xdnd_state.has_uri_list;
        let mut reply = XEventRaw { pad: [0; 24] };
        let rcm = unsafe { &mut *(&mut reply as *mut XEventRaw as *mut XClientMessageEvent) };
        rcm.r#type = CLIENT_MESSAGE;
        rcm.window = source;
        rcm.message_type = self.xdnd.status;
        rcm.format = 32;
        rcm.data[0] = self.window as c_long;
        rcm.data[1] = if accepted { 1 } else { 0 };
        rcm.data[2] = 0;
        rcm.data[3] = 0;
        rcm.data[4] = if accepted {
            self.xdnd.action_copy as c_long
        } else {
            0
        };
        unsafe {
            (self.api.x_send_event)(self.display, source, 0, 0, &mut reply);
            (self.api.x_flush)(self.display);
        }
    }

    fn handle_xdnd_drop(&mut self, cm: &XClientMessageEvent) {
        let source = cm.data[0] as c_ulong;
        let time = cm.data[2] as c_ulong;
        self.xdnd_state.source_window = source;
        if !self.xdnd_state.has_uri_list || self.xdnd.selection == 0 || self.xdnd.uri_list == 0 {
            self.send_xdnd_finished(source, false);
            self.xdnd_state = XdndState::default();
            return;
        }
        unsafe {
            (self.api.x_convert_selection)(
                self.display,
                self.xdnd.selection,
                self.xdnd.uri_list,
                self.xdnd.data_prop,
                self.window,
                time,
            );
            (self.api.x_flush)(self.display);
        }
    }

    fn handle_xdnd_selection(&mut self, se: &XSelectionEvent) -> Option<WindowEvent> {
        if se.selection != self.xdnd.selection {
            return None;
        }
        let source = self.xdnd_state.source_window;
        if se.property == 0 {
            self.send_xdnd_finished(source, false);
            self.xdnd_state = XdndState::default();
            return None;
        }
        const MAX_XDND_BYTES: usize = 4 * 1024 * 1024;
        let mut raw_bytes: Vec<u8> = Vec::new();
        let mut long_offset: c_long = 0;
        let mut truncated = false;
        loop {
            let mut actual_type: c_ulong = 0;
            let mut actual_format: c_int = 0;
            let mut nitems: c_ulong = 0;
            let mut bytes_after: c_ulong = 0;
            let mut prop_ptr: *mut u8 = null_mut();
            let rc = unsafe {
                (self.api.x_get_window_property)(
                    self.display,
                    self.window,
                    se.property,
                    long_offset,
                    16 * 1024,
                    0,
                    ANY_PROPERTY_TYPE,
                    &mut actual_type,
                    &mut actual_format,
                    &mut nitems,
                    &mut bytes_after,
                    &mut prop_ptr,
                )
            };
            if rc != 0 || prop_ptr.is_null() || actual_format != 8 || nitems == 0 {
                if !prop_ptr.is_null() {
                    unsafe { (self.api.x_free)(prop_ptr.cast()) };
                }
                break;
            }
            let chunk = unsafe { std::slice::from_raw_parts(prop_ptr, nitems as usize) };
            if raw_bytes.len().saturating_add(chunk.len()) > MAX_XDND_BYTES {
                truncated = true;
                unsafe { (self.api.x_free)(prop_ptr.cast()) };
                break;
            }
            raw_bytes.extend_from_slice(chunk);
            unsafe { (self.api.x_free)(prop_ptr.cast()) };
            if bytes_after == 0 {
                break;
            }
            let advance = (nitems as usize) / 4;
            if advance == 0 {
                truncated = true;
                break;
            }
            long_offset = long_offset.saturating_add(advance as c_long);
        }
        // Delete the transfer property now that we finished reading all chunks.
        {
            let mut actual_type: c_ulong = 0;
            let mut actual_format: c_int = 0;
            let mut nitems: c_ulong = 0;
            let mut bytes_after: c_ulong = 0;
            let mut prop_ptr: *mut u8 = null_mut();
            let _ = unsafe {
                (self.api.x_get_window_property)(
                    self.display,
                    self.window,
                    se.property,
                    0,
                    0,
                    1,
                    ANY_PROPERTY_TYPE,
                    &mut actual_type,
                    &mut actual_format,
                    &mut nitems,
                    &mut bytes_after,
                    &mut prop_ptr,
                )
            };
            if !prop_ptr.is_null() {
                unsafe { (self.api.x_free)(prop_ptr.cast()) };
            }
        }
        let paths = if !truncated && !raw_bytes.is_empty() {
            let text = String::from_utf8_lossy(&raw_bytes);
            parse_xdnd_uri_list(&text)
        } else {
            Vec::new()
        };

        let mut win_x: c_int = 0;
        let mut win_y: c_int = 0;
        let mut child: c_ulong = 0;
        unsafe {
            (self.api.x_translate_coordinates)(
                self.display,
                self.root,
                self.window,
                self.xdnd_state.last_root_x,
                self.xdnd_state.last_root_y,
                &mut win_x,
                &mut win_y,
                &mut child,
            );
        }
        let (drop_nx, drop_ny) =
            normalize_drop_to_zoomed_viewport(win_x, win_y, self.drawable_zoomed_viewport());
        let accepted = !paths.is_empty();
        self.send_xdnd_finished(source, accepted);
        self.xdnd_state = XdndState::default();
        accepted.then_some(WindowEvent::FilesDropped {
            paths,
            drop_nx,
            drop_ny,
        })
    }

    fn send_xdnd_finished(&self, source: c_ulong, accepted: bool) {
        if source == 0 || self.xdnd.finished == 0 {
            return;
        }
        let mut reply = XEventRaw { pad: [0; 24] };
        let rcm = unsafe { &mut *(&mut reply as *mut XEventRaw as *mut XClientMessageEvent) };
        rcm.r#type = CLIENT_MESSAGE;
        rcm.window = source;
        rcm.message_type = self.xdnd.finished;
        rcm.format = 32;
        rcm.data[0] = self.window as c_long;
        rcm.data[1] = if accepted { 1 } else { 0 };
        rcm.data[2] = if accepted {
            self.xdnd.action_copy as c_long
        } else {
            0
        };
        unsafe {
            (self.api.x_send_event)(self.display, source, 0, 0, &mut reply);
            (self.api.x_flush)(self.display);
        }
    }
}

fn sanitize_x11_title(title: &str) -> CString {
    let cleaned: String = title.chars().filter(|&c| c != '\0').collect();
    let effective = if cleaned.trim().is_empty() {
        "PiuLink"
    } else {
        cleaned.as_str()
    };
    CString::new(effective).unwrap_or_else(|_| CString::new("PiuLink").expect("static fallback"))
}

pub fn normalize_drop_to_viewport(
    win_x: i32,
    win_y: i32,
    vp: VideoViewportRect,
) -> (f32, f32) {
    let w = vp.fit_w.max(1) as f32;
    let h = vp.fit_h.max(1) as f32;
    let nx = ((win_x - vp.off_x as i32) as f32 / w).clamp(0.0, 1.0);
    let ny = ((win_y - vp.off_y as i32) as f32 / h).clamp(0.0, 1.0);
    (nx, ny)
}

pub fn normalize_drop_to_zoomed_viewport(
    win_x: i32,
    win_y: i32,
    zvp: ZoomedViewportRect,
) -> (f32, f32) {
    let w = zvp.virt_w.max(1) as f32;
    let h = zvp.virt_h.max(1) as f32;
    let nx = ((win_x - zvp.virt_off_x) as f32 / w).clamp(0.0, 1.0);
    let ny = ((win_y - zvp.virt_off_y) as f32 / h).clamp(0.0, 1.0);
    (nx, ny)
}

pub fn parse_xdnd_uri_list_paths(raw: &str) -> Vec<std::path::PathBuf> {
    let mut paths = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let rest = if let Some(r) = trimmed.strip_prefix("file://localhost") {
            r
        } else if let Some(r) = trimmed.strip_prefix("file://") {
            r
        } else {
            continue;
        };
        let bytes = percent_decode_uri_bytes(rest);
        if bytes.is_empty() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            paths.push(std::path::PathBuf::from(std::ffi::OsStr::from_bytes(&bytes)));
        }
        #[cfg(not(unix))]
        {
            paths.push(std::path::PathBuf::from(
                String::from_utf8_lossy(&bytes).into_owned(),
            ));
        }
    }
    paths
}

pub fn parse_xdnd_uri_list(raw: &str) -> Vec<String> {
    let mut paths = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let rest = if let Some(r) = trimmed.strip_prefix("file://localhost") {
            r
        } else if let Some(r) = trimmed.strip_prefix("file://") {
            r
        } else {
            continue;
        };
        let decoded = percent_decode_uri(rest);
        if !decoded.is_empty() {
            paths.push(decoded);
        }
    }
    paths
}

fn percent_decode_uri_bytes(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn percent_decode_uri(input: &str) -> String {
    let bytes = percent_decode_uri_bytes(input);
    String::from_utf8_lossy(&bytes).into_owned()
}

fn intern(api: &X11Api, display: *mut c_void, name: &str) -> c_ulong {
    let Ok(c) = CString::new(name) else {
        return 0;
    };
    unsafe { (api.x_intern_atom)(display, c.as_ptr(), 0) }
}

impl Drop for X11Window {
    fn drop(&mut self) {
        self.ungrab_keyboard();
        self.ungrab_pointer();
        self.set_xfixes_cursor_hidden(false);
        self.free_custom_cursor();
        self.free_invisible_cursor();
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

pub fn should_grab_system_keys(capture_system_keys: bool, fullscreen: bool, has_focus: bool) -> bool {
    capture_system_keys && fullscreen && has_focus
}

/// Returns `true` when the local X11/Xwayland cursor must be hidden (so Xwayland activates
/// `zwp_locked_pointer_v1` instead of confining a visible cursor inside window bounds).
pub fn should_hide_local_cursor(pointer_grabbed: bool, remote_cursor_locked: bool) -> bool {
    pointer_grabbed || remote_cursor_locked
}

/// Determines whether `X11Window` should automatically grab/re-grab the pointer in relative mode
/// upon window mapping or `FOCUS_IN` (covering `--relative-mouse` startup, manual `Ctrl+Alt+Shift+Z`
/// capture after `Alt+Tab`, and 3D game `shape == 14` remote cursor lock).
pub fn should_grab_relative_pointer(
    has_focus: bool,
    view_only: bool,
    desktop_mouse_mode: bool,
    relative_mouse: bool,
    remote_cursor_locked: bool,
    auto_capture_escaped: bool,
) -> bool {
    if !has_focus || view_only {
        return false;
    }
    if !desktop_mouse_mode || relative_mouse {
        return true;
    }
    remote_cursor_locked && !auto_capture_escaped
}

/// Builds a 1x1 completely transparent (`mask = 0`) X11 cursor bitmap `(width, height, source, mask)`
/// so Xwayland sets `xwl_seat->x_cursor == NULL` and activates `zwp_locked_pointer_v1`.
pub fn build_invisible_cursor_bitmaps() -> (usize, usize, Vec<u8>, Vec<u8>) {
    (1, 1, vec![0u8], vec![0u8])
}

/// Computes the scaled X11 cursor bitmap dimension in pixels (`1..=48`) for a `1..=200` percent scale.
pub fn cursor_size_px_for_scale(scale_percent: u16) -> usize {
    let clamped = scale_percent.clamp(1, 200) as f32;
    ((24.0 * clamped / 100.0).round() as usize).max(1)
}

fn point_in_cursor_arrow(nx: f32, ny: f32) -> bool {
    // Classic crisp top-left pointer arrow polygon normalized to [0, 1] x [0, 1].
    const POLY: &[(f32, f32)] = &[
        (0.0, 0.0),
        (0.0, 0.85),
        (0.22, 0.65),
        (0.38, 0.96),
        (0.50, 0.90),
        (0.34, 0.59),
        (0.62, 0.59),
    ];
    let mut inside = false;
    let mut j = POLY.len() - 1;
    for i in 0..POLY.len() {
        let (xi, yi) = POLY[i];
        let (xj, yj) = POLY[j];
        let crosses = (yi > ny) != (yj > ny);
        if crosses {
            let x_intersect = (xj - xi) * (ny - yi) / (yj - yi) + xi;
            if nx < x_intersect {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

/// Builds LSB-first X11 bitmap data `(width, height, source_bits, mask_bits)` for a crisp scaled
/// arrow cursor (down to a 1x1 px dot at 1%).
pub fn build_scaled_cursor_bitmaps(scale_percent: u16) -> (usize, usize, Vec<u8>, Vec<u8>) {
    let size = cursor_size_px_for_scale(scale_percent);
    let stride = (size + 7) / 8;
    let mut source = vec![0u8; stride * size];
    let mut mask = vec![0u8; stride * size];

    if size == 1 {
        source[0] = 0x01;
        mask[0] = 0x01;
        return (1, 1, source, mask);
    }

    let mut interior = vec![false; size * size];
    let denom = size as f32;
    for y in 0..size {
        for x in 0..size {
            let nx = (x as f32 + 0.5) / denom;
            let ny = (y as f32 + 0.5) / denom;
            if point_in_cursor_arrow(nx, ny) {
                interior[y * size + x] = true;
            }
        }
    }
    // Always keep the hotspot pixel visible so tiny scales (e.g. 2-4 px) remain legible.
    interior[0] = true;

    for y in 0..size {
        for x in 0..size {
            let is_fg = interior[y * size + x];
            let mut is_mask = is_fg;
            if !is_mask {
                let y_min = y.saturating_sub(1);
                let y_max = (y + 1).min(size - 1);
                let x_min = x.saturating_sub(1);
                let x_max = (x + 1).min(size - 1);
                'outline: for ny in y_min..=y_max {
                    for nx in x_min..=x_max {
                        if interior[ny * size + nx] {
                            is_mask = true;
                            break 'outline;
                        }
                    }
                }
            }
            let byte_idx = y * stride + (x / 8);
            let bit = 1u8 << (x % 8);
            if is_fg {
                source[byte_idx] |= bit;
            }
            if is_mask {
                mask[byte_idx] |= bit;
            }
        }
    }

    (size, size, source, mask)
}

/// Classifies an X11 `KeyPress`/`KeyRelease` event, tracking consumed local hotkey keycodes so
/// their paired `KeyRelease` is swallowed instead of leaking an unpaired `KEY_ACTION_UP` to the
/// remote host (even if modifiers were released first).
pub fn process_x11_key_event(
    is_press: bool,
    keycode: u32,
    keysym: u32,
    modifiers: u8,
    consumed_hotkey_keycodes: &mut HashSet<u32>,
) -> Option<WindowEvent> {
    if is_press {
        if let Some(hotkey) = detect_hotkey(keysym, modifiers) {
            consumed_hotkey_keycodes.insert(keycode);
            return Some(WindowEvent::Hotkey(hotkey));
        }
        consumed_hotkey_keycodes.remove(&keycode);
    } else if consumed_hotkey_keycodes.remove(&keycode) {
        return None;
    }
    let vk = x11_keysym_to_vk(keysym)?;
    Some(WindowEvent::Key {
        vk_moonlight: encode_moonlight_key(vk),
        action: if is_press {
            KEY_ACTION_DOWN
        } else {
            KEY_ACTION_UP
        },
        modifiers,
    })
}

/// Translates an X11 `ButtonPress`/`ButtonRelease` event into a `WindowEvent`, preserving
/// window-relative `(x, y)` pointer coordinates on both mouse button and wheel events.
pub fn process_x11_button_event(
    is_press: bool,
    button: u32,
    x: i32,
    y: i32,
) -> Option<WindowEvent> {
    match map_x11_button(button)? {
        X11ButtonAction::MouseButton(btn) => Some(WindowEvent::MouseButton {
            button: btn,
            action: if is_press {
                BUTTON_ACTION_PRESS
            } else {
                BUTTON_ACTION_RELEASE
            },
            x,
            y,
        }),
        X11ButtonAction::ScrollVertical(delta) if is_press => {
            Some(WindowEvent::ScrollVertical { delta, x, y })
        }
        X11ButtonAction::ScrollHorizontal(delta) if is_press => {
            Some(WindowEvent::ScrollHorizontal { delta, x, y })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::{MODIFIER_ALT, MODIFIER_CTRL, MODIFIER_SHIFT};

    #[test]
    fn x11_wheel_events_carry_pointer_coordinates_and_ignore_release() {
        match process_x11_button_event(true, 4, 320, 18) {
            Some(WindowEvent::ScrollVertical { delta: 120, x: 320, y: 18 }) => {}
            other => panic!("expected ScrollVertical with coords, got {other:?}"),
        }
        match process_x11_button_event(true, 5, 640, 400) {
            Some(WindowEvent::ScrollVertical { delta: -120, x: 640, y: 400 }) => {}
            other => panic!("expected ScrollVertical(-120) with coords, got {other:?}"),
        }
        match process_x11_button_event(true, 6, 128, 22) {
            Some(WindowEvent::ScrollHorizontal { delta: -120, x: 128, y: 22 }) => {}
            other => panic!("expected ScrollHorizontal(-120) with coords, got {other:?}"),
        }
        match process_x11_button_event(true, 7, 512, 300) {
            Some(WindowEvent::ScrollHorizontal { delta: 120, x: 512, y: 300 }) => {}
            other => panic!("expected ScrollHorizontal(120) with coords, got {other:?}"),
        }
        // Wheel button releases are ignored.
        assert!(process_x11_button_event(false, 4, 320, 18).is_none());
        assert!(process_x11_button_event(false, 6, 128, 22).is_none());
    }

    #[test]
    fn consumed_local_zoom_hotkey_swallows_paired_key_release() {
        let chord = MODIFIER_CTRL | MODIFIER_ALT | MODIFIER_SHIFT;
        let mut consumed = HashSet::new();

        // Ctrl+Alt+Shift+= (ZoomIn): press emits Hotkey, release is swallowed even if Shift released first.
        match process_x11_key_event(true, 21, b'+' as u32, chord, &mut consumed) {
            Some(WindowEvent::Hotkey(PlayerHotkey::ZoomIn)) => {}
            other => panic!("expected ZoomIn hotkey, got {other:?}"),
        }
        assert!(consumed.contains(&21));
        assert!(process_x11_key_event(false, 21, b'=' as u32, 0, &mut consumed).is_none());
        assert!(!consumed.contains(&21));

        // Ctrl+Alt+Shift+- (ZoomOut) and Ctrl+Alt+Shift+0 (ZoomReset) also swallow their releases.
        match process_x11_key_event(true, 20, b'-' as u32, chord, &mut consumed) {
            Some(WindowEvent::Hotkey(PlayerHotkey::ZoomOut)) => {}
            other => panic!("expected ZoomOut hotkey, got {other:?}"),
        }
        assert!(process_x11_key_event(false, 20, b'-' as u32, chord, &mut consumed).is_none());

        match process_x11_key_event(true, 19, b'0' as u32, chord, &mut consumed) {
            Some(WindowEvent::Hotkey(PlayerHotkey::ZoomReset)) => {}
            other => panic!("expected ZoomReset hotkey, got {other:?}"),
        }
        assert!(process_x11_key_event(false, 19, b')' as u32, 0, &mut consumed).is_none());

        // Subsequent normal press/release of the same keycode forwards both DOWN and UP normally.
        match process_x11_key_event(true, 21, b'=' as u32, 0, &mut consumed) {
            Some(WindowEvent::Key {
                action: KEY_ACTION_DOWN,
                ..
            }) => {}
            other => panic!("expected normal Key DOWN, got {other:?}"),
        }
        match process_x11_key_event(false, 21, b'=' as u32, 0, &mut consumed) {
            Some(WindowEvent::Key {
                action: KEY_ACTION_UP,
                ..
            }) => {}
            other => panic!("expected normal Key UP, got {other:?}"),
        }
    }

    #[test]
    fn should_grab_system_keys_requires_all_conditions() {
        assert!(should_grab_system_keys(true, true, true));
        assert!(!should_grab_system_keys(false, true, true));
        assert!(!should_grab_system_keys(true, false, true));
        assert!(!should_grab_system_keys(true, true, false));
    }

    #[test]
    fn parse_xdnd_uri_list_decodes_file_urls_and_skips_comments() {
        let raw = "# comment\r\nfile:///home/user/My%20File.txt\r\nfile://localhost/tmp/a%2Bb.png\r\nhttps://example.com/ignored\r\n";
        let paths = parse_xdnd_uri_list(raw);
        assert_eq!(paths, vec!["/home/user/My File.txt", "/tmp/a+b.png"]);
    }

    #[test]
    fn normalize_drop_to_viewport_clamps_within_letterbox() {
        let vp = VideoViewportRect {
            off_x: 100,
            off_y: 50,
            fit_w: 800,
            fit_h: 400,
        };
        assert_eq!(normalize_drop_to_viewport(500, 250, vp), (0.5, 0.5));
        assert_eq!(normalize_drop_to_viewport(0, 0, vp), (0.0, 0.0));
        assert_eq!(normalize_drop_to_viewport(1200, 900, vp), (1.0, 1.0));

        // At 200% zoom on 1280x720, window (0,0) maps to (0.25, 0.25) and center (640,360) maps to (0.5, 0.5)
        let zvp = compute_zoomed_video_viewport_with_top_bar(1920, 1080, 1280, 720, 0, 200);
        assert_eq!(normalize_drop_to_zoomed_viewport(0, 0, zvp), (0.25, 0.25));
        assert_eq!(normalize_drop_to_zoomed_viewport(640, 360, zvp), (0.5, 0.5));
    }

    #[test]
    fn sanitize_title_strips_nul_bytes_and_percent_decode_handles_non_utf8() {
        let title = sanitize_x11_title("PiuLink\0 — Host");
        assert_eq!(title.to_str().unwrap(), "PiuLink — Host");
        let empty = sanitize_x11_title("\0\0");
        assert_eq!(empty.to_str().unwrap(), "PiuLink");

        let decoded = parse_xdnd_uri_list("file:///tmp/my%20file_%FF.txt\n");
        assert_eq!(decoded.len(), 1);
        assert!(decoded[0].starts_with("/tmp/my file_"));
        assert!(!decoded[0].contains("%20"));
        assert_eq!(
            percent_decode_uri_bytes("/tmp/a%20%FF"),
            b"/tmp/a \xFF"
        );
    }

    #[test]
    fn scaled_cursor_bitmap_supports_1_to_200_percent() {
        assert_eq!(cursor_size_px_for_scale(0), 1);
        assert_eq!(cursor_size_px_for_scale(1), 1);
        assert_eq!(cursor_size_px_for_scale(50), 12);
        assert_eq!(cursor_size_px_for_scale(100), 24);
        assert_eq!(cursor_size_px_for_scale(200), 48);

        let (w1, h1, src1, mask1) = build_scaled_cursor_bitmaps(1);
        assert_eq!((w1, h1), (1, 1));
        assert_eq!(src1, vec![0x01]);
        assert_eq!(mask1, vec![0x01]);

        let (w200, h200, src200, mask200) = build_scaled_cursor_bitmaps(200);
        assert_eq!((w200, h200), (48, 48));
        assert_eq!(src200.len(), 6 * 48);
        assert_eq!(mask200.len(), 6 * 48);
        assert_ne!(src200[0] & 0x01, 0);
        assert_ne!(mask200[0] & 0x01, 0);
    }

    #[test]
    #[ignore = "requires a private XWayland desktop"]
    fn isolated_xwayland_grab_and_ungrab_cursor() {
        assert_eq!(std::env::var("PIULINK_TEST_XWAYLAND").as_deref(), Ok("1"));
        let mut window = X11Window::open("PiuLink input test", 640, 360, false, true, false).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(250));
        for _ in 0..3 {
            assert!(window.grab_pointer());
            assert!(window.pointer_grabbed);
            assert!(window.invisible_cursor != 0 || window.xfixes_cursor_hidden);
            window.ungrab_pointer();
            assert!(!window.pointer_grabbed);
            assert!(!window.xfixes_cursor_hidden);
        }
    }

    #[test]
    fn invisible_cursor_and_relative_grab_policy_activate_xwayland_pointer_lock() {
        let (w, h, src, mask) = build_invisible_cursor_bitmaps();
        assert_eq!((w, h), (1, 1));
        assert_eq!(src, vec![0u8]);
        assert_eq!(mask, vec![0u8], "zero mask is required so Xwayland clears x_cursor and enables zwp_locked_pointer_v1");

        assert!(!should_hide_local_cursor(false, false));
        assert!(should_hide_local_cursor(true, false));
        assert!(should_hide_local_cursor(false, true));
        assert!(should_hide_local_cursor(true, true));

        // 1. --relative-mouse startup (desktop_mouse_mode = false, relative_mouse = true)
        assert!(should_grab_relative_pointer(true, false, false, true, false, false));
        // 2. Manual Ctrl+Alt+Shift+Z relative capture restored on FOCUS_IN after Alt+Tab
        assert!(should_grab_relative_pointer(true, false, false, true, false, true));
        // 3. Desktop mouse mode + remote 3D game cursor lock (shape == 14)
        assert!(should_grab_relative_pointer(true, false, true, false, true, false));
        // 4. Escaped auto-capture must NOT re-grab on focus until user clicks canvas
        assert!(!should_grab_relative_pointer(true, false, true, false, true, true));
        // 5. Normal desktop mode without lock, unfocused, or view-only must NOT grab
        assert!(!should_grab_relative_pointer(true, false, true, false, false, false));
        assert!(!should_grab_relative_pointer(false, false, false, true, true, false));
        assert!(!should_grab_relative_pointer(true, true, false, true, true, false));
    }
}
